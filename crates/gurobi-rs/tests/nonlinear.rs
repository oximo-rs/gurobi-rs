//! Nonlinear constraints and objectives (Gurobi 14+).
#![cfg(feature = "gurobi14")]

use gurobi_rs::Error;
use gurobi_rs::Opcode::{Constant, Exp, Minus, Plus, Pow, Variable};
use gurobi_rs::prelude::*;

fn model(name: &str) -> gurobi_rs::Result<(Model, Var, Var)> {
    let mut env = Env::new("")?;
    env.set(param::OutputFlag, 0)?;
    let mut model = Model::with_env(name, &env)?;
    let x = add_ctsvar!(model, name: "x", bounds: 0..10)?;
    let y = add_ctsvar!(model, name: "y", bounds: 0..10)?;
    model.update()?;
    Ok((model, x, y))
}

fn exp(var: Var) -> NLExprTree {
    NLExprTree::op(Exp, [var.into()])
}

fn add(m: &mut Model, name: &str, t: &NLExprTree, rhs: f64) -> gurobi_rs::Result<NLConstr> {
    m.add_nlconstr(name, t, ConstrSense::Less, rhs)
}

fn assert_close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-3, "{a} != {b}");
}

#[test]
fn constraints_solve_query_and_remove() -> gurobi_rs::Result<()> {
    let (mut m, x, y) = model("nlconstr")?;
    m.set_objective(x + y, Maximize)?;
    let a = add(&mut m, "a", &exp(x), 5.0)?;
    let b = add(&mut m, "b", &exp(y), 7.0)?;
    assert_eq!(m.get_nlconstrs().unwrap_err(), Error::ModelUpdateNeeded);
    assert_eq!(
        m.get_nlconstr_by_name("a").unwrap_err(),
        Error::ModelUpdateNeeded
    );

    m.optimize()?;
    assert_close(m.get_obj_attr(attr::X, &x)?, 5f64.ln());
    assert_close(m.get_obj_attr(attr::X, &y)?, 7f64.ln());
    assert_eq!(m.get_attr(attr::NumNLConstrs)?, 2);
    assert_eq!(m.get_attr(attr::NumGenConstrs)?, 0);
    assert_eq!(m.get_attr(attr::IsNLP)?, 1);

    assert_eq!(m.get_nlconstrs()?, &[a, b]);
    assert_eq!(m.get_nlconstr_by_name("b")?, Some(b));
    assert_eq!(m.get_nlconstr_by_name("missing")?, None);
    assert_eq!(m.get_nlconstr_tree(&a)?, exp(x));
    assert_eq!(m.get_nlconstr_tree(&b)?, exp(y));

    m.remove(a)?;
    m.optimize()?;
    assert_close(m.get_obj_attr(attr::X, &x)?, 10.0);
    assert_close(m.get_obj_attr(attr::X, &y)?, 7f64.ln());
    assert_eq!(m.get_nlconstrs()?, &[b]);
    assert_eq!(m.get_nlconstr_tree(&b)?, exp(y));
    assert_eq!(
        m.get_nlconstr_tree(&a).unwrap_err(),
        Error::ModelObjectRemoved
    );

    Ok(())
}

#[test]
fn constraint_attributes() -> gurobi_rs::Result<()> {
    let (mut m, x, _) = model("nlconstr-attrs")?;
    m.set_objective(1 * x, Maximize)?;
    let c = add(&mut m, "c", &exp(x), 5.0)?;
    m.update()?;
    assert_eq!(m.get_obj_attr(attr::NLCSense, &c)?, ConstrSense::Less);
    assert_eq!(
        m.get_obj_attr_batch(attr::NLCSense, [c])?,
        [ConstrSense::Less]
    );
    assert_eq!(m.get_obj_attr(attr::NLCRHS, &c)?, 5.0);
    assert_eq!(m.get_obj_attr(attr::NLCName, &c)?, "c");

    m.set_obj_attr(attr::NLCSense, &c, ConstrSense::Equal)?;
    m.set_obj_attr(attr::NLCRHS, &c, 3.0)?;
    m.set_obj_attr(attr::NLCName, &c, "renamed")?;
    m.set_obj_attr(attr::NLCTag, &c, "tag")?;
    m.optimize()?;
    assert_close(m.get_obj_attr(attr::X, &x)?, 3f64.ln());
    assert_eq!(m.get_obj_attr(attr::NLCSense, &c)?, ConstrSense::Equal);
    assert_close(m.get_obj_attr(attr::NLCSlack, &c)?, 0.0);
    assert_eq!(m.get_obj_attr(attr::NLCTag, &c)?, "tag");
    assert_eq!(m.get_nlconstr_by_name("renamed")?, Some(c));

    Ok(())
}

