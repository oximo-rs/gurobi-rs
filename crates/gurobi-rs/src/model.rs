use std::borrow::Borrow;
use std::ffi::CString;
use std::mem::transmute;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::attribute::{ModelAttrGet, ModelAttrSet, ObjAttrGet, ObjAttrSet};
use crate::callback::{UserCallbackData, callback_wrapper};
use crate::constr::{IneqExpr, RangeExpr};
use crate::expr::{LinExpr, QuadExpr};
use crate::ffi;
use crate::ffi::c_int;
use crate::model_object::IdxManager;
use crate::parameter::{ParamGet, ParamSet};
use crate::prelude::*;
use crate::util::AsPtr;
use crate::{Error, Result};

/// Linear and quadratic terms of a quadratic constraint.
#[derive(Debug, Clone, PartialEq)]
pub struct QConstrTerms {
    /// Linear `(variable, coefficient)` terms.
    pub linear: Vec<(Var, f64)>,
    /// Quadratic `(row variable, column variable, coefficient)` terms.
    pub quadratic: Vec<(Var, Var, f64)>,
}

/// The data needed to add one variable with [`Model::add_vars`].
///
/// The column coefficients contain `(constraint, coefficient)` pairs.  The
/// constraints must already be present in the model before the variable is
/// added, just as they must be for [`Model::add_var`].
#[derive(Debug, Clone)]
pub struct VarSpec {
    /// The variable name.  An empty name lets Gurobi assign no name.
    pub name: String,
    /// The variable type.
    pub vtype: VarType,
    /// The objective coefficient.
    pub obj: f64,
    /// The lower bound.
    pub lb: f64,
    /// The upper bound.
    pub ub: f64,
    /// Sparse column coefficients, indexed by constraint.
    pub col_coeff: Vec<(Constr, f64)>,
}

impl VarSpec {
    /// Create a variable specification.
    pub fn new(
        name: impl Into<String>,
        vtype: VarType,
        obj: f64,
        lb: f64,
        ub: f64,
        col_coeff: impl IntoIterator<Item = (Constr, f64)>,
    ) -> Self {
        Self {
            name: name.into(),
            vtype,
            obj,
            lb,
            ub,
            col_coeff: col_coeff.into_iter().collect(),
        }
    }
}

/// Gurobi Model object.
///
/// This will be where the bulk of interactions with Gurobi occur.
pub struct Model {
    ptr: *mut ffi::GRBmodel,
    #[allow(dead_code)]
    id: u32,
    env: Env,
    pub(crate) vars: IdxManager<Var>,
    pub(crate) constrs: IdxManager<Constr>,
    pub(crate) genconstrs: IdxManager<GenConstr>,
    pub(crate) qconstrs: IdxManager<QConstr>,
    pub(crate) sos: IdxManager<SOS>,
    #[cfg(feature = "gurobi14")]
    pub(crate) nlconstrs: IdxManager<NLConstr>,
}

macro_rules! impl_object_list_getter {
    ($name:ident, $t:ty, $attr:ident, $noun:literal) => {
        #[doc = "Retrieve the "]
        #[doc=$noun]
        #[doc = " in the model. \n\n # Errors\nReturns an error if a model update is needed"]
        pub fn $name(&self) -> Result<&[$t]> {
            if self.$attr.model_update_needed() {
                Err(Error::ModelUpdateNeeded)
            } else {
                Ok(self.$attr.objects())
            }
        }
    };
}

impl AsPtr for Model {
    type Ptr = ffi::GRBmodel;
    unsafe fn as_mut_ptr(&self) -> *mut Self::Ptr {
        self.ptr
    }
}

macro_rules! impl_func_constr {
    ($name:literal, $formula:literal, $fn_name:ident, $ffi_fn_name:path) => {
        #[doc = concat!("Add ", $name, " function constraint to the model.")]
        ///
        #[doc = $formula]
        ///
        /// # Examples
        /// ```
        /// # #![allow(deprecated)]
        /// # use gurobi_rs::prelude::*;
        /// let mut m = Model::new("model")?;
        /// let x = add_ctsvar!(m)?;
        /// let y = add_ctsvar!(m)?;
        #[doc = concat!("m.", stringify!($fn_name), "(\"c1\", x, y, \"\")?;")]
        /// # Ok::<(), gurobi_rs::Error>(())
        /// ```
        #[cfg_attr(
            feature = "gurobi14",
            deprecated(note = "use `Model::add_nlconstr`, writing `y = f(x)` as `f(x) - y = 0`")
        )]
        pub fn $fn_name(&mut self, name: &str, x: Var, y: Var, options: &str) -> Result<GenConstr> {
            let constrname = CString::new(name)?;
            let x_idx = self.get_index_build(&x)?;
            let y_idx = self.get_index_build(&y)?;
            let options = CString::new(options)?;

            let lazy = self.update_mode_lazy()?;
            self.check_add_apicall(unsafe {
                $ffi_fn_name(
                    self.ptr,
                    constrname.as_ptr(),
                    x_idx,
                    y_idx,
                    options.as_ptr(),
                )
            })?;

            Ok(self.genconstrs.add_new(lazy))
        }
    };
}

macro_rules! impl_funca_constr {
    ($name:literal, $formula:literal, $fn_name:ident, $ffi_fn_name:path) => {
        #[doc = concat!("Add ", $name, " function constraint to the model.")]
        ///
        #[doc = $formula]
        ///
        /// # Examples
        /// ```
        /// # #![allow(deprecated)]
        /// # use gurobi_rs::prelude::*;
        /// let mut m = Model::new("model")?;
        /// let x = add_ctsvar!(m)?;
        /// let y = add_ctsvar!(m)?;
        /// let a = 5.0;
        #[doc=concat!("m.", stringify!($fn_name), "(\"c1\", x, y, a, \"\")?;")]
        /// # Ok::<(), gurobi_rs::Error>(())
        /// ```
        #[cfg_attr(
            feature = "gurobi14",
            deprecated(note = "use `Model::add_nlconstr`, writing `y = f(x)` as `f(x) - y = 0`")
        )]
        pub fn $fn_name(
            &mut self,
            name: &str,
            x: Var,
            y: Var,
            a: f64,
            options: &str,
        ) -> Result<GenConstr> {
            let constrname = CString::new(name)?;
            let x_idx = self.get_index_build(&x)?;
            let y_idx = self.get_index_build(&y)?;
            let options = CString::new(options)?;

            let lazy = self.update_mode_lazy()?;
            self.check_add_apicall(unsafe {
                $ffi_fn_name(
                    self.ptr,
                    constrname.as_ptr(),
                    x_idx,
                    y_idx,
                    a,
                    options.as_ptr(),
                )
            })?;

            Ok(self.genconstrs.add_new(lazy))
        }
    };
}

impl Model {
    fn next_id() -> u32 {
        static NEXT_ID: AtomicU32 = AtomicU32::new(0);
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    }

    fn model_update_needed(&self) -> bool {
        self.vars.model_update_needed()
            || self.constrs.model_update_needed()
            || self.genconstrs.model_update_needed()
            || self.qconstrs.model_update_needed()
            || self.sos.model_update_needed()
            || self.nlconstrs_update_needed()
    }

    #[cfg(feature = "gurobi14")]
    fn nlconstrs_update_needed(&self) -> bool {
        self.nlconstrs.model_update_needed()
    }

    #[cfg(not(feature = "gurobi14"))]
    #[allow(clippy::unused_self)]
    fn nlconstrs_update_needed(&self) -> bool {
        false
    }

    fn build_idx_arrays_obj_obj<O1, O2, T>(
        &self,
        iter: impl Iterator<Item = (O1, O2, T)>,
    ) -> Result<(Vec<i32>, Vec<i32>, Vec<T>)>
    where
        O1: ModelObject,
        O2: ModelObject,
    {
        let n = iter.size_hint().0;
        crate::util::checked_count(n)?;
        let mut ov1 = Vec::with_capacity(n);
        let mut ov2 = Vec::with_capacity(n);
        let mut tv = Vec::with_capacity(n);

        for (o1, o2, t) in iter {
            crate::util::checked_next_count(ov1.len())?;
            ov1.push(self.get_index_build(&o1)?);
            ov2.push(self.get_index_build(&o2)?);
            tv.push(t);
        }

        Ok((ov1, ov2, tv))
    }

    fn build_idx_arrays_obj<O, T>(
        &self,
        iter: impl Iterator<Item = (O, T)>,
    ) -> Result<(Vec<i32>, Vec<T>)>
    where
        O: ModelObject,
    {
        let n = iter.size_hint().0;
        crate::util::checked_count(n)?;
        let mut ov = Vec::with_capacity(n);
        let mut tv = Vec::with_capacity(n);

        for (o, t) in iter {
            crate::util::checked_next_count(ov.len())?;
            ov.push(self.get_index_build(&o)?);
            tv.push(t);
        }

        Ok((ov, tv))
    }

    fn push_sparse_row<L>(
        &self,
        linear: L,
        cbeg: &mut Vec<ffi::c_int>,
        cind: &mut Vec<ffi::c_int>,
        cval: &mut Vec<f64>,
        positions: &mut FxHashMap<ffi::c_int, usize>,
    ) -> Result<()>
    where
        L: IntoIterator<Item = (Var, f64)>,
    {
        cbeg.push(Self::sparse_count(cind.len())?);
        positions.clear();
        for (var, coeff) in linear {
            let index = self.get_index_build(&var)?;
            if let Some(&position) = positions.get(&index) {
                cval[position] += coeff;
            } else {
                crate::util::checked_next_count(cind.len())?;
                positions.insert(index, cind.len());
                cind.push(index);
                cval.push(coeff);
            }
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn get_index<O: ModelObject>(&self, item: &O) -> Result<i32> {
        O::idx_manager(self).get_index(item)
    }

    #[inline]
    pub(crate) fn get_index_build<O: ModelObject>(&self, item: &O) -> Result<i32> {
        O::idx_manager(self).get_index_build(item)
    }

    #[inline]
    pub(crate) fn get_coeffs_indices_build(&self, expr: &LinExpr) -> Result<(Vec<i32>, Vec<f64>)> {
        let nterms = expr.num_terms();
        crate::util::checked_count(nterms)?;
        let mut inds = Vec::with_capacity(nterms);
        let mut coeff = Vec::with_capacity(nterms);
        for (x, &c) in expr.iter_terms() {
            inds.push(self.get_index_build(x)?);
            coeff.push(c);
        }
        Ok((inds, coeff))
    }

    #[inline]
    pub(crate) fn get_qcoeffs_indices_build(
        &self,
        expr: &QuadExpr,
    ) -> Result<(Vec<i32>, Vec<i32>, Vec<f64>)> {
        let nqterms = expr.num_qterms();
        crate::util::checked_count(nqterms)?;
        let mut rowinds = Vec::with_capacity(nqterms);
        let mut colinds = Vec::with_capacity(nqterms);
        let mut coeff = Vec::with_capacity(nqterms);
        for ((x, y), &c) in expr.iter_qterms() {
            rowinds.push(self.get_index_build(x)?);
            colinds.push(self.get_index_build(y)?);
            coeff.push(c);
        }
        Ok((rowinds, colinds, coeff))
    }

    /// Create the `Model` object from a raw pointer returned by a Gurobi routine.
    ///
    /// # Safety
    /// Here we assume that the `GRBEnv` is tied to a specific `GRBModel`
    /// In other words, the pointer returned by GRBgetenv(model) is unique to
    /// that model.  It is explicitly stated in the docs for
    /// [`GRBnewmodel`](https://docs.gurobi.com/projects/optimizer/en/current/reference/)
    /// that the environment the user supplies is copied,  but must be assumed for other
    /// Gurobi routines that create new `GRBmodel`s like
    /// [`GRBfeasrelax`](https://docs.gurobi.com/projects/optimizer/en/current/reference/),
    /// [`GRBfixmodel`](https://docs.gurobi.com/projects/optimizer/en/current/reference/)
    /// and [`GRBreadmodel`](https://docs.gurobi.com/projects/optimizer/en/current/reference/)
    /// This assumption is necessary to prevent a double free when a `Model` object is dropped,
    /// which frees the `GRBModel` and triggers the drop of a `Env`, which in turn
    /// frees the `GRBEnv`.  The `*copies_env` tests in this module validate this assumption.
    fn from_raw(env: &Env, model: *mut ffi::GRBmodel) -> Result<Model> {
        assert!(!model.is_null());
        let env_ptr = unsafe { ffi::GRBgetenv(model) };
        if env_ptr.is_null() {
            return Err(Error::FromAPI(
                "Failed to retrieve GRBenv from given model".to_owned(),
                2002,
            ));
        }
        let env = unsafe { Env::new_gurobi_allocated(env, env_ptr) };
        let id = Model::next_id();

        let mut model = Model {
            ptr: model,
            id,
            env,
            vars: IdxManager::new(id),
            constrs: IdxManager::new(id),
            genconstrs: IdxManager::new(id),
            qconstrs: IdxManager::new(id),
            sos: IdxManager::new(id),
            #[cfg(feature = "gurobi14")]
            nlconstrs: IdxManager::new(id),
        };

        let nvars = model.get_attr(attr::NumVars)?;
        let nconstr = model.get_attr(attr::NumConstrs)?;
        let ngenconstr = model.get_attr(attr::NumGenConstrs)?;
        let nqconstr = model.get_attr(attr::NumQConstrs)?;
        let sos = model.get_attr(attr::NumSOS)?;

        model.vars = IdxManager::new_with_existing_obj(id, nvars as usize);
        model.constrs = IdxManager::new_with_existing_obj(id, nconstr as usize);
        model.genconstrs = IdxManager::new_with_existing_obj(id, ngenconstr as usize);
        model.qconstrs = IdxManager::new_with_existing_obj(id, nqconstr as usize);
        model.sos = IdxManager::new_with_existing_obj(id, sos as usize);
        #[cfg(feature = "gurobi14")]
        {
            let nnlconstr = model.get_attr(attr::NumNLConstrs)?;
            model.nlconstrs = IdxManager::new_with_existing_obj(id, nnlconstr as usize);
        }

        Ok(model)
    }

    /// Create a new model with the given environment.  The original environment is
    /// copied by Gurobi.  To modify the environment of the model, use [`Model::get_env_mut`].
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut env = Env::new("")?;
    /// env.set(param::OutputFlag, 0)?;
    ///
    /// let mut model = Model::with_env("Model", &env)?;
    /// assert_eq!(model.get_param(param::OutputFlag)?,  0);
    ///
    /// // Equivalent to model.set_param(param::OutputFlag, 1)?
    /// model.get_env_mut().set(param::OutputFlag, 1)?;
    ///
    /// assert_eq!(env.get(param::OutputFlag).unwrap(), 0); // original env is unchanged
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn with_env(modelname: &str, env: impl Borrow<Env>) -> Result<Model> {
        let env = env.borrow();
        let modelname = CString::new(modelname)?;
        let mut model = null_mut();
        env.check_apicall(unsafe {
            ffi::GRBnewmodel(
                env.as_mut_ptr(),
                &mut model,
                modelname.as_ptr(),
                0,
                null(),
                null(),
                null(),
                null(),
                null(),
            )
        })?;
        Self::from_raw(env, model)
    }

    /// Create a new model with the default environment, which is lazily initialised.
    pub fn new(modelname: &str) -> Result<Model> {
        Self::with_default_env(|env| Self::with_env(modelname, env))
    }

    fn with_default_env<T>(f: impl FnOnce(&Env) -> Result<T>) -> Result<T> {
        Env::DEFAULT_ENV.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.is_none() {
                *slot = Some(Env::new("gurobi.log")?);
            }
            f(slot
                .as_ref()
                .expect("default environment was just initialized"))
        })
    }

