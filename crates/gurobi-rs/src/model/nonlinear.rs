//! Nonlinear constraints and objectives as expression trees (Gurobi 14+).

use std::ffi::CString;
use std::ptr::null_mut;

use super::Model;
use crate::ffi::{self, c_int};
use crate::prelude::*;
use crate::{Error, Result};

/// A node of an [`NLExprTree`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NLNode {
    /// A constant.
    Const(f64),
    /// A variable.
    Var(Var),
    /// An operator, applied to the node's children from left to right.
    Op(Opcode),
}

/// (Gurobi 14+) A nonlinear expression tree, for [`Model::add_nlconstr`] and
/// [`Model::set_nl_objective`].
///
/// Trees are built from variables, constants and [`NLExprTree::op`]:
///
/// ```
/// # use gurobi_rs::prelude::*;
/// # let mut m = Model::new("model")?;
/// # let x = add_ctsvar!(m)?;
/// # let y = add_ctsvar!(m)?;
/// // exp(x) + 2 * y
/// let exp = NLExprTree::op(Opcode::Exp, [x.into()]);
/// let product = NLExprTree::op(Opcode::Multiply, [2.0.into(), y.into()]);
/// let tree = NLExprTree::op(Opcode::Plus, [exp, product]);
/// assert_eq!(tree.nodes().len(), 6);
/// # Ok::<(), gurobi_rs::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct NLExprTree {
    nodes: Vec<(NLNode, Option<usize>)>,
}

impl From<Var> for NLExprTree {
    fn from(var: Var) -> Self {
        NLNode::Var(var).into()
    }
}

impl From<f64> for NLExprTree {
    fn from(value: f64) -> Self {
        NLNode::Const(value).into()
    }
}

impl From<NLNode> for NLExprTree {
    fn from(node: NLNode) -> Self {
        NLExprTree {
            nodes: vec![(node, None)],
        }
    }
}

/// The parallel `(opcode, data, parent)` arrays used by the C API.
type RawTree = (Vec<c_int>, Vec<f64>, Vec<c_int>);

impl NLExprTree {
    /// Apply an operator to its operands, given from left to right.
    ///
    /// The number of operands is checked by Gurobi when the tree is added to a model.
    pub fn op(opcode: Opcode, operands: impl IntoIterator<Item = NLExprTree>) -> Self {
        let mut nodes = vec![(NLNode::Op(opcode), None)];
        for operand in operands {
            let offset = nodes.len();
            nodes.extend(
                operand
                    .nodes
                    .into_iter()
                    .map(|(node, parent)| (node, Some(parent.map_or(0, |p| p + offset)))),
            );
        }
        NLExprTree { nodes }
    }

    /// Build a tree from its nodes and the index of each node's parent.
    ///
    /// Node 0 must be the root, with parent `None`, and every other parent must be an earlier
    /// node. Siblings are ordered from left to right.
    ///
    /// # Errors
    /// Returns [`Error::AlgebraicError`] if there are no nodes or a parent is invalid.
    pub fn from_nodes(nodes: impl IntoIterator<Item = (NLNode, Option<usize>)>) -> Result<Self> {
        let nodes: Vec<_> = nodes.into_iter().collect();
        if nodes.is_empty() {
            return Err(Error::AlgebraicError(
                "an expression tree needs at least one node".into(),
            ));
        }

        for (i, &(_, parent)) in nodes.iter().enumerate() {
            if !parent.map_or(i == 0, |p| p < i) {
                return Err(Error::AlgebraicError(format!(
                    "node {i} has parent {parent:?}; node 0 must be the root (None) and every \
                     other parent must be an earlier node"
                )));
            }
        }

        Ok(NLExprTree { nodes })
    }

    /// The nodes and the index of each node's parent, which is `None` only for the root, node 0.
    pub fn nodes(&self) -> &[(NLNode, Option<usize>)] {
        &self.nodes
    }

    fn to_raw(&self, model: &Model) -> Result<RawTree> {
        let n = self.nodes.len();
        crate::util::checked_count(n)?;
        let mut opcodes = Vec::with_capacity(n);
        let mut data = Vec::with_capacity(n);
        let mut parents = Vec::with_capacity(n);
        for &(node, parent) in &self.nodes {
            let (opcode, value) = match node {
                NLNode::Const(value) => (Opcode::Constant, value),
                NLNode::Var(var) => (Opcode::Variable, f64::from(model.get_index_build(&var)?)),
                NLNode::Op(op @ (Opcode::Constant | Opcode::Variable)) => {
                    return Err(Error::AlgebraicError(format!(
                        "{op:?} is not an operator, use NLNode::Const or NLNode::Var"
                    )));
                }
                NLNode::Op(op) => (op, -1.0),
            };

            opcodes.push(opcode as c_int);
            data.push(value);
            parents.push(parent.map_or(-1, |p| p as c_int));
        }

        Ok((opcodes, data, parents))
    }

