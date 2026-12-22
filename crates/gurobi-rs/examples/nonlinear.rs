//! Gurobi 14 nonlinear constraint and objective example.
//!
//! Solves two models over -1 <= x <= 2, 0 <= y <= 2:
//!
//!   minimize   x - y                        minimize   sin(x) * x + x^2 * y
//!   subject to sin(x) * x + x^2 * y <= 1    subject to x + y >= 1
//!              cos(x) - y = 0
//!
//! Expressions are trees of operators, variables and constants, see [`NLExprTree`].

use gurobi_rs::prelude::*;

fn print_solution(model: &Model, x: &Var, y: &Var) -> gurobi_rs::Result<()> {
    println!("status = {:?}", model.status()?);
    println!("obj    = {:.6}", model.get_attr(attr::ObjVal)?);
    println!("x      = {:.6}", model.get_obj_attr(attr::X, x)?);
    println!("y      = {:.6}", model.get_obj_attr(attr::X, y)?);
    Ok(())
}

fn main() -> gurobi_rs::Result<()> {
    let mut model = Model::new("nonlinear")?;
    let x = add_ctsvar!(model, name: "x", bounds: -1..2)?;
    let y = add_ctsvar!(model, name: "y", bounds: 0..2)?;

    // sin(x) * x + x^2 * y
    let sin = NLExprTree::op(Opcode::Sin, [x.into()]);
    let square = NLExprTree::op(Opcode::Pow, [x.into(), 2.0.into()]);
    let expr = NLExprTree::op(
        Opcode::Plus,
        [
            NLExprTree::op(Opcode::Multiply, [sin, x.into()]),
            NLExprTree::op(Opcode::Multiply, [square, y.into()]),
        ],
    );

    // cos(x) - y
    let cos = NLExprTree::op(Opcode::Cos, [x.into()]);
    let cos_minus_y = NLExprTree::op(Opcode::Minus, [cos, y.into()]);

    println!("--- nonlinear constraints ---");
    model.set_objective(x - y, Minimize)?;
    let c1 = model.add_nlconstr("c1", &expr, ConstrSense::Less, 1.0)?;
    let c2 = model.add_nlconstr("c2", &cos_minus_y, ConstrSense::Equal, 0.0)?;
    model.optimize()?;
    print_solution(&model, &x, &y)?;
    println!("slack  = {:.6}", model.get_obj_attr(attr::NLCSlack, &c1)?);

    println!("--- nonlinear objective ---");
    model.remove(c1)?;
    model.remove(c2)?;
    model.add_constr("c0", c!(x + y >= 1))?;
    // The nonlinear part is added to the linear objective, so clear that first.
    model.set_objective(0, Minimize)?;
    model.set_nl_objective(&expr, Minimize)?;
    model.optimize()?;
    print_solution(&model, &x, &y)?;

    Ok(())
}