    /// Create a copy of the model.  This method is fallible due to the lazy update approach and the underlying
    /// Gurobi C API, so a [`Clone`] implementation is not provided.
    ///
    /// # Errors
    ///  * [`Error::FromAPI`] if a Gurobi error occurs
    ///  * [`Error::ModelUpdateNeeded`] if model objects have been added to the model since the last update.
    pub fn try_clone(&self) -> Result<Model> {
        if self.model_update_needed() {
            return Err(Error::ModelUpdateNeeded);
        }

        let copied = unsafe { ffi::GRBcopymodel(self.ptr) };
        if copied.is_null() {
            return Err(Error::FromAPI(
                "Failed to create a copy of the model".to_owned(),
                20002,
            ));
        }

        Model::from_raw(&self.env, copied)
    }

    #[deprecated(note = "use `Model::from_file_with_env` instead")]
    /// This function has been deprecated in favour of [`Model::from_file_with_env`] and [`Model::from_file`]
    pub fn read_from(filename: &str, env: &Env) -> Result<Model> {
        Model::from_file_with_env(filename, env)
    }

    /// Read a model from a file using the default `Env`.
    pub fn from_file(filename: impl AsRef<Path>) -> Result<Model> {
        Self::with_default_env(|env| Self::from_file_with_env(filename, env))
    }

    /// Read a model from a file. See the [manual](https://docs.gurobi.com/projects/optimizer/en/current/reference/) for accepted file formats.
    pub fn from_file_with_env(filename: impl AsRef<Path>, env: &Env) -> Result<Model> {
        let filename = crate::util::path_to_cstring(filename)?;
        let mut model = null_mut();
        env.check_apicall(unsafe {
            ffi::GRBreadmodel(env.as_mut_ptr(), filename.as_ptr(), &mut model)
        })?;
        Self::from_raw(env, model)
    }

    /// Create the fixed model associated with the current MIP model.
    ///
    /// The model must be MIP and have a solution loaded. In the fixed model,
    /// each integer variable is fixed to the value that it takes in the current MIP solution.
    pub fn fixed(&mut self) -> Result<Model> {
        let mut fixed: *mut ffi::GRBmodel = null_mut();
        self.check_apicall(unsafe { ffi::GRBfixmodel(self.ptr, &mut fixed) })?;
        Model::from_raw(&self.env, fixed)
    }

    /// Get shared reference to the environment associated with the model.
    pub fn get_env(&self) -> &Env {
        &self.env
    }

    /// Get mutable reference to the environment associated with the model.
    pub fn get_env_mut(&mut self) -> &mut Env {
        &mut self.env
    }

    /// Apply all queued modification of the model and update internal lookups.
    ///
    /// Some operations like [`Model::try_clone`] require this method to be called.
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x = add_ctsvar!(m);
    ///
    /// assert_eq!(m.try_clone().err().unwrap(), gurobi_rs::Error::ModelUpdateNeeded);
    ///
    /// m.update();
    /// assert!(m.try_clone().is_ok());
    ///
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn update(&mut self) -> Result<()> {
        self.vars.update();
        self.constrs.update();
        self.genconstrs.update();
        self.qconstrs.update();
        self.sos.update();
        #[cfg(feature = "gurobi14")]
        self.nlconstrs.update();
        self.check_apicall(unsafe { ffi::GRBupdatemodel(self.ptr) })?;
        Ok(())
    }

    /// Query update mode. See <https://docs.gurobi.com/projects/optimizer/en/current/reference/parameters.html#parameterupdatemode>
    fn update_mode_lazy(&self) -> Result<bool> {
        //  0 => pending until update() or optimize() called.
        //  1 => all changes are immediate
        Ok(self.env.get(param::UpdateMode)? == 0)
    }

    fn call_with_callback<F>(
        &mut self,
        gurobi_routine: unsafe extern "C" fn(*mut ffi::GRBmodel) -> c_int,
        callback: &mut F,
    ) -> Result<()>
    where
        F: Callback,
    {
        self.call_with_callback_impl(gurobi_routine, callback, |ptr, cb, ud| unsafe {
            ffi::GRBsetcallbackfunc(ptr, cb, ud)
        })
    }

    fn call_with_callback_impl<F, R>(
        &mut self,
        gurobi_routine: unsafe extern "C" fn(*mut ffi::GRBmodel) -> c_int,
        callback: &mut F,
        register_cb: R,
    ) -> Result<()>
    where
        F: Callback,
        R: Fn(
            *mut ffi::GRBmodel,
            Option<
                extern "C" fn(
                    *mut ffi::GRBmodel,
                    *mut ffi::c_void,
                    c_int,
                    *mut ffi::c_void,
                ) -> c_int,
            >,
            *mut ffi::c_void,
        ) -> c_int,
    {
        self.update()?;
        let nvars = self.get_attr(attr::NumVars)? as usize;
        let mut usrdata = UserCallbackData {
            model: self,
            cb_obj: callback,
            nvars,
        };

        unsafe {
            let res = self
                .check_apicall(register_cb(
                    self.ptr,
                    Some(callback_wrapper),
                    transmute(&mut usrdata),
                ))
                .and_then(|()| self.check_apicall(gurobi_routine(self.ptr)));
            let clear = self.check_apicall(ffi::GRBsetcallbackfunc(self.ptr, None, null_mut()));
            match (res, clear) {
                (Err(error), _) => Err(error),
                (Ok(()), Err(error)) => Err(error),
                (Ok(()), Ok(())) => Ok(()),
            }
        }
    }

    /// Optimize the model synchronously.  This method will always trigger a [`Model::update`].
    pub fn optimize(&mut self) -> Result<()> {
        self.update()?;
        self.check_apicall(unsafe { ffi::GRBoptimize(self.ptr) })
    }

    /// Optimize the model with a callback.  The callback is any type that implements the
    /// [`Callback`] trait.  Closures, and anything else that implements `FnMut(CbCtx) -> Result<()>`
    /// implement the `Callback` trait automatically.   This method will always trigger a [`Model::update`].
    /// See [`crate::callback`] for details on how to use callbacks.
    ///
    pub fn optimize_with_callback<F>(&mut self, callback: &mut F) -> Result<()>
    where
        F: Callback,
    {
        self.call_with_callback(ffi::GRBoptimize, callback)
    }

    /// (Gurobi 13+) Like [`Model::optimize_with_callback`] but only fires the callback for
    /// `where` codes whose bit is set in `wheres`. Bit `n` corresponds to `where == n`
    /// (e.g. `1 << callback::MIPSOL`). Routes through `GRBsetcallbackfuncadv`.
    #[cfg(feature = "gurobi13")]
    pub fn optimize_with_callback_filtered<F>(
        &mut self,
        callback: &mut F,
        wheres: impl Into<crate::callback::CallbackMask>,
    ) -> Result<()>
    where
        F: Callback,
    {
        let wheres = wheres.into().bits();
        self.call_with_callback_impl(ffi::GRBoptimize, callback, move |ptr, cb, ud| unsafe {
            ffi::GRBsetcallbackfuncadv(ptr, cb, ud, wheres)
        })
    }

    /// (Gurobi 13+) Reset every parameter on this model's environment to its default value.
    /// Wraps `GRBresetparams`.
    #[cfg(feature = "gurobi13")]
    pub fn reset_params(&mut self) -> Result<()> {
        self.env.reset_params()
    }

    /// Compute an Irreducible Inconsistent Subsystem (IIS) of the model.  The constraints in the IIS can be identified
    /// by checking their `IISConstr` attribute
    ///
    /// # Example
    /// ```
    /// # use gurobi_rs::prelude::*;
    ///
    /// fn compute_iis_constraints(m: &mut Model) -> gurobi_rs::Result<Vec<Constr>> {
    ///    m.compute_iis()?;
    ///    let constrs = m.get_constrs()?; // all constraints in model
    ///    let iis_constrs = m.get_obj_attr_batch(attr::IISConstr, constrs.iter().copied())?
    ///     .into_iter()
    ///     .zip(constrs)
    ///     // IISConstr is 1 if constraint is in the IIS, 0 otherwise
    ///     .filter_map(|(is_iis, c)| if is_iis > 0 { Some(*c)} else { None })
    ///     .collect();
    ///     Ok(iis_constrs)
    /// }
    /// ```
    pub fn compute_iis(&mut self) -> Result<()> {
        self.check_apicall(unsafe { ffi::GRBcomputeIIS(self.ptr) })
    }

    /// Compute an IIS of the model with a callback.  Only the only variant of [`Where`] will be [`Where::IIS`].
    pub fn compute_iis_with_callback<F>(&mut self, callback: &mut F) -> Result<()>
    where
        F: Callback,
    {
        self.call_with_callback(ffi::GRBcomputeIIS, callback)
    }

    /// (Gurobi 13+) Compute an IIS with callbacks restricted to the selected locations.
    #[cfg(feature = "gurobi13")]
    pub fn compute_iis_with_callback_filtered<F>(
        &mut self,
        callback: &mut F,
        wheres: impl Into<crate::callback::CallbackMask>,
    ) -> Result<()>
    where
        F: Callback,
    {
        let wheres = wheres.into().bits();
        self.call_with_callback_impl(ffi::GRBcomputeIIS, callback, move |ptr, cb, ud| unsafe {
            ffi::GRBsetcallbackfuncadv(ptr, cb, ud, wheres)
        })
    }

    /// Send a request to the model to terminate the current optimization process.
    pub fn terminate(&self) {
        unsafe { ffi::GRBterminate(self.ptr) }
    }

    /// Reset the model to an unsolved state, discarding any previously computed solution information.
    ///
    /// A `clearall` value of 1 discards additional information that affects the solution process but not the actual model
    /// (currently MIP starts, variable hints, branching priorities, lazy flags, and partition information). A value of 0 just
    /// discards the solution.
    ///
    /// All solution information previously computed are discarded.
    pub fn reset(&self, clearall: i16) -> Result<()> {
        self.check_apicall(unsafe { ffi::GRBreset(self.ptr, clearall as ffi::c_int) })
    }

    /// Perform an automated search for parameter settings that improve performance on the model.
    /// See also references [on official
    /// manual](https://www.gurobi.com/documentation/6.5/refman/parameter_tuning_tool.html#sec:Tuning).
    pub fn tune(&self) -> Result<()> {
        self.check_apicall(unsafe { ffi::GRBtunemodel(self.ptr) })
    }

    /// Prepare to retrieve the results of `tune()`.
    /// See also references [on official
    /// manual](https://www.gurobi.com/documentation/6.5/refman/parameter_tuning_tool.html#sec:Tuning).
    pub fn get_tune_result(&self, n: i32) -> Result<()> {
        self.check_apicall(unsafe { ffi::GRBgettuneresult(self.ptr, n) })
    }

    /// Insert a message into log file.
    ///
    /// # Panics
    /// Panics when `message` cannot be converted to a nul-terminated C string.
    pub fn message(&self, message: &str) {
        self.env.message(message);
    }

    /// Import optimization data from a file. This routine is the general entry point for importing
    /// data from a file into a model. It can be used to read start vectors for MIP models,
    /// basis files for LP models, or parameter settings. The type of data read is determined by the file suffix.
    /// File formats are described in the [manual](https://docs.gurobi.com/projects/optimizer/en/current/reference/).
    ///
    /// If you wish to construct a model from an format like `MPS` or `LP`, use [`Model::from_file`].
    pub fn read(&mut self, filename: impl AsRef<Path>) -> Result<()> {
        let filename = crate::util::path_to_cstring(filename)?;
        self.check_apicall(unsafe { ffi::GRBread(self.ptr, filename.as_ptr()) })
    }

    /// Export a model to a file.
    ///
    /// The file type is encoded in the file name suffix. Valid suffixes are `.mps`, `.rew`, `.lp`, or `.rlp` for
    /// writing the model itself, `.ilp` for writing just the IIS associated with an infeasible model,
    /// `.sol` for writing the current solution, `.mst` for writing
    /// a start vector, `.hnt` for writing a hint file, `.bas` for writing an LP basis, `.prm` for writing modified
    /// parameter settings, `.attr` for writing model attributes, or `.json` for writing solution information in
    /// JSON format. If your system has compression utilities installed (e.g., 7z or zip for Windows, and gzip,
    /// bzip2, or unzip for Linux or Mac OS), then the files can be compressed, so additional suffixes of `.gz`,
    /// `.bz2`, or `.7z` are accepted.
    pub fn write(&self, filename: impl AsRef<Path>) -> Result<()> {
        let filename = crate::util::path_to_cstring(filename)?;
        self.check_apicall(unsafe { ffi::GRBwrite(self.ptr, filename.as_ptr()) })
    }