    fn from_raw(model: &Model, (opcodes, data, parents): RawTree) -> Result<Self> {
        let nodes = opcodes
            .into_iter()
            .zip(data)
            .zip(parents)
            .map(|((opcode, value), parent)| {
                let node = match Opcode::try_from(opcode).map_err(Error::AlgebraicError)? {
                    Opcode::Constant => NLNode::Const(value),
                    Opcode::Variable => {
                        let var = model.vars.at_index(value as usize).ok_or_else(|| {
                            Error::AlgebraicError(format!(
                                "the expression refers to column {value}, which has been removed"
                            ))
                        })?;
                        NLNode::Var(var)
                    }
                    op => NLNode::Op(op),
                };
                Ok((node, usize::try_from(parent).ok()))
            })
            .collect::<Result<Vec<_>>>()?;

        Self::from_nodes(nodes)
    }

    /// Read a tree using Gurobi's convention of querying the node count before the nodes.
    /// Returns `None` if there are no nodes.
    fn query(
        model: &Model,
        get: impl Fn(*mut c_int, *mut c_int, *mut f64, *mut c_int) -> c_int,
    ) -> Result<Option<Self>> {
        let mut nnodes = 0;
        model.check_apicall(get(&mut nnodes, null_mut(), null_mut(), null_mut()))?;
        if nnodes <= 0 {
            return Ok(None);
        }

        let n = nnodes as usize;
        let (mut opcodes, mut data, mut parents) = (vec![0; n], vec![0.0; n], vec![0; n]);
        model.check_apicall(get(
            &mut nnodes,
            opcodes.as_mut_ptr(),
            data.as_mut_ptr(),
            parents.as_mut_ptr(),
        ))?;

        Self::from_raw(model, (opcodes, data, parents)).map(Some)
    }
}

