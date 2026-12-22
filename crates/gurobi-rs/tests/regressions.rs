use gurobi_rs::callback::{CbResult, MipPhase};
use gurobi_rs::prelude::*;
use gurobi_rs::{Error, Result};

fn quiet_env() -> Result<Env> {
    let mut env = Env::new("")?;
    env.set(param::OutputFlag, 0)?;
    Ok(env)
}

#[test]
fn max_without_constant_ignores_zero() -> Result<()> {
    for (constant, expected) in [(None, -3.0), (Some(-1.0), -1.0)] {
        let mut m = Model::with_env("max", &quiet_env()?)?;
        let x = add_ctsvar!(m, bounds: -5..-5)?;
        let y = add_ctsvar!(m, bounds: -3..-3)?;
        let r = add_ctsvar!(m, bounds: -100..100)?;
        m.add_genconstr_max("max", r, [x, y], constant)?;
        m.optimize()?;
        assert!((m.get_obj_attr(attr::X, &r)? - expected).abs() < 1e-6);
    }

    Ok(())
}

#[test]
fn del_genconstrs_keeps_handles_consistent() -> Result<()> {
    let mut m = Model::with_env("del", &quiet_env()?)?;
    let x = add_ctsvar!(m)?;
    let y = add_ctsvar!(m)?;
    let g = (0..4)
        .map(|i| m.add_genconstr_abs(&format!("g{i}"), x, y))
        .collect::<Result<Vec<_>>>()?;
    assert_eq!(m.del_genconstrs([g[0]]), Err(Error::ModelObjectPending));

    m.update()?;
    m.del_genconstrs([g[0], g[2], g[0]])?;
    m.update()?;
    assert_eq!(m.get_attr(attr::NumGenConstrs)?, 2);
    assert_eq!(m.get_genconstrs()?, [g[1], g[3]]);
    assert_eq!(m.get_obj_attr(attr::GenConstrName, &g[1])?, "g1");
    assert_eq!(m.get_obj_attr(attr::GenConstrName, &g[3])?, "g3");
    assert_eq!(
        m.del_genconstrs([g[1], g[0]]),
        Err(Error::ModelObjectRemoved)
    );

    m.update()?;
    assert_eq!(m.get_genconstrs()?, [g[1], g[3]]);

    Ok(())
}

#[test]
fn feas_relax_returns_the_added_constraints() -> Result<()> {
    for ty in [RelaxType::Linear, RelaxType::Quadratic] {
        let mut m = Model::with_env("relax", &quiet_env()?)?;
        let x = add_ctsvar!(m, bounds: 0..10, obj: 1)?;
        let a = m.add_constr("a", c!(x >= 6))?;
        let b = m.add_constr("b", c!(x <= 4))?;
        m.update()?;

        let (_, _, constrs, qconstrs) = m.feas_relax(ty, true, [], [], [(a, 1.0), (b, 1.0)])?;
        m.update()?;
        assert_eq!(constrs.len() as i32, m.get_attr(attr::NumConstrs)? - 2);
        assert_eq!(qconstrs.len() as i32, m.get_attr(attr::NumQConstrs)?);
        assert_eq!(constrs.len() + qconstrs.len(), 1);
    }

    Ok(())
}

#[test]
fn proceed_ends_the_norel_heuristic() -> Result<()> {
    const NOREL_TIME: f64 = 10.0;
    let mut env = quiet_env()?;
    env.set(param::NoRelHeurTime, NOREL_TIME)?;
    env.set(param::TimeLimit, 2.0 * NOREL_TIME)?;
    env.set(param::Threads, 2)?;
    let mut m = Model::with_env("proceed", &env)?;

    let mut state = 12345u64;
    let mut random = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        5.0 + ((state >> 33) % 95) as f64
    };
    let x = (0..200)
        .map(|_| add_binvar!(m, obj: -random()))
        .collect::<Result<Vec<_>>>()?;
    for i in 0..40 {
        let weight = x.iter().map(|&v| random() * v).grb_sum();
        m.add_constr(&format!("c{i}"), c!(weight <= 2500))?;
    }

    let mut last_norel = None;
    m.optimize_with_callback(&mut |w: Where| -> CbResult {
        if let Where::MIP(mut ctx) = w {
            if ctx.phase()? == MipPhase::NoRel {
                last_norel = Some(ctx.runtime()?);
                ctx.proceed();
            } else if last_norel.is_some() {
                ctx.terminate();
            }
        }

        Ok(())
    })?;

    let last_norel = last_norel.expect("the NoRel heuristic should have run");
    assert!(last_norel < NOREL_TIME / 2.0, "stopped at {last_norel}s");

    Ok(())
}