    /// Add a decision variable to the model.  This method allows the user to give the entire column (constraint coefficients).
    ///
    /// The [`add_var!`](crate::add_var) macro and its friends are usually easier to use.
    #[allow(clippy::too_many_arguments)]
    pub fn add_var(
        &mut self,
        name: &str,
        vtype: VarType,
        obj: f64,
        lb: f64,
        ub: f64,
        col_coeff: impl IntoIterator<Item = (Constr, f64)>,
    ) -> Result<Var> {
        let name = CString::new(name)?;
        let mut col_coeff = col_coeff.into_iter().peekable();
        let (numnz, _vind, _vval, vind, vval) = if col_coeff.peek().is_some() {
            let (constrs, vals) = self.build_idx_arrays_obj(col_coeff)?;
            let c_ptr = constrs.as_ptr();
            let v_ptr = vals.as_ptr();
            (
                crate::util::checked_count(constrs.len())?,
                Some(constrs),
                Some(vals),
                c_ptr,
                v_ptr,
            )
        } else {
            (0, None, None, std::ptr::null(), std::ptr::null())
        };
        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddvar(
                self.ptr,
                numnz,
                vind,
                vval,
                obj,
                lb,
                ub,
                vtype.into(),
                name.as_ptr(),
            )
        })?;
        Ok(self.vars.add_new(lazy))
    }

    /// Add multiple decision variables to the model in a single Gurobi API call.
    ///
    /// Each [`VarSpec`] describes one sparse column.  The returned handles are
    /// in the same order as the input specifications.
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x = add_ctsvar!(m)?;
    /// let c = m.add_constr("c", c!(x <= 1))?;
    /// let vars = m.add_vars([
    ///     VarSpec::new("y", Continuous, 1.0, 0.0, INFINITY, [(c, 2.0)]),
    ///     VarSpec::new("z", Binary, 0.0, 0.0, 1.0, []),
    /// ])?;
    /// assert_eq!(vars.len(), 2);
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn add_vars<I>(&mut self, vars: I) -> Result<Vec<Var>>
    where
        I: IntoIterator<Item = VarSpec>,
    {
        let vars = vars.into_iter();
        let (capacity, _) = vars.size_hint();
        crate::util::checked_count(capacity)?;

        let mut names = Vec::with_capacity(capacity);
        let mut cnames = Vec::with_capacity(capacity);
        let mut obj = Vec::with_capacity(capacity);
        let mut lb = Vec::with_capacity(capacity);
        let mut ub = Vec::with_capacity(capacity);
        let mut vtype = Vec::with_capacity(capacity);
        let mut vbeg = Vec::with_capacity(capacity);
        let mut vind = Vec::new();
        let mut vval = Vec::new();

        let mut numvars = 0;
        let mut v_start = 0;
        for var in vars {
            crate::util::checked_next_count(names.len())?;
            let name = CString::new(var.name)?;
            cnames.push(name.as_ptr());
            names.push(name);
            obj.push(var.obj);
            lb.push(var.lb);
            ub.push(var.ub);
            vtype.push(var.vtype.into());
            vbeg.push(v_start);

            for (constr, coeff) in var.col_coeff {
                crate::util::checked_next_count(vind.len())?;
                vind.push(self.get_index_build(&constr)?);
                vval.push(coeff);
            }
            v_start = crate::util::checked_count(vind.len())?;
            numvars += 1;
        }

        if numvars == 0 {
            return Ok(Vec::new());
        }

        let lazy = self.update_mode_lazy()?;
        let vind_ptr = if vind.is_empty() {
            std::ptr::null()
        } else {
            vind.as_ptr()
        };
        let vval_ptr = if vval.is_empty() {
            std::ptr::null()
        } else {
            vval.as_ptr()
        };
        self.check_add_apicall(unsafe {
            ffi::GRBaddvars(
                self.ptr,
                crate::util::checked_count(numvars)?,
                crate::util::checked_count(vind.len())?,
                vbeg.as_ptr(),
                vind_ptr,
                vval_ptr,
                obj.as_ptr(),
                lb.as_ptr(),
                ub.as_ptr(),
                vtype.as_ptr(),
                cnames.as_ptr(),
            )
        })?;

        Ok((0..numvars).map(|_| self.vars.add_new(lazy)).collect())
    }

    /// Add a Linear constraint to the model.
    ///
    /// The `con` argument is usually created with the [`c!`](crate::c) macro.
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x = add_ctsvar!(m)?;
    /// let y = add_ctsvar!(m)?;
    /// m.add_constr("c1", c!(x <= 1 - y))?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn add_constr(&mut self, name: &str, con: IneqExpr) -> Result<Constr> where {
        let (lhs, sense, rhs) = con.into_normalised_linear()?;
        let constrname = CString::new(name)?;
        let (vinds, cval) = self.get_coeffs_indices_build(&lhs)?;
        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddconstr(
                self.ptr,
                crate::util::checked_count(cval.len())?,
                vinds.as_ptr(),
                cval.as_ptr(),
                sense as ffi::c_char,
                rhs,
                constrname.as_ptr(),
            )
        })?;

        Ok(self.constrs.add_new(lazy))
    }

    /// Add multiple linear constraints to the model in a single Gurobi API call.
    ///
    /// Accepts anything that can be turned into an iterator of `(name, constraint)` pairs
    /// where `name : AsRef<str>` (eg `&str` or `String`) and `constraint` is a *linear* [`IneqExpr`].
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x = add_ctsvar!(m)?;
    /// let y = add_ctsvar!(m)?;
    ///
    /// let constraints = vec![
    ///   (&"c1", c!(x <= 1 - y )),
    ///   (&"c2", c!(x == 0.5*y )),
    /// ];
    ///
    /// m.add_constrs(constraints)?;
    ///
    /// // store owned names in Vec to ensure they live long enough
    /// let more_constraints_names : Vec<_> =  (0..10).map(|i| format!("r{}", i)).collect();
    /// // A Map iterator of (&String, IneqConstr)
    /// let more_constraints = (0..10).map(|i| (&more_constraints_names[i], c!(x >= i*y )));
    /// m.add_constrs(more_constraints)?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    ///
    /// # Errors
    /// - [`Error::AlgebraicError`] if a nonlinear constraint is given.
    /// - [`Error::ModelObjectPending`] if some variables haven't yet been added to the model.
    /// - [`Error::ModelObjectRemoved`] if some variables have been removed from the model.
    /// - [`Error::ModelObjectMismatch`] if some variables are from a different model.
    /// - [`Error::FromAPI`] if a Gurobi API error occurs.
    pub fn add_constrs<'a, I, S>(&mut self, constr_with_names: I) -> Result<Vec<Constr>>
    where
        I: IntoIterator<Item = (&'a S, IneqExpr)>,
        S: AsRef<str> + 'a,
    {
        let constr_with_name = constr_with_names.into_iter();
        let (nconstr, _) = constr_with_name.size_hint();
        crate::util::checked_count(nconstr)?;
        let mut names = Vec::with_capacity(nconstr); // needed to ensure CString lives long enough
        let mut cnames = Vec::with_capacity(nconstr);
        let mut rhs = Vec::with_capacity(nconstr);
        let mut cbeg = Vec::with_capacity(nconstr);
        let mut cind = Vec::with_capacity(nconstr);
        let mut cval = Vec::with_capacity(nconstr);
        let mut senses = Vec::with_capacity(nconstr);

        for (n, c) in constr_with_name {
            crate::util::checked_next_count(names.len())?;
            let n = CString::new(n.as_ref())?;
            cnames.push(n.as_ptr());
            names.push(n);
            let (lhs, sense, r) = c.into_normalised_linear()?;
            rhs.push(r);
            senses.push(sense as ffi::c_char);

            let (var_coeff, _) = lhs.into_parts();
            let nterms = var_coeff.len();
            cbeg.push(crate::util::checked_count(cind.len())?);

            crate::util::checked_count(
                cind.len().checked_add(nterms).ok_or_else(|| {
                    Error::AlgebraicError("input count exceeds C API range".into())
                })?,
            )?;
            cind.reserve(nterms);
            cval.reserve(nterms);
            for (var, coeff) in var_coeff {
                cind.push(self.get_index_build(&var)?);
                cval.push(coeff);
            }
        }

        let numnz = crate::util::checked_count(cind.len())?;
        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddconstrs(
                self.ptr,
                crate::util::checked_count(cnames.len())?,
                numnz,
                cbeg.as_ptr(),
                cind.as_ptr(),
                cval.as_ptr(),
                senses.as_ptr(),
                rhs.as_ptr(),
                cnames.as_ptr(),
            )
        })?;

        Ok((0..cnames.len())
            .map(|_| self.constrs.add_new(lazy))
            .collect())
    }

    /// Add multiple linear constraints without constructing [`LinExpr`] coefficient maps.
    ///
    /// Each item is `(name, linear_terms, constant, sense, rhs)` and describes
    /// `constant + sum(coeff * var) sense rhs`. The `linear_terms` iterable
    /// contains `(variable, coefficient)` pairs. Duplicate variables are additive.
    ///
    /// All names and variable handles are validated before the native API call.
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x = add_ctsvar!(m)?;
    /// let y = add_ctsvar!(m)?;
    ///
    /// let constraints = [
    ///     (&"c1", [(x, 1.0), (y, -1.0)], 0.0, ConstrSense::Less, 1.0),
    ///     (&"c2", [(x, 2.0), (y, 1.0)], 3.0, ConstrSense::Equal, 0.0),
    /// ];
    /// m.add_constrs_sparse(constraints)?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    ///
    /// # Errors
    /// - [`Error::NulError`] if a name cannot be converted to a C-string.
    /// - [`Error::ModelObjectPending`] if some variables haven't yet been added to the model.
    /// - [`Error::ModelObjectRemoved`] if some variables have been removed from the model.
    /// - [`Error::ModelObjectMismatch`] if some variables are from a different model.
    /// - [`Error::AlgebraicError`] if the row or non-zero counts exceed the C API range.
    /// - [`Error::FromAPI`] if a Gurobi API error occurs.
    pub fn add_constrs_sparse<'a, I, N, L>(&mut self, constrs_with_names: I) -> Result<Vec<Constr>>
    where
        I: IntoIterator<Item = (&'a N, L, f64, ConstrSense, f64)>,
        N: AsRef<str> + 'a,
        L: IntoIterator<Item = (Var, f64)>,
    {
        let constrs_with_names = constrs_with_names.into_iter();
        let (nconstr, _) = constrs_with_names.size_hint();
        crate::util::checked_count(nconstr)?;
        let mut names = Vec::with_capacity(nconstr); // needed to ensure CString lives long enough
        let mut cnames = Vec::with_capacity(nconstr);
        let mut rhs = Vec::with_capacity(nconstr);
        let mut cbeg = Vec::with_capacity(nconstr);
        let mut cind = Vec::new();
        let mut cval = Vec::new();
        let mut senses = Vec::with_capacity(nconstr);
        let mut positions = FxHashMap::default();

        for (n, linear, constant, sense, r) in constrs_with_names {
            crate::util::checked_next_count(names.len())?;
            let n = CString::new(n.as_ref())?;
            cnames.push(n.as_ptr());
            names.push(n);
            rhs.push(r - constant);
            senses.push(sense as ffi::c_char);

            self.push_sparse_row(linear, &mut cbeg, &mut cind, &mut cval, &mut positions)?;
        }

        if cnames.is_empty() {
            return Ok(Vec::new());
        }

        let nconstr = Self::sparse_count(cnames.len())?;
        let numnz = Self::sparse_count(cind.len())?;
        let cind_ptr = if cind.is_empty() {
            std::ptr::null()
        } else {
            cind.as_ptr()
        };
        let cval_ptr = if cval.is_empty() {
            std::ptr::null()
        } else {
            cval.as_ptr()
        };
        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddconstrs(
                self.ptr,
                nconstr,
                numnz,
                cbeg.as_ptr(),
                cind_ptr,
                cval_ptr,
                senses.as_ptr(),
                rhs.as_ptr(),
                cnames.as_ptr(),
            )
        })?;

        Ok((0..cnames.len())
            .map(|_| self.constrs.add_new(lazy))
            .collect())
    }

    /// Add a MIN constraint to the model.
    ///
    /// A MIN constraint $r = \min\{x_1,\ldots,x_n,c\}$ states that
    /// the resultant variable $r$ should be equal to the minimum of
    /// the operand variables $x_1,\ldots,x_n$ and the constant $c$.
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x1 = add_ctsvar!(m, bounds: 2..)?;
    /// let x2 = add_ctsvar!(m, bounds: 3..)?;
    /// let x3 = add_ctsvar!(m, bounds: 1..)?;
    /// let y = add_ctsvar!(m)?;
    /// m.add_genconstr_min("c1", y, [x1, x2, x3], None)?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn add_genconstr_min(
        &mut self,
        name: &str,
        resultant_var: Var,
        operand_vars: impl IntoIterator<Item = Var>,
        constant: Option<f64>,
    ) -> Result<GenConstr> {
        let constrname = CString::new(name)?;
        let resvar_idx = self.get_index_build(&resultant_var)?;
        let vars = crate::util::collect_indices(
            operand_vars.into_iter().map(|v| self.get_index_build(&v)),
        )?;
        let constant = constant.unwrap_or(INFINITY);

        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddgenconstrMin(
                self.ptr,
                constrname.as_ptr(),
                resvar_idx as ffi::c_int,
                crate::util::checked_count(vars.len())?,
                vars.as_ptr(),
                constant as ffi::c_double,
            )
        })?;

        Ok(self.genconstrs.add_new(lazy))
    }

    /// Add a MAX constraint to the model.
    ///
    /// A MAX constraint $r = \max\{x_1,\ldots,x_n,c\}$ states that
    /// the resultant variable $r$ should be equal to the maximum of
    /// the operand variables $x_1,\ldots,x_n$ and the constant $c$.
    /// If `constant` is `None`, only the operand variables are considered.
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x1 = add_ctsvar!(m, bounds: ..2)?;
    /// let x2 = add_ctsvar!(m, bounds: ..3)?;
    /// let x3 = add_ctsvar!(m, bounds: ..1)?;
    /// let y = add_ctsvar!(m)?;
    /// m.add_genconstr_max("c1", y, [x1, x2, x3], None)?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn add_genconstr_max(
        &mut self,
        name: &str,
        resultant_var: Var,
        operand_vars: impl IntoIterator<Item = Var>,
        constant: Option<f64>,
    ) -> Result<GenConstr> {
        let constrname = CString::new(name)?;
        let resvar_idx = self.get_index_build(&resultant_var)?;
        let vars = crate::util::collect_indices(
            operand_vars.into_iter().map(|v| self.get_index_build(&v)),
        )?;
        let constant = constant.unwrap_or(-INFINITY);

        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddgenconstrMax(
                self.ptr,
                constrname.as_ptr(),
                resvar_idx as ffi::c_int,
                crate::util::checked_count(vars.len())?,
                vars.as_ptr(),
                constant as ffi::c_double,
            )
        })?;

        Ok(self.genconstrs.add_new(lazy))
    }

    /// Add an ABS constraint to the model.
    ///
    /// An ABS constraint $r = \mbox{abs}\{x\}$ states that
    /// the resultant variable $r$ should be equal to
    /// the absolute value of the argument variable $x$.
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x = add_ctsvar!(m, bounds: -2..2)?;
    /// let y = add_ctsvar!(m)?;
    /// m.add_genconstr_abs("c1", y, x)?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn add_genconstr_abs(
        &mut self,
        name: &str,
        resultant_var: Var,
        argument_var: Var,
    ) -> Result<GenConstr> {
        let constrname = CString::new(name)?;
        let resvar_idx = self.get_index_build(&resultant_var)?;
        let argvar_idx = self.get_index_build(&argument_var)?;

        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddgenconstrAbs(
                self.ptr,
                constrname.as_ptr(),
                resvar_idx as ffi::c_int,
                argvar_idx as ffi::c_int,
            )
        })?;

        Ok(self.genconstrs.add_new(lazy))
    }

    /// Add an AND constraint to the model.
    ///
    /// An AND constraint $r = \and\{x_1,\ldots,x_n,c\}$ states that
    /// the binary variable $r$ should be 1 if and only if
    /// all the operand variables $x_1,\ldots,x_n$ are equal to 1.
    /// If any of the operand variables is $0$, then the resultant should be $0$ as well.
    ///
    /// Note that all variables participating in such a constraint will be forced to be binary,
    /// independent of how they were created.
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x1 = add_binvar!(m)?;
    /// let x2 = add_binvar!(m)?;
    /// let x3 = add_binvar!(m)?;
    /// let y = add_binvar!(m)?;
    /// m.add_genconstr_and("c1", y, [x1, x2, x3])?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn add_genconstr_and(
        &mut self,
        name: &str,
        resultant_var: Var,
        operand_vars: impl IntoIterator<Item = Var>,
    ) -> Result<GenConstr> {
        let constrname = CString::new(name)?;
        let resvar_idx = self.get_index_build(&resultant_var)?;
        let vars = crate::util::collect_indices(
            operand_vars.into_iter().map(|v| self.get_index_build(&v)),
        )?;

        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddgenconstrAnd(
                self.ptr,
                constrname.as_ptr(),
                resvar_idx as ffi::c_int,
                crate::util::checked_count(vars.len())?,
                vars.as_ptr(),
            )
        })?;

        Ok(self.genconstrs.add_new(lazy))
    }

    /// Add an OR constraint to the model.
    ///
    /// An OR constraint $r = \and\{x_1,\ldots,x_n,c\}$ states that
    /// the binary variable $r$ should be 1 if and only if
    /// any of the operand variables $x_1,\ldots,x_n$ is equal to 1.
    /// If all of the operand variables is $0$, then the resultant should be $0$ as well.
    ///
    /// Note that all variables participating in such a constraint will be forced to be binary,
    /// independent of how they were created.
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x1 = add_binvar!(m)?;
    /// let x2 = add_binvar!(m)?;
    /// let x3 = add_binvar!(m)?;
    /// let y = add_binvar!(m)?;
    /// m.add_genconstr_or("c1", y, [x1, x2, x3])?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn add_genconstr_or(
        &mut self,
        name: &str,
        resultant_var: Var,
        operand_vars: impl IntoIterator<Item = Var>,
    ) -> Result<GenConstr> {
        let constrname = CString::new(name)?;
        let resvar_idx = self.get_index_build(&resultant_var)?;
        let vars = crate::util::collect_indices(
            operand_vars.into_iter().map(|v| self.get_index_build(&v)),
        )?;

        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddgenconstrOr(
                self.ptr,
                constrname.as_ptr(),
                resvar_idx,
                crate::util::checked_count(vars.len())?,
                vars.as_ptr(),
            )
        })?;

        Ok(self.genconstrs.add_new(lazy))
    }

    /// Add a NORM constraint to the model.
    ///
    /// A NORM constraint $r = \mbox{norm}\{x_1,\ldots,x_n,c\}$ states that
    /// the resultant variable $r$ should be equal to
    /// the vector norm of the argument vector $x_1,\ldots,x_n$.
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x1 = add_ctsvar!(m)?;
    /// let x2 = add_ctsvar!(m)?;
    /// let x3 = add_ctsvar!(m)?;
    /// let y = add_ctsvar!(m)?;
    /// m.add_genconstr_norm("c1", y, [x1, x2, x3], Norm::L1)?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn add_genconstr_norm(
        &mut self,
        name: &str,
        resultant_var: Var,
        operand_vars: impl IntoIterator<Item = Var>,
        norm: Norm,
    ) -> Result<GenConstr> {
        let constrname = CString::new(name)?;
        let resvar_idx = self.get_index_build(&resultant_var)?;
        let vars = crate::util::collect_indices(
            operand_vars.into_iter().map(|v| self.get_index_build(&v)),
        )?;
        let norm = match norm {
            Norm::L0 => 0.,
            Norm::L1 => 1.,
            Norm::L2 => 2.,
            Norm::LInfinity => INFINITY,
        };

        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddgenconstrNorm(
                self.ptr,
                constrname.as_ptr(),
                resvar_idx,
                crate::util::checked_count(vars.len())?,
                vars.as_ptr(),
                norm as ffi::c_double,
            )
        })?;

        Ok(self.genconstrs.add_new(lazy))
    }

    /// Add an indicator constraint to the model.
    ///
    /// The `con` argument is usually created with the [`c!`](crate::c) macro.
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let b = add_binvar!(m)?;
    /// let x = add_ctsvar!(m)?;
    /// let y = add_ctsvar!(m)?;
    /// m.add_genconstr_indicator("c1", b, true, c!(x <= 1 - y))?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn add_genconstr_indicator(
        &mut self,
        name: &str,
        ind: Var,
        ind_val: bool,
        con: IneqExpr,
    ) -> Result<GenConstr> {
        let constrname = CString::new(name)?;
        let (lhs, sense, rhs) = con.into_normalised_linear()?;
        let (vinds, cval) = self.get_coeffs_indices_build(&lhs)?;
        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddgenconstrIndicator(
                self.ptr,
                constrname.as_ptr(),
                self.get_index_build(&ind)?,
                ind_val as ffi::c_int,
                crate::util::checked_count(cval.len())?,
                vinds.as_ptr(),
                cval.as_ptr(),
                sense as ffi::c_char,
                rhs,
            )
        })?;

        Ok(self.genconstrs.add_new(lazy))
    }

    /// Add a piecewise-linear constraint to the model.
    ///
    /// A piecewise-linear constraint $y = f(x)$ states that
    /// the point $(x, y)$ must lie on the piecewise-linear function $f()$ defined by
    /// a set of points $(x_1, y_1), (x_2, y_2), ..., (x_n, y_n)$.
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x = add_ctsvar!(m)?;
    /// let y = add_ctsvar!(m)?;
    /// let points= [(1., 1.), (3., 2.), (5., 4.)];
    /// m.add_genconstr_pwl("c1", x, y, points)?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn add_genconstr_pwl(
        &mut self,
        name: &str,
        x: Var,
        y: Var,
        points: impl IntoIterator<Item = (f64, f64)>,
    ) -> Result<GenConstr> {
        let constrname = CString::new(name)?;
        let x_idx = self.get_index_build(&x)?;
        let y_idx = self.get_index_build(&y)?;
        let mut x_points = Vec::new();
        let mut y_points = Vec::new();
        for (x, y) in points {
            crate::util::checked_next_count(x_points.len())?;
            x_points.push(x);
            y_points.push(y);
        }

        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddgenconstrPWL(
                self.ptr,
                constrname.as_ptr(),
                x_idx,
                y_idx,
                crate::util::checked_count(x_points.len())?,
                x_points.as_ptr(),
                y_points.as_ptr(),
            )
        })?;

        Ok(self.genconstrs.add_new(lazy))
    }

    /// Add a polynomial function constraint to the model.
    ///
    /// $y = p_0 x^n + p_1 x^{n-1} + \ldots + p_n x + p_{n+1}$
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x = add_ctsvar!(m)?;
    /// let y = add_ctsvar!(m)?;
    /// let coeffs = [3., 0., 0., 7., 3.];
    /// m.add_genconstr_poly("c1", x, y, coeffs.to_vec(), "")?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    #[cfg_attr(
        feature = "gurobi14",
        deprecated(note = "use `Model::add_nlconstr`, writing `y = f(x)` as `f(x) - y = 0`")
    )]
    pub fn add_genconstr_poly(
        &mut self,
        name: &str,
        x: Var,
        y: Var,
        mut coeffs: Vec<f64>,
        options: &str,
    ) -> Result<GenConstr> {
        let constrname = CString::new(name)?;
        let x_idx = self.get_index_build(&x)?;
        let y_idx = self.get_index_build(&y)?;
        let options = CString::new(options)?;

        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddgenconstrPoly(
                self.ptr,
                constrname.as_ptr(),
                x_idx,
                y_idx,
                crate::util::checked_count(coeffs.len())?,
                coeffs.as_mut_ptr(),
                options.as_ptr(),
            )
        })?;

        Ok(self.genconstrs.add_new(lazy))
    }

    /// (Gurobi 13+) Add a general nonlinear constraint $y = f(x_1, \ldots, x_k)$ defined by an
    /// expression tree. The tree is given as three parallel arrays of length `nnodes`:
    ///
    /// - `opcode[i]`: the [`Opcode`](crate::Opcode) at node `i` (cast to `i32`).
    /// - `data[i]`: numeric payload — for `Opcode::Constant` it is the constant value, for
    ///   `Opcode::Variable` it is the variable index (as `f64`), otherwise it is unused.
    /// - `parent[i]`: the index of the parent node. The root node (the one whose value equals
    ///   `resvar`) must have `parent = -1`.
    ///
    /// Wraps `GRBaddgenconstrNL`. See the Gurobi 13 manual for the full tree-encoding rules.
    #[cfg(feature = "gurobi13")]
    #[cfg_attr(
        feature = "gurobi14",
        deprecated(note = "use `Model::add_nlconstr`, writing `y = f(x)` as `f(x) - y = 0`")
    )]
    pub fn add_genconstr_nl(
        &mut self,
        name: &str,
        resvar: Var,
        opcode: &[i32],
        data: &[f64],
        parent: &[i32],
    ) -> Result<GenConstr> {
        if opcode.len() != data.len() || opcode.len() != parent.len() {
            return Err(Error::AlgebraicError(
                "opcode, data and parent slices must have the same length".to_string(),
            ));
        }
        let constrname = CString::new(name)?;
        let resvar_idx = self.get_index_build(&resvar)?;

        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddgenconstrNL(
                self.ptr,
                constrname.as_ptr(),
                resvar_idx,
                crate::util::checked_count(opcode.len())?,
                opcode.as_ptr(),
                data.as_ptr(),
                parent.as_ptr(),
            )
        })?;

        Ok(self.genconstrs.add_new(lazy))
    }

    impl_func_constr!(
        "a natural exponent",
        r"$y = \exp(x) or e^x$",
        add_genconstr_natural_exp,
        ffi::GRBaddgenconstrExp
    );

    impl_funca_constr!(
        "an exponent",
        r"$y = a^x$ where $a \gt 0$ is the base for the exponential function",
        add_genconstr_exp,
        ffi::GRBaddgenconstrExpA
    );

    impl_func_constr!(
        "a natural logarithm",
        r"$y = \log_e(x) or \ln(x)$",
        add_genconstr_natural_log,
        ffi::GRBaddgenconstrLog
    );

    impl_funca_constr!(
        "a logarithm",
        r"$y = \log_a(x)$ where $a \gt 0$ is the base for the logarithm function",
        add_genconstr_log,
        ffi::GRBaddgenconstrLogA
    );

    impl_func_constr!(
        "a logistic",
        r"$y=\frac{1}{1+e^{-x}}$",
        add_genconstr_logistic,
        ffi::GRBaddgenconstrLogistic
    );

    impl_funca_constr!(
        "a power",
        r"$y=x^a$, where $a$ is the (constant) exponent",
        add_genconstr_pow,
        ffi::GRBaddgenconstrPow
    );

    impl_func_constr!(
        "a sine",
        r"$y=\sin(x)$",
        add_genconstr_sin,
        ffi::GRBaddgenconstrSin
    );

    impl_func_constr!(
        "a cosine",
        r"$y=\cos(x)$",
        add_genconstr_cos,
        ffi::GRBaddgenconstrCos
    );

    impl_func_constr!(
        "a tangent",
        r"$y=\tan(x)$",
        add_genconstr_tan,
        ffi::GRBaddgenconstrTan
    );

    /// Add a range constraint to the model.
    ///
    /// This operation adds a decision variable with lower/upper bound, and a linear
    /// equality constraint which states that the value of variable must equal to `expr`.
    ///
    /// As with [`Model::add_constr`], the [`c!`](crate::c) macro is usually used to construct
    /// the second argument.
    ///
    /// # Errors
    /// - [`Error::AlgebraicError`] if the expression in the range constraint is not linear.
    /// - [`Error::ModelObjectPending`] if some variables haven't yet been added to the model.
    /// - [`Error::ModelObjectRemoved`] if some variables have been removed from the model.
    /// - [`Error::ModelObjectMismatch`] if some variables are from a different model.
    /// - [`Error::FromAPI`] if a Gurobi API error occurs.
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x = add_ctsvar!(m)?;
    /// let y = add_ctsvar!(m)?;
    /// m.add_range("", c!(x - y in 0..1))?;
    /// let r = m.add_range("", c!(x*y in 0..1));
    /// assert!(matches!(r, Err(gurobi_rs::Error::AlgebraicError(_))));
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    ///
    ///
    pub fn add_range(&mut self, name: &str, expr: RangeExpr) -> Result<(Var, Constr)> {
        let constrname = CString::new(name)?;
        let (expr, lb, ub) = expr.into_normalised()?;
        let (inds, coeff) = self.get_coeffs_indices_build(&expr)?;
        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddrangeconstr(
                self.ptr,
                crate::util::checked_count(coeff.len())?,
                inds.as_ptr(),
                coeff.as_ptr(),
                lb,
                ub,
                constrname.as_ptr(),
            )
        })?;

        let var = self.vars.add_new(lazy);
        let cons = self.constrs.add_new(lazy);
        Ok((var, cons))
    }

    #[allow(unused_variables)]
    /// Add multiple range constraints to the model in a single API call, analagous to
    /// [`Model::add_constrs`].
    ///
    /// # Errors
    /// - [`Error::AlgebraicError`] if the expression a the range constraint is not linear.
    /// - [`Error::ModelObjectPending`] if some variables haven't yet been added to the model.
    /// - [`Error::ModelObjectRemoved`] if some variables have been removed from the model.
    /// - [`Error::ModelObjectMismatch`] if some variables are from a different model.
    /// - [`Error::FromAPI`] if a Gurobi API error occurs.
    pub fn add_ranges<'a, I, N>(&mut self, ranges_with_names: I) -> Result<(Vec<Var>, Vec<Constr>)>
    where
        N: AsRef<str> + 'a,
        I: IntoIterator<Item = (&'a N, RangeExpr)>,
    {
        let ranges_with_names = ranges_with_names.into_iter();
        let (nconstr, _) = ranges_with_names.size_hint();
        crate::util::checked_count(nconstr)?;
        let mut names = Vec::with_capacity(nconstr); // needed to ensure CString lives long enough
        let mut cnames = Vec::with_capacity(nconstr);
        let mut ubs = Vec::with_capacity(nconstr);
        let mut lbs = Vec::with_capacity(nconstr);
        let mut cbeg = Vec::with_capacity(nconstr);
        let mut cind = Vec::with_capacity(nconstr);
        let mut cval = Vec::with_capacity(nconstr);

        for (n, r) in ranges_with_names {
            crate::util::checked_next_count(names.len())?;
            let n = CString::new(n.as_ref())?;
            cnames.push(n.as_ptr());
            names.push(n);
            let (expr, lb, ub) = r.into_normalised()?;
            ubs.push(ub);
            lbs.push(lb);

            let (var_coeff, _) = expr.into_parts();
            let nterms = var_coeff.len();
            cbeg.push(crate::util::checked_count(cind.len())?);

            crate::util::checked_count(
                cind.len().checked_add(nterms).ok_or_else(|| {
                    Error::AlgebraicError("input count exceeds C API range".into())
                })?,
            )?;
            cind.reserve(nterms);
            cval.reserve(nterms);
            for (var, coeff) in var_coeff {
                cind.push(self.get_index_build(&var)?);
                cval.push(coeff);
            }
        }

        let numnz = crate::util::checked_count(cind.len())?;
        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddrangeconstrs(
                self.ptr,
                crate::util::checked_count(cnames.len())?,
                numnz,
                cbeg.as_ptr(),
                cind.as_ptr(),
                cval.as_ptr(),
                lbs.as_ptr(),
                ubs.as_ptr(),
                cnames.as_ptr(),
            )
        })?;

        let ncons = names.len();
        let vars = (0..ncons).map(|_| self.vars.add_new(lazy)).collect();
        let cons = (0..ncons).map(|_| self.constrs.add_new(lazy)).collect();
        Ok((vars, cons))
    }

    /// Add multiple range constraints without constructing [`LinExpr`] coefficient maps.
    ///
    /// Each item is `(name, linear_terms, constant, lower, upper)` and describes
    /// `lower <= constant + sum(coeff * var) <= upper`. The `linear_terms` iterable
    /// contains `(variable, coefficient)` pairs. Duplicate variables are additive.
    ///
    /// As with [`Model::add_ranges`], each range adds a decision variable and an
    /// equality constraint. The returned vectors follow the input order.
    ///
    /// All names and variable handles are validated before the native API call.
    ///
    /// # Examples
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x = add_ctsvar!(m)?;
    /// let y = add_ctsvar!(m)?;
    ///
    /// let ranges = [
    ///     (&"r1", [(x, 1.0), (y, -1.0)], 0.0, 0.0, 1.0),
    ///     (&"r2", [(x, 2.0), (y, 1.0)], -3.0, 1.0, 4.0),
    /// ];
    /// m.add_ranges_sparse(ranges)?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    ///
    /// # Errors
    /// - [`Error::NulError`] if a name cannot be converted to a C-string.
    /// - [`Error::ModelObjectPending`] if some variables haven't yet been added to the model.
    /// - [`Error::ModelObjectRemoved`] if some variables have been removed from the model.
    /// - [`Error::ModelObjectMismatch`] if some variables are from a different model.
    /// - [`Error::AlgebraicError`] if the row or non-zero counts exceed the C API range.
    /// - [`Error::FromAPI`] if a Gurobi API error occurs.
    pub fn add_ranges_sparse<'a, I, N, L>(
        &mut self,
        ranges_with_names: I,
    ) -> Result<(Vec<Var>, Vec<Constr>)>
    where
        I: IntoIterator<Item = (&'a N, L, f64, f64, f64)>,
        N: AsRef<str> + 'a,
        L: IntoIterator<Item = (Var, f64)>,
    {
        let ranges_with_names = ranges_with_names.into_iter();
        let (nconstr, _) = ranges_with_names.size_hint();
        crate::util::checked_count(nconstr)?;
        let mut names = Vec::with_capacity(nconstr); // needed to ensure CString lives long enough
        let mut cnames = Vec::with_capacity(nconstr);
        let mut ubs = Vec::with_capacity(nconstr);
        let mut lbs = Vec::with_capacity(nconstr);
        let mut cbeg = Vec::with_capacity(nconstr);
        let mut cind = Vec::new();
        let mut cval = Vec::new();
        let mut positions = FxHashMap::default();

        for (n, linear, constant, lb, ub) in ranges_with_names {
            crate::util::checked_next_count(names.len())?;
            let n = CString::new(n.as_ref())?;
            cnames.push(n.as_ptr());
            names.push(n);
            lbs.push(lb - constant);
            ubs.push(ub - constant);

            self.push_sparse_row(linear, &mut cbeg, &mut cind, &mut cval, &mut positions)?;
        }

        if cnames.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }

        let nconstr = Self::sparse_count(cnames.len())?;
        let numnz = Self::sparse_count(cind.len())?;
        let cind_ptr = if cind.is_empty() {
            std::ptr::null()
        } else {
            cind.as_ptr()
        };
        let cval_ptr = if cval.is_empty() {
            std::ptr::null()
        } else {
            cval.as_ptr()
        };
        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddrangeconstrs(
                self.ptr,
                nconstr,
                numnz,
                cbeg.as_ptr(),
                cind_ptr,
                cval_ptr,
                lbs.as_ptr(),
                ubs.as_ptr(),
                cnames.as_ptr(),
            )
        })?;

        let ncons = names.len();
        let vars = (0..ncons).map(|_| self.vars.add_new(lazy)).collect();
        let cons = (0..ncons).map(|_| self.constrs.add_new(lazy)).collect();
        Ok((vars, cons))
    }

    /// Add a quadratic constraint to the model. See the [manual](https://docs.gurobi.com/projects/optimizer/en/current/reference/)
    /// for which quadratic expressions are accepted by Gurobi.
    ///
    /// # Errors
    /// - [`Error::ModelObjectPending`] if some variables haven't yet been added to the model.
    /// - [`Error::ModelObjectRemoved`] if some variables have been removed from the model.
    /// - [`Error::ModelObjectMismatch`] if some variables are from a different model.
    /// - [`Error::FromAPI`] if a Gurobi API error occurs.
    pub fn add_qconstr(&mut self, name: &str, constraint: IneqExpr) -> Result<QConstr> {
        let (lhs, sense, rhs) = constraint.into_normalised_quad();
        let cname = CString::new(name)?;
        let (qrow, qcol, qval) = self.get_qcoeffs_indices_build(&lhs)?;
        let (_, lexpr) = lhs.into_parts();
        let (lvar, lval) = self.get_coeffs_indices_build(&lexpr)?;
        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddqconstr(
                self.ptr,
                crate::util::checked_count(lval.len())?,
                lvar.as_ptr(),
                lval.as_ptr(),
                crate::util::checked_count(qval.len())?,
                qrow.as_ptr(),
                qcol.as_ptr(),
                qval.as_ptr(),
                sense as ffi::c_char,
                rhs,
                cname.as_ptr(),
            )
        })?;

        Ok(self.qconstrs.add_new(lazy))
    }

    /// Add `constant + sum(c*x) + sum(q*x*y) sense rhs` without coefficient maps.
    /// Quadratic coefficients use the polynomial convention.
    /// Duplicate terms are additive. All handles, names and term counts are
    /// validated before adding the native row.
    ///
    /// # Errors
    /// Returns handle ownership/state errors, invalid names, coefficient counts
    /// exceeding the C API range, or native Gurobi errors.
    pub fn add_qconstr_sparse(
        &mut self,
        name: &str,
        linear: impl IntoIterator<Item = (Var, f64)>,
        quadratic: impl IntoIterator<Item = (Var, Var, f64)>,
        constant: f64,
        sense: ConstrSense,
        rhs: f64,
    ) -> Result<QConstr> {
        let cname = CString::new(name)?;
        let (lvar, lval) = self.build_idx_arrays_obj(linear.into_iter())?;
        let (qrow, qcol, qval) = self.build_idx_arrays_obj_obj(quadratic.into_iter())?;
        let nlinear = Self::sparse_count(lval.len())?;
        let nquadratic = Self::sparse_count(qval.len())?;
        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddqconstr(
                self.ptr,
                nlinear,
                lvar.as_ptr(),
                lval.as_ptr(),
                nquadratic,
                qrow.as_ptr(),
                qcol.as_ptr(),
                qval.as_ptr(),
                sense as ffi::c_char,
                rhs - constant,
                cname.as_ptr(),
            )
        })?;

        Ok(self.qconstrs.add_new(lazy))
    }

    fn sparse_count(len: usize) -> Result<ffi::c_int> {
        crate::util::checked_count(len)
    }

    /// Add a single [Special Order Set (SOS)](https://docs.gurobi.com/projects/optimizer/en/current/reference/)
    /// constraint to the model.
    ///
    /// # Errors
    /// - [`Error::ModelObjectPending`] if some variables haven't yet been added to the model.
    /// - [`Error::ModelObjectRemoved`] if some variables have been removed from the model.
    /// - [`Error::ModelObjectMismatch`] if some variables are from a different model.
    /// - [`Error::FromAPI`] if a Gurobi API error occurs.
    pub fn add_sos(
        &mut self,
        var_weight_pairs: impl IntoIterator<Item = (Var, f64)>,
        sostype: SOSType,
    ) -> Result<SOS> {
        let var_weight_pairs = var_weight_pairs.into_iter();
        let n = var_weight_pairs.size_hint().0;
        crate::util::checked_count(n)?;
        let mut ind = Vec::with_capacity(n);
        let mut weight = Vec::with_capacity(n);

        for (var, w) in var_weight_pairs {
            crate::util::checked_next_count(ind.len())?;
            ind.push(self.get_index_build(&var)?);
            weight.push(w);
        }

        let beg = 0;
        let sostype = sostype as c_int;
        let lazy = self.update_mode_lazy()?;
        self.check_add_apicall(unsafe {
            ffi::GRBaddsos(
                self.ptr,
                1,
                crate::util::checked_count(ind.len())?,
                &sostype,
                &beg,
                ind.as_ptr(),
                weight.as_ptr(),
            )
        })?;

        Ok(self.sos.add_new(lazy))
    }

    /// Delete a list of general constraints from an existing model.
    ///
    /// A constraint that is given more than once is deleted once. If an error is returned, no
    /// constraints are deleted.
    ///
    /// # Errors
    /// - [`Error::ModelObjectPending`] if some constraints haven't yet been added to the model.
    /// - [`Error::ModelObjectRemoved`] if some constraints have been removed from the model.
    /// - [`Error::ModelObjectMismatch`] if some constraints are from a different model.
    /// - [`Error::FromAPI`] if a Gurobi API error occurs.
    pub fn del_genconstrs(&mut self, constrs: impl IntoIterator<Item = GenConstr>) -> Result<()> {
        let mut seen = FxHashSet::default();
        let constrs: Vec<_> = constrs.into_iter().filter(|c| seen.insert(*c)).collect();
        let constr_indices =
            crate::util::collect_indices(constrs.iter().map(|c| self.get_index(c)))?;
        let lazy = self.update_mode_lazy()?;

        self.check_apicall(unsafe {
            ffi::GRBdelgenconstrs(
                self.ptr,
                crate::util::checked_count(constr_indices.len())?,
                constr_indices.as_ptr(),
            )
        })?;

        for constr in constrs {
            self.genconstrs.remove(constr, lazy)?;
        }
        Ok(())
    }

    /// Set the objective function of the model and optimisation direction (min or max).
    /// Because this requires setting a [`Var`] attribute (the `Obj` attribute), this method
    /// always triggers a model update.
    ///
    /// This replaces the whole objective, including a nonlinear part set with
    /// `Model::set_nl_objective` (Gurobi 14+).
    ///
    /// # Errors
    /// - [`Error::ModelObjectPending`] if some variables haven't yet been added to the model.
    /// - [`Error::ModelObjectRemoved`] if some variables have been removed from the model.
    /// - [`Error::ModelObjectMismatch`] if some variables are from a different model.
    /// - [`Error::FromAPI`] if a Gurobi API error occurs.
    pub fn set_objective(&mut self, expr: impl Into<Expr>, sense: ModelSense) -> Result<()> {
        self.update()?;
        let expr: Expr = expr.into();
        let (expr, quadratic) = if expr.is_linear() {
            (expr.into_linexpr().unwrap(), None)
        } else {
            let qexpr = expr.into_quadexpr();
            let terms = self.get_qcoeffs_indices_build(&qexpr)?;
            Self::sparse_count(terms.2.len())?;
            let (_, linear) = qexpr.into_parts();
            (linear, Some(terms))
        };
        let (coeff_map, obj_cons) = expr.into_parts();
        for var in coeff_map.keys() {
            self.get_index_build(var)?;
        }
        let vars = self.get_vars()?;
        crate::util::checked_count(vars.len())?;
        self.del_qpterms()?;
        #[cfg(feature = "gurobi14")]
        self.del_nl_objective()?;
        if let Some((qrow, qcol, qval)) = quadratic {
            self.add_qpterms_indices(&qrow, &qcol, &qval)?;
        }
        self.set_obj_attr_batch(
            attr::Obj,
            self.get_vars()?
                .iter()
                .map(|v| (*v, coeff_map.get(v).copied().unwrap_or(0.))),
        )?;
        self.set_attr(attr::ObjCon, obj_cons)?;
        self.set_attr(attr::ModelSense, sense)
    }

    /// Replace the objective with `constant + sum(c*x) + sum(q*x*y)` without
    /// constructing coefficient maps. Coefficients use the polynomial convention.
    /// Duplicates are additive and omitted linear and quadratic coefficients are
    /// cleared, as is a nonlinear part (Gurobi 14+). Like [`Self::set_objective`],
    /// this first updates pending objects.
    /// All handles and coefficient counts are validated before replacing values.
    /// Use [`Self::add_qpterms`] to add quadratic terms incrementally instead.
    ///
    /// # Errors
    /// Returns handle ownership/state errors, coefficient counts exceeding the
    /// C API range, or native Gurobi errors. A native error may leave partial edits.
    pub fn set_objective_sparse(
        &mut self,
        linear: impl IntoIterator<Item = (Var, f64)>,
        quadratic: impl IntoIterator<Item = (Var, Var, f64)>,
        constant: f64,
        sense: ModelSense,
    ) -> Result<()> {
        self.update()?;
        let variables = self.get_vars()?;
        let nvars = Self::sparse_count(variables.len())?;
        let mut coefficients = vec![0.0; variables.len()];
        for (variable, coefficient) in linear {
            let index = self.get_index_build(&variable)?;
            coefficients[index as usize] += coefficient;
        }

        let (qrow, qcol, qval) = self.build_idx_arrays_obj_obj(quadratic.into_iter())?;
        Self::sparse_count(qval.len())?;
        self.del_qpterms()?;
        #[cfg(feature = "gurobi14")]
        self.del_nl_objective()?;
        if !qval.is_empty() {
            self.add_qpterms_indices(&qrow, &qcol, &qval)?;
        }

        if nvars != 0 {
            self.check_apicall(unsafe {
                ffi::GRBsetdblattrarray(self.ptr, c"Obj".as_ptr(), 0, nvars, coefficients.as_ptr())
            })?;
        }

        self.set_attr(attr::ObjCon, constant)?;
        self.set_attr(attr::ModelSense, sense)
    }

    /// Add `sum(q*x*y)` to the quadratic objective, using polynomial coefficients.
    /// Terms are additive: duplicate pairs are summed, and `(x, y)` and `(y, x)`
    /// are equivalent. Linear coefficients, `ObjCon`, and `ModelSense` are preserved.
    /// Like [`Self::set_objective_sparse`], this first updates pending objects,
    /// then validates all handles and the term count before adding any terms.
    /// Empty input succeeds without adding terms.
    ///
    /// # Errors
    /// Returns [`Error::ModelObjectMismatch`] for foreign variables,
    /// [`Error::ModelObjectRemoved`] for removed variables, [`Error::AlgebraicError`]
    /// for a term count exceeding the C API range, or [`Error::FromAPI`] for native
    /// Gurobi errors. A native error may leave partial edits.
    pub fn add_qpterms(&mut self, terms: impl IntoIterator<Item = (Var, Var, f64)>) -> Result<()> {
        self.update()?;
        let (qrow, qcol, qval) = self.build_idx_arrays_obj_obj(terms.into_iter())?;
        Self::sparse_count(qval.len())?;
        if qval.is_empty() {
            return Ok(());
        }
        self.add_qpterms_indices(&qrow, &qcol, &qval)
    }

    /// Remove all quadratic objective terms using Gurobi's `GRBdelq`.
    /// Linear coefficients, `ObjCon`, and `ModelSense` are preserved.
    /// Succeeds as a no-op if the objective has no quadratic terms.
    ///
    /// # Errors
    /// Returns [`Error::FromAPI`] if a native Gurobi API error occurs.
    pub fn del_qpterms(&mut self) -> Result<()> {
        self.check_apicall(unsafe { ffi::GRBdelq(self.ptr) })
    }

    /// Get a constraint by name.  Returns either a constraint if one was found, or `None` if none were found.
    /// If multiple constraints match, the method returns an arbitary one.
    ///
    /// # Usage
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut m = Model::new("model")?;
    /// let x = add_binvar!(m)?;
    /// let y = add_binvar!(m)?;
    /// let c = m.add_constr("constraint", c!(x + y == 1))?;
    /// assert_eq!(m.get_constr_by_name("constraint").unwrap_err(), gurobi_rs::Error::ModelUpdateNeeded);
    /// m.update()?;
    /// assert_eq!(m.get_constr_by_name("constraint")?, Some(c));
    /// assert_eq!(m.get_constr_by_name("foo")?, None);
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    ///
    /// # Errors
    /// - [`Error::NulError`] if the `name` cannot be converted to a C-string
    /// - [`Error::ModelUpdateNeeded`] if a model update is needed.
    /// - [`Error::ModelObjectRemoved`] if the constraint has been removed from the model.
    /// - [`Error::ModelObjectMismatch`] if the constraint is from a different model.
    /// - [`Error::FromAPI`] if a Gurobi API error occurs.
    pub fn get_constr_by_name(&self, name: &str) -> Result<Option<Constr>> {
        if self.constrs.model_update_needed() {
            return Err(Error::ModelUpdateNeeded);
        }
        let n = CString::new(name)?;
        let mut idx = i32::MIN;
        self.check_apicall(unsafe { ffi::GRBgetconstrbyname(self.ptr, n.as_ptr(), &mut idx) })?;
        if idx < 0 {
            Ok(None)
        } else {
            Ok(Some(self.constrs.objects()[idx as usize])) // should only panic if there's a bug in IdxManager
        }
    }

    /// Get a variable object by name.  See [`Model::get_constr_by_name`] for details
    ///
    /// # Errors
    /// - [`Error::NulError`] if the `name` cannot be converted to a C-string
    /// - [`Error::ModelUpdateNeeded`] if a model update is needed.
    /// - [`Error::ModelObjectRemoved`] if the variable has been removed from the model.
    /// - [`Error::ModelObjectMismatch`] if the variable is from a different model.
    /// - [`Error::FromAPI`] if a Gurobi API error occurs.
    pub fn get_var_by_name(&self, name: &str) -> Result<Option<Var>> {
        if self.vars.model_update_needed() {
            return Err(Error::ModelUpdateNeeded);
        }
        let n = CString::new(name)?;
        let mut idx = i32::MIN;
        self.check_apicall(unsafe { ffi::GRBgetvarbyname(self.ptr, n.as_ptr(), &mut idx) })?;
        if idx < 0 {
            Ok(None)
        } else {
            Ok(Some(self.vars.objects()[idx as usize])) // should only panic if there's a bug in IdxManager
        }
    }

    /// Query a Model attribute.    Model attributes (objects with the `ModelAttr` trait) can be found in the [`attr`] module.
    pub fn get_attr<A: ModelAttrGet<V>, V>(&self, attr: A) -> Result<V> {
        attr.get(self)
    }

    /// Query a model object attribute (Constr, Var, etc).  Available attributes can be found
    /// in the [`attr`] module, which is imported in the [prelude](crate::prelude).
    pub fn get_obj_attr<A, O, V>(&self, attr: A, obj: &O) -> Result<V>
    where
        A: ObjAttrGet<O, V>,
        O: ModelObject,
    {
        attr.get(self, self.get_index(obj)?)
    }

    /// Query an attribute of multiple model objects.   Available attributes can be found
    /// in the [`attr`] module, which is imported in the [prelude](crate::prelude).
    pub fn get_obj_attr_batch<A, I, O, V>(&self, attr: A, objs: I) -> Result<Vec<V>>
    where
        A: ObjAttrGet<O, V>,
        I: IntoIterator<Item = O>,
        O: ModelObject,
    {
        attr.get_batch(self, objs.into_iter().map(|obj| self.get_index(&obj)))
    }

    /// Set a model attribute.  Attributes (objects with the `Attr` trait) can be found in the [`attr`] module.
    ///
    /// # Example
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut model = Model::new("")?;
    /// model.set_attr(attr::ModelName, "model".to_string())?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn set_attr<A: ModelAttrSet<V>, V>(&self, attr: A, value: V) -> Result<()> {
        attr.set(self, value)
    }

    /// Set an attribute of a Model object (Const, Var, etc).   Attributes (objects with the `Attr` trait) can be found
    /// in the [`attr`] module.
    ///
    /// # Example
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut model = Model::new("")?;
    /// let x = add_ctsvar!(model)?;
    /// let c = model.add_constr("", c!(x <= 1))?;
    /// model.set_obj_attr(attr::VarName, &x, "x")?;
    /// model.set_obj_attr(attr::ConstrName, &c, "c")?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    /// Trying to set an attribute on a model object that belongs to another model object type will fail to compile:
    /// ```compile_fail
    /// # use gurobi_rs::prelude::*;
    /// # let mut model = Model::new("")?;
    /// # let x = add_ctsvar!(model)?;
    /// model.set_obj_attr2(attr::ConstrName, &x, "c")?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn set_obj_attr<A, O, V>(&self, attr: A, obj: &O, val: V) -> Result<()>
    where
        A: ObjAttrSet<O, V>,
        O: ModelObject,
    {
        attr.set(self, self.get_index_build(obj)?, val)
    }

    /// Set an attribute of multiple Model objects (Const, Var, etc).   Attributes (objects with the `Attr` trait) can be
    /// found in the [`attr`] module.
    pub fn set_obj_attr_batch<A, O, I, V>(&self, attr: A, obj_val_pairs: I) -> Result<()>
    where
        A: ObjAttrSet<O, V>,
        I: IntoIterator<Item = (O, V)>,
        O: ModelObject,
    {
        attr.set_batch(
            self,
            obj_val_pairs
                .into_iter()
                .map(|(obj, val)| (self.get_index(&obj), val)),
        )
    }

    /// Return the model-local index of a variable for APIs that encode
    /// variables numerically, such as a nonlinear expression tree.
    pub fn var_index(&self, var: &Var) -> Result<i32> {
        self.get_index_build(var)
    }

    /// Return the model-local index of a linear constraint for APIs that
    /// encode rows numerically, such as [`Model::add_vars_csc`].
    pub fn constr_index(&self, constr: &Constr) -> Result<i32> {
        self.get_index_build(constr)
    }

    /// Set a model parameter.  Parameters (objects with the `Param` trait) can be found in the [`param`] module.
    ///
    /// # Example
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut model = Model::new("")?;
    /// model.set_param(param::OutputFlag, 0)?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn set_param<P: ParamSet<V>, V>(&mut self, param: P, value: V) -> Result<()> {
        self.get_env_mut().set(param, value)
    }

    /// Query a model parameter.  Parameters (objects with the `Param` trait) can be found in the [`param`] module.
    ///
    /// # Example
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// let mut model = Model::new("")?;
    /// assert_eq!(model.get_param(param::LazyConstraints)?, 0);
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn get_param<P: ParamGet<V>, V>(&self, param: P) -> Result<V> {
        self.get_env().get(param)
    }

    /// Modify the model to create a feasibility relaxation.
    ///
    /// Given a `Model` whose objective function is $f(x)$, the feasibility relaxation seeks to minimise
    /// $$
    ///   \text{min}\quad f(x) + \sum_{j} w_j \cdot p(s_j)
    /// $$
    /// where $s\_j > 0$ is the slack variable of $j$ -th constraint or bound, $w_j$ is the $j$-th weight
    /// and $p(s)$ is the penalty function.
    ///
    /// The `ty` argument sets the penalty function:
    ///
    /// | [`RelaxType`] variant | Penalty function                                                                    |
    /// | --------------------- | ----------------------------------------------------------------------------------- |
    /// | `Quadratic`           | $ p(s) = {s}^2 $                                                                    |
    /// | `Linear`              | $ p(s) = {s} $                                                                      |
    /// | `Cardinality`         | $ p(s) = \begin{cases} 1 & \text{if } s > 0 \\\\ 0 & \text{otherwise} \end{cases} $ |
    ///
    /// This method will modify the model - if this is not desired copy the model before invoking
    /// this method with [`Model::try_clone()`].
    ///
    /// ## Arguments
    /// * `ty` : The type of cost function used when finding the minimum cost relaxation.
    /// * `minrelax` : How the objective should be minimised.
    ///
    ///   If `false`, optimizing the returned model gives a solution that minimizes the cost of the
    ///   violation. If `true`, optimizing the returned model finds a solution that minimizes the original objective,
    ///   but only from among those solutions that minimize the cost of the violation. Note that this method must solve an
    ///   optimization problem to find the minimum possible relaxation when set to `true`, which can be quite expensive.
    ///
    /// * `lb_pen` : Variables whose lower bounds are allowed to be violated, and their penalty weights.
    /// * `ub_pen` : Variables whose upper bounds are allowed to be violated, and their penalty weights.
    /// * `constr_pen` :  Constraints which are allowed to be violated, and their penalty weights.
    ///
    /// ## Returns
    /// * The objective value for the relaxation performed (if `minrelax` is `true`).
    /// * Slack variables for relaxation and related linear/general/quadratic constraints.
    #[allow(clippy::type_complexity)]
    #[allow(clippy::too_many_arguments)]
    pub fn feas_relax(
        &mut self,
        ty: RelaxType,
        minrelax: bool,
        lb_pen: impl IntoIterator<Item = (Var, f64)>,
        ub_pen: impl IntoIterator<Item = (Var, f64)>,
        constr_pen: impl IntoIterator<Item = (Constr, f64)>,
    ) -> Result<(Option<f64>, Vec<Var>, Vec<Constr>, Vec<QConstr>)> {
        self.update()?;
        let n_old_vars = self.get_attr(attr::NumVars)? as usize;
        let n_old_constr = self.get_attr(attr::NumConstrs)? as usize;
        let n_old_genconstr = self.get_attr(attr::NumGenConstrs)? as usize;
        #[cfg(feature = "gurobi14")]
        let n_old_nlconstr = self.get_attr(attr::NumNLConstrs)?;
        let n_old_qconstr = self.get_attr(attr::NumQConstrs)? as usize;

        fn build_array<T, O>(
            model: &Model,
            iter: T,
            buf_size: usize,
        ) -> Result<(Option<Vec<f64>>, *const f64)>
        where
            T: IntoIterator<Item = (O, f64)>,
            O: ModelObject,
        {
            let mut iter = iter.into_iter().peekable();
            if iter.peek().is_some() {
                let mut vec = vec![super::INFINITY; buf_size];
                for (obj, weight) in iter {
                    vec[model.get_index(&obj)? as usize] = weight;
                }
                let ptr = vec.as_ptr();
                Ok((Some(vec), ptr))
            } else {
                Ok((None, std::ptr::null()))
            }
        }

        let (_lbpen, lbpen) = build_array(self, lb_pen, n_old_vars)?;
        let (_ubpen, ubpen) = build_array(self, ub_pen, n_old_vars)?;
        let (_rhspen, rhspen) = build_array(self, constr_pen, n_old_constr)?;

        let mut feasobj = crate::constants::GRB_UNDEFINED;
        self.check_apicall(unsafe {
            ffi::GRBfeasrelax(
                self.ptr,
                ty as c_int,
                minrelax as c_int,
                lbpen,
                ubpen,
                rhspen,
                &mut feasobj,
            )
        })?;
        let feasobj = if minrelax { Some(feasobj) } else { None };
        self.update()?;

        let lazy = self.update_mode_lazy()?;

        let n_vars = self.get_attr(attr::NumVars)? as usize;
        assert!(n_vars >= n_old_vars);
        let new_vars = (0..n_vars - n_old_vars)
            .map(|_| self.vars.add_new(lazy))
            .collect();

        let n_cons = self.get_attr(attr::NumConstrs)? as usize;
        assert!(n_cons >= n_old_constr);
        let new_cons = (0..n_cons - n_old_constr)
            .map(|_| self.constrs.add_new(lazy))
            .collect();

        let n_gencons = self.get_attr(attr::NumGenConstrs)? as usize;
        assert_eq!(n_gencons, n_old_genconstr);
        #[cfg(feature = "gurobi14")]
        assert_eq!(self.get_attr(attr::NumNLConstrs)?, n_old_nlconstr);

        let n_qcons = self.get_attr(attr::NumQConstrs)? as usize;
        assert!(n_qcons >= n_old_qconstr);
        let new_qcons = (0..n_qcons - n_old_qconstr)
            .map(|_| self.qconstrs.add_new(lazy))
            .collect();

        Ok((feasobj, new_vars, new_cons, new_qcons))
    }

    /// Capture a single scenario from a multi-scenario model. Use the `ScenarioNumber` parameter to indicate which
    /// scenario to capture. See the
    /// [manual](https://docs.gurobi.com/projects/optimizer/en/current/reference/)
    /// for details on multi-scenario models.
    pub fn single_scenario_model(&mut self) -> Result<Model> {
        let mut model_ptr: *mut ffi::GRBmodel = std::ptr::null_mut();
        self.check_apicall(unsafe {
            ffi::GRBsinglescenariomodel(self.as_mut_ptr(), &mut model_ptr)
        })?;
        assert!(!model_ptr.is_null());
        Model::from_raw(self.get_env(), model_ptr)
    }

    /// Set a piecewise-linear objective function for the variable.
    ///
    /// Given a sequence of points $(x_1, y_1), \dots, (x_n, y_n)$, the piecewise-linear objective function
    /// $f(x)$ is defined as follows:
    /// $$
    ///   f(x) =
    ///   \begin{cases}
    ///     y_1 + \dfrac{y_2 - y_1}{x_2 - x_1} \\, (x - x_1)         & \text{if $x \leq x_1$}, \\\\
    ///   \\\\
    ///     y_i + \dfrac{y_{i+1} - y_i}{x_{i+1}-x_i} \\, (x - x_i)   & \text{if $x_i \leq x \leq x_{i+1}$}, \\\\
    ///   \\\\
    ///     y_n + \dfrac{y_n - y_{n-1}}{x_n-x_{n-1}} \\, (x - x_n)   & \text{if $x \geq x_n$},
    ///   \end{cases}
    /// $$
    ///
    /// The `Obj` attribute of the [`Var`] object will be set to 0.   To delete the piecewise-linear function on the
    /// variable, set the value of `Obj` attribute to non-zero.
    ///
    /// The `points` argument contains the pairs $(x_i,y_i)$ and must satisfy $x_i < x_{i+1}$.
    pub fn set_pwl_obj(
        &mut self,
        var: &Var,
        points: impl IntoIterator<Item = (f64, f64)>,
    ) -> Result<()> {
        let points = points.into_iter();
        let n = points.size_hint().0;
        crate::util::checked_count(n)?;
        let mut xvals = Vec::with_capacity(n);
        let mut yvals = Vec::with_capacity(n);
        for (x, y) in points {
            crate::util::checked_next_count(xvals.len())?;
            xvals.push(x);
            yvals.push(y);
        }

        self.check_apicall(unsafe {
            ffi::GRBsetpwlobj(
                self.ptr,
                self.get_index_build(var)?,
                crate::util::checked_count(xvals.len())?,
                xvals.as_ptr(),
                yvals.as_ptr(),
            )
        })
    }

    /// Retrieve the status of the model.
    pub fn status(&self) -> Result<Status> {
        self.get_attr(attr::Status)
    }

    impl_object_list_getter!(get_vars, Var, vars, "variables");

    impl_object_list_getter!(get_constrs, Constr, constrs, "constraints");

    impl_object_list_getter!(get_genconstrs, GenConstr, genconstrs, "general constraints");

    impl_object_list_getter!(get_qconstrs, QConstr, qconstrs, "quadratic constraints");

    impl_object_list_getter!(get_sos, SOS, sos, "SOS constraints");

    /// Remove a variable or constraint from the model.
    ///
    /// With Gurobi 14+, remove nonlinear constraints before the variables they use. Otherwise the
    /// next [`Model::update`] or optimization returns an [`Error::FromAPI`], but the variable is
    /// removed anyway. Later updates then succeed, although the constraint is no longer valid.
    pub fn remove<O: ModelObject>(&mut self, item: O) -> Result<()> {
        let lazy = self.update_mode_lazy()?;
        let im = O::idx_manager_mut(self);
        let idx = im.get_index(&item)?;
        im.remove(item, lazy)?;
        self.check_apicall(unsafe { O::gurobi_remove(self.ptr, &[idx]) })
    }

    /// Retrieve a single constant matrix coefficient of the model.
    pub fn get_coeff(&self, var: &Var, constr: &Constr) -> Result<f64> {
        let mut value = 0.0;
        self.check_apicall(unsafe {
            ffi::GRBgetcoeff(
                self.ptr,
                self.get_index_build(constr)?,
                self.get_index_build(var)?,
                &mut value,
            )
        })?;
        Ok(value)
    }

    /// Retrieve the quadratic terms of the objective as `(row variable, column variable, coefficient)`.
    ///
    /// Each tuple `(x, y, c)` represents `c * x * y`, including when `x == y`.
    /// Gurobi may combine duplicate terms and reorder variables and terms.
    /// Linear objective coefficients and the constant are available through `Obj` and `ObjCon`.
    /// This queries the last updated model; call [`Model::update`] to apply queued changes.
    ///
    /// # Errors
    /// Returns [`Error::ModelUpdateNeeded`] when the variable list needs an update,
    /// or [`Error::FromAPI`] if a Gurobi query fails.
    pub fn get_qobjective_terms(&self) -> Result<Vec<(Var, Var, f64)>> {
        let vars = self.get_vars()?;
        let mut n = self.get_attr(attr::NumQNZs)?;
        let mut row = vec![0; n as usize];
        let mut col = vec![0; n as usize];
        let mut val = vec![0.0; n as usize];
        self.check_apicall(unsafe {
            ffi::GRBgetq(
                self.ptr,
                &mut n,
                row.as_mut_ptr(),
                col.as_mut_ptr(),
                val.as_mut_ptr(),
            )
        })?;
        Ok((0..n as usize)
            .map(|i| (vars[row[i] as usize], vars[col[i] as usize], val[i]))
            .collect())
    }

    /// Retrieve linear and quadratic terms of a quadratic constraint.
    ///
    /// A quadratic tuple `(x, y, c)` represents `c * x * y`, including when
    /// `x == y`. Gurobi may combine duplicate terms and reorder variables and terms.
    /// These are left-hand-side terms; query `QCSense` and `QCRHS` for the sense
    /// and right-hand side. This queries the last updated model; call
    /// [`Model::update`] to apply queued changes.
    ///
    /// # Errors
    /// Returns [`Error::ModelObjectPending`], [`Error::ModelObjectRemoved`], or
    /// [`Error::ModelObjectMismatch`] for an invalid constraint handle;
    /// [`Error::ModelUpdateNeeded`] when the variable list needs an update; or
    /// [`Error::FromAPI`] if a Gurobi query fails.
    pub fn get_qconstr_terms(&self, constr: &QConstr) -> Result<QConstrTerms> {
        let index = self.get_index(constr)?;
        let vars = self.get_vars()?;
        let (mut nl, mut nq) = (0, 0);
        self.check_apicall(unsafe {
            ffi::GRBgetqconstr(
                self.ptr,
                index,
                &mut nl,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut nq,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        })?;
        let (mut li, mut lv, mut qr, mut qc, mut qv) = (
            vec![0; nl as usize],
            vec![0.0; nl as usize],
            vec![0; nq as usize],
            vec![0; nq as usize],
            vec![0.0; nq as usize],
        );
        self.check_apicall(unsafe {
            ffi::GRBgetqconstr(
                self.ptr,
                index,
                &mut nl,
                li.as_mut_ptr(),
                lv.as_mut_ptr(),
                &mut nq,
                qr.as_mut_ptr(),
                qc.as_mut_ptr(),
                qv.as_mut_ptr(),
            )
        })?;
        Ok(QConstrTerms {
            linear: (0..nl as usize)
                .map(|i| (vars[li[i] as usize], lv[i]))
                .collect(),
            quadratic: (0..nq as usize)
                .map(|i| (vars[qr[i] as usize], vars[qc[i] as usize], qv[i]))
                .collect(),
        })
    }

    /// Change a single constant matrix coefficient of the model.
    pub fn set_coeff(&mut self, var: &Var, constr: &Constr, value: f64) -> Result<()> {
        self.check_apicall(unsafe {
            ffi::GRBchgcoeffs(
                self.ptr,
                1,
                &self.get_index_build(constr)?,
                &self.get_index_build(var)?,
                &value,
            )
        })
    }

    /// Change a set of constant matrix coefficients of the model.
    pub fn set_coeffs(
        &mut self,
        coeffs: impl IntoIterator<Item = (Var, Constr, f64)>,
    ) -> Result<()> {
        let (vind, cind, val) = self.build_idx_arrays_obj_obj(coeffs.into_iter())?;
        self.check_apicall(unsafe {
            ffi::GRBchgcoeffs(
                self.as_mut_ptr(),
                crate::util::checked_count(vind.len())?,
                cind.as_ptr(),
                vind.as_ptr(),
                val.as_ptr(),
            )
        })
    }

    // add quadratic terms of objective function.
    fn add_qpterms_indices(&mut self, qrow: &[i32], qcol: &[i32], qval: &[f64]) -> Result<()> {
        self.check_add_apicall(unsafe {
            ffi::GRBaddqpterms(
                self.ptr,
                Self::sparse_count(qval.len())?,
                qrow.as_ptr(),
                qcol.as_ptr(),
                qval.as_ptr(),
            )
        })
    }

    pub(crate) fn check_apicall(&self, error: ffi::c_int) -> Result<()> {
        if error != 0 {
            return Err(self.env.error_from_api(error));
        }
        Ok(())
    }

    /// Like [`Model::check_apicall`], for native calls that add to the model.
    ///
    /// When such a call fails, Gurobi discards every modification since the
    /// last update.
    pub(crate) fn check_add_apicall(&mut self, error: ffi::c_int) -> Result<()> {
        if error != 0 {
            let err = self.env.error_from_api(error);
            self.discard_pending();
            return Err(err);
        }
        Ok(())
    }

    fn discard_pending(&mut self) {
        self.vars.discard_pending();
        self.constrs.discard_pending();
        self.genconstrs.discard_pending();
        self.qconstrs.discard_pending();
        self.sos.discard_pending();
        #[cfg(feature = "gurobi14")]
        self.nlconstrs.discard_pending();
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        if crate::util::process_is_exiting() {
            return;
        }
        // Note: This method runs *before* the `drop()` method on the env inside the model
        // so we free the GRBModel before the GRBEnv, as per the Gurobi docs.
        unsafe { ffi::GRBfreemodel(self.ptr) };
    }
}