#[test]
fn trees_are_built_in_gurobi_order_and_round_trip() -> gurobi_rs::Result<()> {
    let (mut m, x, y) = model("nl-round-trip")?;

    // (exp(x) - y) + x^2
    let difference = NLExprTree::op(Minus, [exp(x), y.into()]);
    let power = NLExprTree::op(Pow, [x.into(), 2.0.into()]);
    let tree = NLExprTree::op(Plus, [difference, power]);
    let nodes = [
        (NLNode::Op(Plus), None),
        (NLNode::Op(Minus), Some(0)),
        (NLNode::Op(Exp), Some(1)),
        (NLNode::Var(x), Some(2)),
        (NLNode::Var(y), Some(1)),
        (NLNode::Op(Pow), Some(0)),
        (NLNode::Var(x), Some(5)),
        (NLNode::Const(2.0), Some(5)),
    ];
    assert_eq!(tree.nodes(), &nodes);
    assert_eq!(NLExprTree::from_nodes(nodes)?, tree);

    let c = add(&mut m, "c", &tree, 5.0)?;
    m.update()?;
    add_ctsvar!(m)?;
    assert_eq!(m.get_nlconstr_tree(&c)?, tree);

    Ok(())
}

#[test]
fn malformed_trees_are_rejected() -> gurobi_rs::Result<()> {
    let (op, constant) = (NLNode::Op(Exp), NLNode::Const(1.0));
    let malformed: [&[(NLNode, Option<usize>)]; 5] = [
        &[],
        &[(op, Some(0))],
        &[(op, None), (constant, None)],
        &[(op, None), (constant, Some(1))],
        &[(op, None), (constant, Some(2))],
    ];

    for nodes in malformed {
        let tree = NLExprTree::from_nodes(nodes.iter().copied());
        assert!(matches!(tree, Err(Error::AlgebraicError(_))), "{nodes:?}");
    }

    let (mut m, x, _) = model("nl-invalid")?;
    let (_other, foreign, _) = model("nl-other")?;
    m.set_param(param::UpdateMode, 0)?;
    let pending = add_ctsvar!(m)?;
    let removed = add_ctsvar!(m)?;
    m.update()?;
    m.remove(removed)?;
    let still_pending = add_ctsvar!(m)?;
    assert!(add(&mut m, "ok", &exp(pending), 1.0).is_ok());

    for (var, expected) in [
        (foreign, Error::ModelObjectMismatch),
        (removed, Error::ModelObjectRemoved),
        (still_pending, Error::ModelObjectPending),
    ] {
        assert_eq!(add(&mut m, "c", &exp(var), 1.0).unwrap_err(), expected);
        let objective = m.set_nl_objective(&exp(var), Minimize);
        assert_eq!(objective.unwrap_err(), expected);
    }
    for leaf in [Constant, Variable] {
        let tree = NLExprTree::op(leaf, [x.into()]);
        let constr = add(&mut m, "c", &tree, 1.0);
        assert!(matches!(constr, Err(Error::AlgebraicError(_))));
    }

    m.update()?;
    assert_eq!(m.get_attr(attr::NumNLConstrs)?, 1);
    assert_eq!(m.get_nl_objective()?, None);

    Ok(())
}

#[test]
fn removing_a_used_variable_fails_the_next_update_only() -> gurobi_rs::Result<()> {
    let (mut m, x, y) = model("nl-remove-var")?;
    let c = add(&mut m, "c", &exp(x), 5.0)?;
    m.update()?;
    m.remove(x)?;
    assert!(matches!(m.update(), Err(Error::FromAPI(..))));

    m.update()?;
    assert_eq!(m.get_vars()?, &[y]);
    assert_eq!(m.get_nlconstr_tree(&c)?, exp(y));

    m.remove(y)?;
    let _ = m.update();
    let tree = m.get_nlconstr_tree(&c);
    assert!(matches!(tree, Err(Error::AlgebraicError(_))), "{tree:?}");

    Ok(())
}

