//! Callback locations whose native codes differ between similar getters.
#![cfg(any(feature = "gurobi12", feature = "gurobi13"))]

use gurobi_rs::prelude::*;

fn quiet_model(name: &str) -> gurobi_rs::Result<Model> {
    let mut env = Env::new("")?;
    env.set(param::OutputFlag, 0)?;
    Model::with_env(name, &env)
}

#[test]
fn multi_objective_getters_read_their_own_codes() -> anyhow::Result<()> {
    let mut m = quiet_model("multiobj")?;
    let x: Vec<Var> = (0..20).map(|_| add_binvar!(m)).collect::<Result<_, _>>()?;
    let weight = |i: usize| ((7 * i) % 11 + 3) as f64;
    let expr = x.iter().enumerate().map(|(i, &x)| weight(i) * x);
    m.add_constr("cap", c!(expr.grb_sum() <= 50))?;
    m.set_attr(attr::ModelSense, Maximize)?;
    m.set_attr(attr::NumObj, 2)?;
    for obj in 0..2 {
        m.set_param(param::ObjNumber, obj)?;
        m.set_attr(attr::ObjNPriority, 2 - obj)?;
        for (i, x) in x.iter().enumerate() {
            let coeff = ((5 + 4 * obj as usize) * i % 13 + 1) as f64;
            m.set_obj_attr(attr::ObjN, x, coeff)?;
        }
    }

    let mut seen = 0;
    let mut callback = |w: Where| {
        if let Where::MultiObj(ctx) = w {
            seen += 1;
            assert_eq!(ctx.status()?, Status::Optimal);
            let gap = ctx.mip_gap()?;
            assert!((0.0..=1e-3).contains(&gap), "gap {gap}");
            let iters = ctx.iter_cnt()?;
            assert!(iters >= 0.0 && iters.fract() == 0.0, "iterations {iters}");
        }
        Ok(())
    };
    m.optimize_with_callback(&mut callback)?;
    assert!(seen > 0);

    Ok(())
}

#[cfg(feature = "gurobi13")]
#[test]
fn pdhg_callback_reports_progress() -> anyhow::Result<()> {
    use gurobi_rs::callback::{CallbackLocation, CallbackMask};

    const N: usize = 40;
    let mut m = quiet_model("pdhg")?;
    m.set_param(param::Method, GRB_METHOD_PDHG)?;
    m.set_param(param::Presolve, 0)?;
    m.set_param(param::Crossover, 0)?;
    let mut x = Vec::new();
    for i in 0..N * N {
        let cost = ((i * 37) % 101 + 1) as f64;
        x.push(m.add_var("", Continuous, cost, 0.0, INFINITY, [])?);
    }
    for i in 0..N {
        let row = (0..N).map(|j| x[i * N + j]);
        m.add_constr("", c!(row.grb_sum() <= 12))?;
        let col = (0..N).map(|j| x[j * N + i]);
        m.add_constr("", c!(col.grb_sum() >= 10))?;
    }

    let mut last = None;
    let mut callback = |w: Where| {
        if let Where::Pdhg(ctx) = w {
            assert!(ctx.runtime()? >= 0.0);
            assert!(ctx.compl_viol()?.is_finite());
            last = Some((
                ctx.iter_cnt()?,
                ctx.prim_obj()?,
                ctx.dual_obj()?,
                ctx.prim_inf()?,
                ctx.dual_inf()?,
            ));
        }

        Ok(())
    };

    m.optimize_with_callback_filtered(&mut callback, CallbackLocation::Pdhg)?;
    assert!(CallbackMask::ALL.contains(CallbackLocation::Pdhg));

    let (iters, primal, dual, prim_inf, dual_inf) = last.expect("no PDHG callback");
    assert!(iters >= 0.0);
    assert!(primal.is_finite() && dual.is_finite());
    assert!(prim_inf >= 0.0 && dual_inf >= 0.0);

    Ok(())
}

#[cfg(feature = "gurobi13")]
#[test]
#[allow(deprecated)]
fn nonlinear_barrier_callback_reports_progress() -> anyhow::Result<()> {
    #[cfg(not(feature = "gurobi14"))]
    use gurobi_rs::Opcode::{Exp, Variable};

    let mut m = quiet_model("nlbar")?;
    let x = add_ctsvar!(m, bounds: -5..5, obj: -2)?;
    let y = add_ctsvar!(m, bounds: 0..200, obj: 1)?;
    m.update()?;
    #[cfg(not(feature = "gurobi14"))]
    {
        let data = [-1.0, f64::from(m.var_index(&x)?)];
        m.add_genconstr_nl("c", y, &[Exp as i32, Variable as i32], &data, &[-1, 0])?;
    }
    #[cfg(feature = "gurobi14")]
    {
        m.set_objective(-2 * x + 0 * y, Minimize)?;
        m.set_nl_objective(&NLExprTree::op(Opcode::Exp, [x.into()]), Minimize)?;
    }
    m.set_param(param::OptimalityTarget, 1)?;

    let mut seen = 0;
    let mut callback = |w: Where| {
        if let Where::NlBar(ctx) = w {
            seen += 1;
            assert!(ctx.iter_cnt()? >= 0);
            assert!(ctx.prim_obj()?.is_finite());
            assert!(ctx.prim_inf()? >= 0.0);
            assert!(ctx.dual_inf()? >= 0.0);
            assert!(ctx.compl_viol()?.is_finite());
        }
        Ok(())
    };

    m.optimize_with_callback(&mut callback)?;
    let status = m.status()?;
    assert!(
        matches!(status, Status::LocallyOptimal | Status::Optimal),
        "{status:?}"
    );
    assert!((m.get_attr(attr::ObjVal)? - (2.0 - 2.0 * 2f64.ln())).abs() < 1e-3);
    assert!(seen > 0);

    Ok(())
}