/// A handle to an [`AsyncModel`] which is currently solving.
pub struct AsyncHandle(Model);

impl AsyncHandle {
    /// Retrieve current the `attr::Status` of the model.
    pub fn status(&self) -> Result<Status> {
        self.0.status()
    }

    /// Retrieve the current `attr::ObjVal` of the model.
    pub fn obj_val(&self) -> Result<f64> {
        self.0.get_attr(attr::ObjVal)
    }

    /// Retrieve the current  `attr::ObjBound` of the model.
    pub fn obj_bnd(&self) -> Result<f64> {
        self.0.get_attr(attr::ObjBound)
    }

    /// Retrieve the current `attr::IterCount` of the model.
    pub fn iter_cnt(&self) -> Result<f64> {
        self.0.get_attr(attr::IterCount)
    }

    /// Retrieve the current `attr::BarIterCount` of the model.
    pub fn bar_iter_cnt(&self) -> Result<i32> {
        self.0.get_attr(attr::BarIterCount)
    }

    /// Retrieve the current `attr::NodeCount` of the model.
    pub fn node_cnt(&self) -> Result<f64> {
        self.0.get_attr(attr::NodeCount)
    }

    /// Wait for optimisation to finish.
    ///
    /// # Errors
    /// An [`Error::FromAPI`] may occur during optimisation, in which case it is stored in the `Result`.
    pub fn join(self) -> (AsyncModel, Result<()>) {
        let errors = self.0.check_apicall(unsafe { ffi::GRBsync(self.0.ptr) });
        (AsyncModel(self.0), errors)
    }