impl Model {
    /// (Gurobi 14+) Add a nonlinear constraint $f(x) \leq b$, $f(x) = b$ or $f(x) \geq b$, where
    /// $f$ is an expression tree and $b$ is `rhs`.
    ///
    /// Remove the constraint before removing any of its variables, see [`Model::remove`].
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x = add_ctsvar!(m, bounds: 0..10, obj: -1)?;
    /// let y = add_ctsvar!(m, bounds: 1..10)?;
    ///
    /// // exp(x) + y <= 5
    /// let exp = NLExprTree::op(Opcode::Exp, [x.into()]);
    /// let tree = NLExprTree::op(Opcode::Plus, [exp, y.into()]);
    /// let c = m.add_nlconstr("c", &tree, ConstrSense::Less, 5.0)?;
    ///
    /// m.optimize()?;
    /// assert!((m.get_attr(attr::ObjVal)? + 4f64.ln()).abs() < 1e-3);
    /// assert_eq!(m.get_obj_attr(attr::NLCRHS, &c)?, 5.0);
    /// assert_eq!(m.get_nlconstr_tree(&c)?, tree);
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    ///
    /// # Errors
    /// - [`Error::NulError`] if the `name` cannot be converted to a C-string.
    /// - [`Error::ModelObjectPending`], [`Error::ModelObjectRemoved`] or
    ///   [`Error::ModelObjectMismatch`] if a variable in the tree is invalid for this model.
    /// - [`Error::AlgebraicError`] if the tree uses `Opcode::Constant` or `Opcode::Variable` as an
    ///   operator.
    /// - [`Error::FromAPI`] if a Gurobi API error occurs.
    pub fn add_nlconstr(
        &mut self,
        name: &str,
        tree: &NLExprTree,
        sense: ConstrSense,
        rhs: f64,
    ) -> Result<NLConstr> {
        let name = CString::new(name)?;
        let (opcode, data, parent) = tree.to_raw(self)?;
        let nnodes = crate::util::checked_count(opcode.len())?;
        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddnlconstr(
                self.ptr,
                nnodes,
                opcode.as_ptr(),
                data.as_ptr(),
                parent.as_ptr(),
                sense as u8 as ffi::c_char,
                rhs,
                name.as_ptr(),
            )
        })?;

        Ok(self.nlconstrs.add_new(lazy))
    }

    impl_object_list_getter!(get_nlconstrs, NLConstr, nlconstrs, "nonlinear constraints");

    /// (Gurobi 14+) Get a nonlinear constraint by name.  See [`Model::get_constr_by_name`] for details.
    ///
    /// # Errors
    /// - [`Error::NulError`] if the `name` cannot be converted to a C-string
    /// - [`Error::ModelUpdateNeeded`] if a model update is needed.
    /// - [`Error::FromAPI`] if a Gurobi API error occurs.
    pub fn get_nlconstr_by_name(&self, name: &str) -> Result<Option<NLConstr>> {
        let constrs = self.get_nlconstrs()?;
        let name = CString::new(name)?;
        let mut idx = -1;
        self.check_apicall(unsafe {
            ffi::GRBgetnlconstrbyname(self.ptr, name.as_ptr(), &mut idx)
        })?;

        Ok(usize::try_from(idx).ok().map(|idx| constrs[idx]))
    }

    /// (Gurobi 14+) Retrieve the expression tree of a nonlinear constraint.
    ///
    /// The sense and right-hand side are available through `NLCSense` and `NLCRHS`.
    /// This queries the last updated model; call [`Model::update`] to apply queued changes.
    ///
    /// # Errors
    /// Returns [`Error::ModelObjectPending`], [`Error::ModelObjectRemoved`], or
    /// [`Error::ModelObjectMismatch`] for an invalid constraint handle,
    /// [`Error::AlgebraicError`] if the tree refers to a variable that no longer exists, or
    /// [`Error::FromAPI`] if a Gurobi query fails.
    pub fn get_nlconstr_tree(&self, constr: &NLConstr) -> Result<NLExprTree> {
        let index = self.get_index(constr)?;
        let tree = NLExprTree::query(self, |n, opcode, data, parent| unsafe {
            ffi::GRBgetnlconstr(self.ptr, index, n, opcode, data, parent)
        })?;

        tree.ok_or_else(|| Error::AlgebraicError("the constraint has no expression tree".into()))
    }

    /// (Gurobi 14+) Set the nonlinear part of the objective, replacing any previous nonlinear part,
    /// and the optimisation direction.
    ///
    /// Gurobi *adds* the nonlinear part to the linear terms (`Obj`), quadratic terms and constant
    /// (`ObjCon`), which this method leaves unchanged. To optimise the nonlinear expression alone,
    /// clear them first with `model.set_objective(0, sense)`. Conversely, [`Model::set_objective`]
    /// and [`Model::set_objective_sparse`] remove the nonlinear part.
    ///
    /// Like the other changes to a model, this takes effect at the next update or optimization.
    ///
    /// # Errors
    /// - [`Error::ModelObjectPending`], [`Error::ModelObjectRemoved`] or
    ///   [`Error::ModelObjectMismatch`] if a variable in the tree is invalid for this model.
    /// - [`Error::AlgebraicError`] if the tree uses `Opcode::Constant` or `Opcode::Variable` as an
    ///   operator.
    /// - [`Error::FromAPI`] if a Gurobi API error occurs.
    pub fn set_nl_objective(&mut self, tree: &NLExprTree, sense: ModelSense) -> Result<()> {
        let (opcode, data, parent) = tree.to_raw(self)?;
        let nnodes = crate::util::checked_count(opcode.len())?;
        self.check_apicall(unsafe {
            ffi::GRBsetnlobj(
                self.ptr,
                nnodes,
                opcode.as_ptr(),
                data.as_ptr(),
                parent.as_ptr(),
            )
        })?;

        self.set_attr(attr::ModelSense, sense)
    }

    /// (Gurobi 14+) Retrieve the nonlinear part of the objective, or `None` if there isn't one.
    ///
    /// This queries the last updated model; call [`Model::update`] to apply queued changes.
    ///
    /// # Errors
    /// Returns [`Error::AlgebraicError`] if the tree refers to a variable that no longer exists, or
    /// [`Error::FromAPI`] if a Gurobi query fails.
    pub fn get_nl_objective(&self) -> Result<Option<NLExprTree>> {
        NLExprTree::query(self, |n, opcode, data, parent| unsafe {
            ffi::GRBgetnlobj(self.ptr, n, opcode, data, parent)
        })
    }

    /// (Gurobi 14+) Remove the nonlinear part of the objective.
    ///
    /// Linear and quadratic terms, `ObjCon`, and `ModelSense` are preserved.
    /// Succeeds as a no-op if the objective has no nonlinear part.
    ///
    /// # Errors
    /// Returns [`Error::FromAPI`] if a Gurobi API error occurs.
    pub fn del_nl_objective(&mut self) -> Result<()> {
        self.check_apicall(unsafe { ffi::GRBdelnlobj(self.ptr) })
    }
}