#[test]
fn copies_and_failed_adds_keep_handles_consistent() -> gurobi_rs::Result<()> {
    let (mut m, x, y) = model("nl-handles")?;
    let a = add(&mut m, "a", &exp(x), 5.0)?;
    assert_eq!(m.try_clone().err(), Some(Error::ModelUpdateNeeded));
    m.update()?;

    let copy = m.try_clone()?;
    let copied = copy.get_nlconstrs()?;
    assert_eq!(copied.len(), 1);

    let copied_x = copy.get_vars()?[0];
    assert_eq!(copy.get_nlconstr_tree(&copied[0])?, exp(copied_x));
    assert_eq!(
        m.get_nlconstr_tree(&copied[0]).unwrap_err(),
        Error::ModelObjectMismatch
    );

    let b = add(&mut m, "b", &exp(y), 5.0)?;
    let childless = add(&mut m, "", &NLExprTree::op(Exp, []), 1.0);
    assert!(matches!(childless, Err(Error::FromAPI(..))));
    let c = add(&mut m, "c", &exp(y), 7.0)?;
    m.update()?;
    assert_eq!(m.get_nlconstrs()?, &[a, c]);
    assert_eq!(m.get_attr(attr::NumNLConstrs)?, 2);
    assert_eq!(m.get_obj_attr(attr::NLCName, &c)?, "c");
    assert_eq!(
        m.get_nlconstr_tree(&b).unwrap_err(),
        Error::ModelObjectRemoved
    );

    Ok(())
}

#[test]
fn failed_objective_keeps_handles_consistent() -> gurobi_rs::Result<()> {
    let (mut m, x, y) = model("nlobj-failed")?;
    let c = add(&mut m, "c", &exp(x), 5.0)?;
    m.remove(y)?;
    let failed = m.set_nl_objective(&NLExprTree::op(Exp, []), Minimize);
    assert!(matches!(failed, Err(Error::FromAPI(..))));
    m.update()?;
    let native = (m.get_attr(attr::NumVars)?, m.get_attr(attr::NumNLConstrs)?);
    let handles = (m.get_vars()?.len() as i32, m.get_nlconstrs()?.len() as i32);
    assert_eq!(native, handles);
    assert_eq!(m.get_vars()?, &[x]);
    assert_eq!(m.get_nlconstrs()?, &[c]);

    Ok(())
}

#[test]
fn objective_is_added_to_the_linear_part_until_replaced() -> gurobi_rs::Result<()> {
    let (mut m, x, y) = model("nlobj")?;
    let t = exp(x);
    assert_eq!(m.get_nl_objective()?, None);
    m.del_nl_objective()?;

    // min exp(x) - 2x + (y - 3)^2, at x = ln 2, y = 3
    m.set_objective(-2 * x + y * y - 6 * y + 9, Maximize)?;
    m.set_nl_objective(&t, Minimize)?;
    m.optimize()?;
    assert_eq!(m.get_nl_objective()?, Some(t.clone()));
    assert_close(m.get_attr(attr::ObjVal)?, 2.0 - 2.0 * 2f64.ln());

    let sum = NLExprTree::op(Plus, [exp(x), exp(y)]);
    m.set_nl_objective(&sum, Minimize)?;
    m.update()?;
    assert_eq!(m.get_nl_objective()?, Some(sum));
    assert_eq!(m.get_obj_attr(attr::Obj, &x)?, -2.0);

    m.del_nl_objective()?;
    m.optimize()?;
    assert_eq!(m.get_nl_objective()?, None);
    assert_close(m.get_attr(attr::ObjVal)?, -20.0);

    m.set_nl_objective(&t, Minimize)?;
    m.set_objective(x + 1, Minimize)?;
    m.optimize()?;
    assert_eq!(m.get_nl_objective()?, None);
    assert_close(m.get_attr(attr::ObjVal)?, 1.0);

    m.set_nl_objective(&t, Minimize)?;
    m.set_objective_sparse([(x, 1.0)], [], 2.0, Minimize)?;
    m.optimize()?;
    assert_eq!(m.get_nl_objective()?, None);
    assert_close(m.get_attr(attr::ObjVal)?, 2.0);

    Ok(())
}

#[test]
fn feas_relax_keeps_nonlinear_constraints() -> gurobi_rs::Result<()> {
    let (mut m, x, _) = model("nl-relax")?;
    let c = add(&mut m, "c", &exp(x), 5.0)?;
    let infeasible = m.add_constr("lin", c!(x >= 3))?;
    m.feas_relax(RelaxType::Linear, false, [], [], [(infeasible, 1.0)])?;
    m.optimize()?;
    assert_close(m.get_attr(attr::ObjVal)?, 3.0 - 5f64.ln());
    assert_eq!(m.get_nlconstr_tree(&c)?, exp(x));

    Ok(())
}