    /// Send a request to Gurobi to terminate optimization.  Optimization may not finish immediately.
    ///
    /// # Example
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// use gurobi_rs::AsyncModel;
    /// let e = Env::new("")?;
    /// let m = Model::with_env("async", e)?;
    /// # /*
    ///   ...
    /// # */
    /// let m = AsyncModel::new(m);
    /// // discard `AsyncModel` on failure and panic
    /// let handle = m.optimize().map_err(|(_, e)| e).unwrap();
    /// # /*
    ///   ...
    /// # */
    /// handle.terminate();
    /// # let (m, errors) = handle.join();
    /// # errors?;
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn terminate(&self) {
        self.0.terminate();
    }
}

/// A wrapper around [`Model`] that supports async optimisation in the background.
///
///  From the Gurobi [manual](https://docs.gurobi.com/projects/optimizer/en/current/reference/), regarding solving models asynchronously:
///
/// *"[modifying or performing non-permitted] calls on the running model, **or on any other models that were built within the same Gurobi environment**,
///  will fail with error code `OPTIMIZATION_IN_PROGRESS`."*
///
/// For this reason, creating an `AsyncModel` requires a [`Model`] whose [`Env`] wasn't previously been used to construct other models.
///
/// `Model` implements `From<AsyncModel>`, so you can recover the `Model` using `.into()` (see examples).
pub struct AsyncModel(Model);

impl AsyncModel {
    /// # Panics
    /// This function will panic if the `model` does not have sole ownership over its `Env`.  This means
    /// the `Model` cannot be created with [`Model::new`], instead you must use [`Model::with_env`].
    /// # Examples
    ///
    /// This example panics because `env` has two references - inside `m` and the bound variable in the current scope
    /// ```should_panic
    /// use gurobi_rs::prelude::*;
    /// use gurobi_rs::AsyncModel;
    ///
    /// let env = Env::new("")?;
    /// let mut m = Model::with_env("model", &env)?;
    /// let mut m =  AsyncModel::new(m); // panic - env is still in scope
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    /// This is easily resolved by ensuring `env` is no longer in scope when the `AsyncModel` is created.
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// # use gurobi_rs::AsyncModel;
    /// # let env = Env::new("")?;
    /// let mut m = Model::with_env("model", &env)?;
    /// drop(env);
    /// let mut m =  AsyncModel::new(m); // ok
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    /// You can also pass an owned `Env` to `Model::with_env`:
    /// ```
    /// # use gurobi_rs::prelude::*;
    /// # use gurobi_rs::AsyncModel;
    /// # let env = Env::new("")?;
    /// let mut m = Model::with_env("model", env)?;
    /// let mut m =  AsyncModel::new(m); // also ok
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    /// This example panics because `m` uses the default `Env`, which is also stored globally.
    /// `Model`s created with [`Model::new`] can never be made into `AsyncModel`s for this reason.
    /// ```should_panic
    /// # use gurobi_rs::prelude::*;
    /// # use gurobi_rs::AsyncModel;
    /// let m = Model::new("model1")?;
    /// let m =  AsyncModel::new(m); // panic
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    ///
    pub fn new(model: Model) -> AsyncModel {
        assert!(
            !model.env.is_shared(),
            "Cannot create async model - environment is used in other models"
        );
        AsyncModel(model)
    }

    /// Optimize the model on another thread.  This method will always trigger a [`Model::update`] on the underlying `Model`.
    ///
    /// On success, returns an [`AsyncHandle`] that provides a limited API for model queries.
    /// The `AsyncModel` can be retrieved by calling [`AsyncHandle::join`](crate::AsyncHandle::join).
    ///
    /// # Errors
    /// An `gurobi_rs::Error::FromAPI` may occur.  In this case, the `Err` variant contains this error
    /// and gives back ownership of this `AsyncModel` in a `Box`.
    ///
    /// # Examples
    /// ```
    /// use gurobi_rs::prelude::*;
    /// use gurobi_rs::AsyncModel;
    ///
    /// let mut m = Model::with_env("model", &Env::new("")?)?;
    /// let x = add_ctsvar!(m, obj: 2)?;
    /// let y = add_intvar!(m, bounds: 0..100)?;
    /// m.add_constr("c0", c!(x <= y - 0.5 ))?;
    /// let m = AsyncModel::new(m);
    ///
    /// let handle = match m.optimize() {
    ///   Err((_, e)) => panic!("{}", e),
    ///   Ok(h) => h
    /// };
    ///
    /// println!("The model has explored {} MIP nodes so far", handle.node_cnt()?);
    /// let (m, errors) = handle.join(); // the AsyncModel is always returned
    /// errors?; // optimisation errors - as if Model::optimize were called.
    /// let m: Model = m.into(); // get original Model back
    /// # Ok::<(), gurobi_rs::Error>(())
    /// ```
    pub fn optimize(mut self) -> std::result::Result<AsyncHandle, (Box<Self>, Error)> {
        match self.0.update().and_then(|()| {
            self.0
                .check_apicall(unsafe { ffi::GRBoptimizeasync(self.0.ptr) })
        }) {
            Ok(()) => Ok(AsyncHandle(self.0)),
            Err(e) => Err((Box::new(self), e)),
        }
    }
}

// TODO: check that multi-objective and scenario optimisation work/are usable

impl std::convert::From<AsyncModel> for Model {
    fn from(model: AsyncModel) -> Model {
        model.0
    }
}

#[cfg(feature = "gurobi14")]
#[path = "model/nonlinear.rs"]
mod nonlinear;
#[cfg(feature = "gurobi14")]
pub use nonlinear::{NLExprTree, NLNode};

#[path = "model/raw_csr.rs"]
mod raw_csr;

#[cfg(test)]
mod tests {
    use super::*;
    extern crate self as gurobi_rs;

    #[test]
    fn model_id_factory() {
        let mut env = Env::new("").unwrap();
        env.set(param::OutputFlag, 0).unwrap();

        let mut m1 = Model::with_env("test1", &env).unwrap();
        let mut m2 = Model::with_env("test2", &env).unwrap();

        let x1 = add_var!(m1, Binary,  name:"x1").unwrap();
        let x2 = add_var!(m2, Binary,  name:"x2").unwrap();
        assert_ne!(m1.id, m2.id);

        assert_eq!(x1.model_id, m1.id);
        assert_eq!(x1.id, 0);
        assert_eq!(x2.model_id, m2.id);
        assert_eq!(x2.id, 0);
    }

    #[test]
    fn eager_update() {
        let mut model = Model::new("test").unwrap();
        assert_eq!(model.get_param(param::UpdateMode).unwrap(), 1);
        assert!(!model.update_mode_lazy().unwrap());
        let x = add_binvar!(model, name:"x").unwrap();
        let y = add_binvar!(model, name:"y").unwrap();
        let c1 = model.add_constr("c1", c!(x + y <= 1)).unwrap(); // should work fine

        assert_eq!(model.get_attr(attr::NumVars).unwrap(), 0);
        assert!(model.get_index(&x).is_err());
        assert_eq!(model.get_index_build(&x).unwrap(), 0);
        assert!(model.get_index(&y).is_err());
        assert_eq!(model.get_index_build(&y).unwrap(), 1);
        assert_eq!(model.get_index_build(&c1).unwrap(), 0);

        model.update().unwrap();
        assert_eq!(model.get_attr(attr::NumVars).unwrap(), 2);
        assert_eq!(model.get_index(&x).unwrap(), 0);
        assert_eq!(model.get_index(&y).unwrap(), 1);

        let z = add_binvar!(model, name:"z").unwrap();
        assert_eq!(model.get_attr(attr::NumVars).unwrap(), 2);
        assert_eq!(model.get_index(&x).unwrap(), 0);
        assert_eq!(model.get_index(&y).unwrap(), 1);
        assert!(model.get_index(&z).is_err());
        assert_eq!(model.get_index_build(&z).unwrap(), 2);

        model.remove(y).unwrap();
        assert!(matches!(
            model.add_constr("invalid", c!(z + y <= 1)),
            Err(Error::ModelObjectRemoved)
        ));
        let c2 = model.add_constr("c2", c!(z <= 1)).unwrap();
        assert_eq!(model.get_index_build(&c2).unwrap(), 1);
        assert_eq!(model.get_attr(attr::NumVars).unwrap(), 2);
        assert_eq!(model.get_index(&x).unwrap(), 0);
        assert_eq!(model.get_index(&y), Err(Error::ModelObjectRemoved)); // No longer available
        assert!(model.get_index(&z).is_err());
        assert_eq!(model.get_index_build(&z).unwrap(), 2);

        let w = add_binvar!(model, name:"w").unwrap();
        assert_eq!(model.get_attr(attr::NumVars).unwrap(), 2);
        assert_eq!(model.get_index(&x).unwrap(), 0);
        assert_eq!(model.get_index(&y), Err(Error::ModelObjectRemoved)); // No longer available
        assert!(model.get_index(&z).is_err());
        assert_eq!(model.get_index_build(&z).unwrap(), 2);
        assert!(model.get_index(&w).is_err());
        assert_eq!(model.get_index_build(&w).unwrap(), 3);

        model.update().unwrap();
        assert_eq!(model.get_attr(attr::NumVars).unwrap(), 3);
        assert_eq!(model.get_attr(attr::NumNZs).unwrap(), 2); // start with 2 constraints with 2 vars = 2 x 2 = 4, minus where y appears twice = 4 - 2 = 2
        assert_eq!(model.get_index(&x).unwrap(), 0);
        assert!(model.get_index(&y).is_err());
        assert_eq!(model.get_index(&z).unwrap(), 1);
        assert_eq!(model.get_index(&w).unwrap(), 2);

        assert_eq!(
            model.get_obj_attr(attr::VarName, &x).unwrap(),
            "x".to_string()
        );
        assert_eq!(
            model.get_obj_attr(attr::VarName, &z).unwrap(),
            "z".to_string()
        );
        assert_eq!(
            model.get_obj_attr(attr::VarName, &w).unwrap(),
            "w".to_string()
        );
    }

    #[test]
    fn lazy_update() {
        let mut env = Env::new("").unwrap();
        env.set(param::OutputFlag, 0).unwrap();
        env.set(param::UpdateMode, 0).unwrap();
        let mut model = Model::with_env("bug", &env).unwrap();
        assert!(model.update_mode_lazy().unwrap());

        let x = add_binvar!(model, name:"x").unwrap();
        let y = add_binvar!(model, name:"y").unwrap();
        assert_eq!(model.get_attr(attr::NumVars).unwrap(), 0);
        assert_eq!(
            model.get_index_build(&x).unwrap_err(),
            Error::ModelObjectPending
        );
        assert_eq!(
            model.get_index_build(&y).unwrap_err(),
            Error::ModelObjectPending
        );
        model.add_constr("c1", c!(x + y <= 1)).unwrap_err();

        model.update().unwrap();
        assert_eq!(model.get_attr(attr::NumVars).unwrap(), 2);
        assert_eq!(model.get_index(&x).unwrap(), 0);
        assert_eq!(model.get_index(&y).unwrap(), 1);
        let c1 = model.add_constr("c1", c!(x + y <= 1)).unwrap();

        model.remove(y).unwrap();
        let z = add_binvar!(model, name:"z").unwrap();
        let w = add_binvar!(model, name:"w").unwrap();
        assert_eq!(model.get_attr(attr::NumVars).unwrap(), 2);
        assert_eq!(model.get_index(&x).unwrap(), 0);
        assert_eq!(model.get_index(&y).unwrap_err(), Error::ModelObjectRemoved); // this is updated instantly
        assert_eq!(
            model.get_index_build(&z).unwrap_err(),
            Error::ModelObjectPending
        );
        assert_eq!(
            model.get_index_build(&w).unwrap_err(),
            Error::ModelObjectPending
        );

        model.update().unwrap();
        assert_eq!(model.get_attr(attr::NumVars).unwrap(), 3);
        assert_eq!(model.get_index(&x).unwrap(), 0);
        assert_eq!(model.get_index(&y).unwrap_err(), Error::ModelObjectRemoved);
        assert_eq!(model.get_index(&z).unwrap(), 1);
        assert_eq!(model.get_index(&w).unwrap(), 2);
        assert_eq!(model.get_index(&c1).unwrap(), 0);

        assert_eq!(
            model.get_obj_attr(attr::VarName, &x).unwrap(),
            "x".to_string()
        );
        assert_eq!(
            model.get_obj_attr(attr::VarName, &z).unwrap(),
            "z".to_string()
        );
        assert_eq!(
            model.get_obj_attr(attr::VarName, &w).unwrap(),
            "w".to_string()
        );
    }

    #[test]
    fn model_obj_size() {
        assert_eq!(std::mem::size_of::<Var>(), 8);
        assert_eq!(std::mem::size_of::<QConstr>(), 8);
        assert_eq!(std::mem::size_of::<Constr>(), 8);
        assert_eq!(std::mem::size_of::<GenConstr>(), 8);
        assert_eq!(std::mem::size_of::<SOS>(), 8);
    }

    #[test]
    fn multiple_models() {
        let mut env = Env::new("").unwrap();
        env.set(param::OutputFlag, 0).unwrap();
        assert_eq!(env.get(param::UpdateMode).unwrap(), 1);

        let mut model1 = Model::with_env("model1", &env).unwrap();
        let mut model2 = Model::with_env("model1", &env).unwrap();

        let x1 = add_binvar!(model1, name:"x1").unwrap();
        let y1 = add_binvar!(model1, name:"y1").unwrap();
        let x2 = add_binvar!(model2, name:"x2").unwrap();
        let y2 = add_binvar!(model2, name:"y2").unwrap();

        model1.add_constr("", c!(x1 <= y1)).unwrap();
        model2.add_constr("", c!(x2 <= y2)).unwrap();
        assert_eq!(
            model1.add_constr("", c!(x2 <= y1)).unwrap_err(),
            Error::ModelObjectMismatch
        );
        assert_eq!(
            model1.add_constr("", c!(x1 <= y2)).unwrap_err(),
            Error::ModelObjectMismatch
        );

        model1.update().unwrap();
        model2.update().unwrap();

        assert_eq!(
            model1.get_obj_attr(attr::VarName, &x1).unwrap(),
            "x1".to_string()
        );
        assert_eq!(
            model1.get_obj_attr(attr::VarName, &y1).unwrap(),
            "y1".to_string()
        );
        assert_eq!(
            model2.get_obj_attr(attr::VarName, &x2).unwrap(),
            "x2".to_string()
        );
        assert_eq!(
            model2.get_obj_attr(attr::VarName, &y2).unwrap(),
            "y2".to_string()
        );

        assert_eq!(
            model1.get_obj_attr(attr::VarName, &y2).unwrap_err(),
            Error::ModelObjectMismatch
        );
        assert_eq!(
            model2.get_obj_attr(attr::VarName, &x1).unwrap_err(),
            Error::ModelObjectMismatch
        );
    }

    #[test]
    fn new_model_copies_env() -> Result<()> {
        let mut env = Env::new("")?;
        env.set(param::OutputFlag, 0)?;
        let mut model = Model::with_env("test", &env)?;
        let model_env = model.get_env_mut();
        // assert_eq!(model.get)

        model_env.set(param::OutputFlag, 1)?;
        assert_eq!(model_env.get(param::OutputFlag), Ok(1));
        assert_eq!(env.get(param::OutputFlag), Ok(0));

        assert_ne!(model_env.as_ptr(), env.as_ptr());
        Ok(())
    }

    #[test]
    fn new_model_copies_env_drop() -> Result<()> {
        let mut env = Env::new("")?;
        env.set(param::OutputFlag, 0)?;
        let mut model = Model::with_env("test", &env)?;
        drop(env); // frees underlying GRBEnv
        let model_env = model.get_env_mut();
        model_env.set(param::OutputFlag, 1)?;
        assert_eq!(model_env.get(param::OutputFlag), Ok(1));
        Ok(())
    }

    #[test]
    fn model_copy_copies_env() -> Result<()> {
        let mut env = Env::new("")?;
        env.set(param::OutputFlag, 0)?;
        let mut m1 = Model::with_env("m1", &env)?;
        let m2 = m1.try_clone()?;

        let m1_env = m1.get_env_mut();
        let m2_env = m2.get_env();

        m1_env.set(param::OutputFlag, 1)?;

        assert_eq!(m1_env.get(param::OutputFlag), Ok(1));
        assert_eq!(m2_env.get(param::OutputFlag), Ok(0));
        Ok(())
    }

    #[test]
    fn fixed_mip_model_copies_env() -> Result<()> {
        let mut m = Model::new("")?;
        m.set_param(param::OutputFlag, 0)?;
        let x = add_var!(m, Continuous, name:"x")?;
        let y = add_binvar!(m, name:"y")?;

        m.add_constr("c1", c!(x + y <= 1))?;
        m.add_constr("c1", c!(x - y <= 2))?;

        m.optimize()?;
        let fixed = m.fixed()?;
        assert_eq!(fixed.get_attr(attr::IsMIP)?, 0);
        assert_eq!(fixed.get_env().get(param::OutputFlag)?, 0);

        m.get_env_mut().set(param::OutputFlag, 1)?;
        assert_eq!(fixed.get_env().get(param::OutputFlag)?, 0);

        assert_ne!(m.get_env().as_ptr(), fixed.get_env().as_ptr());

        Ok(())
    }

    #[test]
    fn read_model_copies_env() -> Result<()> {
        let env = Env::new("")?;
        let m1 = Model::with_env("test", &env)?;
        let filename = "test_read_model_copies_env.lp";
        m1.write(filename)?;
        let m2 = Model::from_file_with_env(filename, &env)?;
        assert_ne!(m2.get_env().as_ptr(), m1.get_env().as_ptr());
        Ok(())
    }

    #[test]
    fn copy_env_model_to_model() -> Result<()> {
        let env = Env::new("")?;
        let m1 = Model::with_env("", &env)?;
        let m2 = Model::with_env("", m1.get_env())?;

        assert_ne!(m1.get_env().as_ptr(), m2.get_env().as_ptr());
        Ok(())
    }

    #[test]
    fn objective_constant() -> Result<()> {
        let mut m = Model::new("")?;
        let x = add_ctsvar!(m)?;
        m.set_objective(x + 1, Minimize)?; // x has ub of 0
        m.optimize()?;
        assert_eq!(m.get_attr(attr::ObjVal)?.round() as usize, 1); // obj = x^* + 1 = 0 + 1
        Ok(())
    }
}
