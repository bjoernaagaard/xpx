use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{CmpOp, Expr, ExprCall, Number, Operator, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::cvxpy::{is_cvxpy_symbol, unique_local_rhs};

pub static RULE: RuleMeta = RuleMeta {
    id: "cvxpy/non-dcp-problem",
    name: "non-dcp-problem",
    pack: Pack::Cvxpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Detect CVXPY expressions that violate disciplined convex programming (DCP) rules.",
};

const MESSAGE: &str = "This expression violates CVXPY disciplined convex programming rules for the default solve. Reformulate it or select the appropriate supported solve mode.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Curvature {
    Constant,
    Affine,
    Convex,
    Concave,
    NonDcp,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sign {
    Zero,
    Nonneg,
    Nonpos,
    Unknown,
}

#[derive(Debug, Clone, Copy)]
struct DcpInfo {
    curvature: Curvature,
    sign: Sign,
}

impl DcpInfo {
    const UNKNOWN: Self = Self {
        curvature: Curvature::Unknown,
        sign: Sign::Unknown,
    };

    const fn is_convex(self) -> bool {
        matches!(
            self.curvature,
            Curvature::Constant | Curvature::Affine | Curvature::Convex
        )
    }

    const fn is_concave(self) -> bool {
        matches!(
            self.curvature,
            Curvature::Constant | Curvature::Affine | Curvature::Concave
        )
    }

    const fn is_affine(self) -> bool {
        matches!(self.curvature, Curvature::Constant | Curvature::Affine)
    }

    const fn is_known(self) -> bool {
        !matches!(self.curvature, Curvature::Unknown)
    }

    const fn negate(self) -> Self {
        let curvature = match self.curvature {
            Curvature::Convex => Curvature::Concave,
            Curvature::Concave => Curvature::Convex,
            other => other,
        };
        let sign = match self.sign {
            Sign::Nonneg => Sign::Nonpos,
            Sign::Nonpos => Sign::Nonneg,
            other => other,
        };
        Self { curvature, sign }
    }
}

pub fn check_solve_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    if attr.attr.as_str() != "solve" || !is_default_dcp_solve(call) {
        return;
    }

    let problem_expr = match attr.value.as_ref() {
        Expr::Call(_) => attr.value.as_ref(),
        Expr::Name(_) => {
            let Some(rhs) = unique_local_rhs(checker, &attr.value) else {
                return;
            };
            rhs
        }
        _ => return,
    };
    let Expr::Call(problem_call) = problem_expr else {
        return;
    };
    if !is_cvxpy_symbol(checker, &problem_call.func, "Problem") {
        return;
    }

    check_objective(checker, problem_call);
    check_constraints(checker, problem_call);
}

fn is_default_dcp_solve(call: &ExprCall) -> bool {
    for kw in &call.arguments.keywords {
        let Some(arg) = &kw.arg else {
            // `**kwargs` may specify `qcp=True`, `gp=True`, or `method=...`.
            return false;
        };
        if matches!(arg.as_str(), "qcp" | "gp" | "dqcp" | "dgp") {
            let is_false = matches!(kw.value, Expr::BooleanLiteral(ref lit) if !lit.value);
            if !is_false {
                return false;
            }
        } else if arg.as_str() == "method" && !kw.value.is_none_literal_expr() {
            return false;
        }
    }
    true
}

fn check_objective<'a>(checker: &mut Checker<'a>, problem_call: &'a ExprCall) {
    let Some(obj_arg) = problem_call.arguments.find_argument_value("objective", 0) else {
        return;
    };
    let obj_resolved = match obj_arg {
        Expr::Name(_) => unique_local_rhs(checker, obj_arg).unwrap_or(obj_arg),
        other => other,
    };
    let Expr::Call(obj_call) = obj_resolved else {
        return;
    };
    let is_min = is_cvxpy_symbol(checker, &obj_call.func, "Minimize");
    let is_max = !is_min && is_cvxpy_symbol(checker, &obj_call.func, "Maximize");
    if !is_min && !is_max {
        return;
    }
    let Some(expr) = obj_call.arguments.find_argument_value("expr", 0) else {
        return;
    };
    let info = analyze_expr(checker, expr, 0);
    if !info.is_known() {
        return;
    }
    let valid = if is_min {
        info.is_convex()
    } else {
        info.is_concave()
    };
    if !valid {
        report_violation(checker, expr, is_min);
    }
}

fn check_constraints<'a>(checker: &mut Checker<'a>, problem_call: &'a ExprCall) {
    let Some(constraints_arg) = problem_call.arguments.find_argument_value("constraints", 1) else {
        return;
    };
    let resolved = match constraints_arg {
        Expr::Name(_) => unique_local_rhs(checker, constraints_arg).unwrap_or(constraints_arg),
        other => other,
    };
    let elts: &[Expr] = match resolved {
        Expr::List(list) => &list.elts,
        Expr::Tuple(tuple) => &tuple.elts,
        _ => return,
    };

    for constraint in elts {
        let Expr::Compare(cmp) = constraint else {
            continue;
        };
        let [op] = cmp.ops.as_ref() else {
            continue;
        };
        let [left, right] = cmp.operands.as_ref() else {
            continue;
        };
        let left_info = analyze_expr(checker, left, 0);
        let right_info = analyze_expr(checker, right, 0);
        if !left_info.is_known() || !right_info.is_known() {
            continue;
        }
        let valid = match op {
            CmpOp::LtE | CmpOp::Lt => left_info.is_convex() && right_info.is_concave(),
            CmpOp::GtE | CmpOp::Gt => left_info.is_concave() && right_info.is_convex(),
            CmpOp::Eq => left_info.is_affine() && right_info.is_affine(),
            _ => true,
        };
        if !valid {
            let fix = match op {
                CmpOp::LtE | CmpOp::Lt if !left_info.is_convex() && right_info.is_concave() => {
                    sqrt_square_to_abs_fix(checker, left)
                }
                CmpOp::GtE | CmpOp::Gt if left_info.is_concave() && !right_info.is_convex() => {
                    sqrt_square_to_abs_fix(checker, right)
                }
                _ => None,
            };
            if let Some(fix) = fix {
                checker.report_with_fix(&RULE, cmp.range(), MESSAGE, fix);
            } else {
                checker.report(&RULE, cmp.range(), MESSAGE);
            }
        }
    }
}

fn report_violation<'a>(checker: &mut Checker<'a>, expr: &'a Expr, want_convex: bool) {
    if want_convex && let Some(fix) = sqrt_square_to_abs_fix(checker, expr) {
        checker.report_with_fix(&RULE, expr.range(), MESSAGE, fix);
    } else {
        checker.report(&RULE, expr.range(), MESSAGE);
    }
}

fn sqrt_square_to_abs_fix(checker: &Checker<'_>, expr: &Expr) -> Option<Fix> {
    let Expr::Call(sqrt_call) = expr else {
        return None;
    };
    if !is_cvxpy_symbol(checker, &sqrt_call.func, "sqrt") {
        return None;
    }
    let inner = sqrt_call.arguments.find_argument_value("x", 0)?;
    let Expr::Call(square_call) = inner else {
        return None;
    };
    if !is_cvxpy_symbol(checker, &square_call.func, "square") {
        return None;
    }
    let arg = square_call.arguments.find_argument_value("x", 0)?;
    let Expr::Attribute(sqrt_attr) = sqrt_call.func.as_ref() else {
        return None;
    };
    let prefix = checker.slice(sqrt_attr.value.as_ref());
    let arg_src = checker.slice(arg);
    let replacement = format!("{prefix}.abs({arg_src})");
    Some(Fix::unsafe_edit(Edit::range_replacement(
        replacement,
        sqrt_call.range(),
    )))
}

fn analyze_expr<'a>(checker: &Checker<'a>, expr: &'a Expr, depth: u8) -> DcpInfo {
    if depth >= 12 {
        return DcpInfo::UNKNOWN;
    }
    match expr {
        Expr::NumberLiteral(num) => number_info(&num.value),
        Expr::UnaryOp(unary) => {
            let inner = analyze_expr(checker, &unary.operand, depth + 1);
            match unary.op {
                UnaryOp::UAdd => inner,
                UnaryOp::USub => inner.negate(),
                _ => DcpInfo::UNKNOWN,
            }
        }
        Expr::BinOp(bin) => analyze_binop(checker, bin, depth + 1),
        Expr::Name(_) => {
            let Some(rhs) = unique_local_rhs(checker, expr) else {
                return DcpInfo::UNKNOWN;
            };
            analyze_expr(checker, rhs, depth + 1)
        }
        Expr::Call(call) => analyze_call(checker, call, depth + 1),
        _ => DcpInfo::UNKNOWN,
    }
}

fn number_info(value: &Number) -> DcpInfo {
    let sign = match value {
        Number::Int(i) => match i.as_i64() {
            Some(0) => Sign::Zero,
            Some(n) if n > 0 => Sign::Nonneg,
            Some(_) => Sign::Nonpos,
            None => Sign::Nonneg,
        },
        Number::Float(f) => {
            if *f == 0.0 {
                Sign::Zero
            } else if *f > 0.0 {
                Sign::Nonneg
            } else if *f < 0.0 {
                Sign::Nonpos
            } else {
                Sign::Unknown
            }
        }
        Number::Complex { .. } => Sign::Unknown,
    };
    DcpInfo {
        curvature: Curvature::Constant,
        sign,
    }
}

fn analyze_binop<'a>(
    checker: &Checker<'a>,
    bin: &'a ruff_python_ast::ExprBinOp,
    depth: u8,
) -> DcpInfo {
    let left = analyze_expr(checker, &bin.left, depth);
    let right = analyze_expr(checker, &bin.right, depth);
    match bin.op {
        Operator::Add => combine_add(left, right),
        Operator::Sub => combine_add(left, right.negate()),
        Operator::Mult => combine_mul(left, right),
        _ => DcpInfo::UNKNOWN,
    }
}

fn combine_add(a: DcpInfo, b: DcpInfo) -> DcpInfo {
    let curvature = match (a.curvature, b.curvature) {
        (Curvature::Unknown, _) | (_, Curvature::Unknown) => Curvature::Unknown,
        (Curvature::NonDcp, _) | (_, Curvature::NonDcp) => Curvature::NonDcp,
        (Curvature::Constant, other) | (other, Curvature::Constant) => other,
        (Curvature::Affine, other) | (other, Curvature::Affine) => other,
        (Curvature::Convex, Curvature::Convex) => Curvature::Convex,
        (Curvature::Concave, Curvature::Concave) => Curvature::Concave,
        (Curvature::Convex, Curvature::Concave) | (Curvature::Concave, Curvature::Convex) => {
            Curvature::NonDcp
        }
    };
    let sign = match (a.sign, b.sign) {
        (Sign::Zero, s) | (s, Sign::Zero) => s,
        (Sign::Nonneg, Sign::Nonneg) => Sign::Nonneg,
        (Sign::Nonpos, Sign::Nonpos) => Sign::Nonpos,
        _ => Sign::Unknown,
    };
    DcpInfo { curvature, sign }
}

fn combine_mul(a: DcpInfo, b: DcpInfo) -> DcpInfo {
    let (constant, other) = if a.curvature == Curvature::Constant {
        (a, b)
    } else if b.curvature == Curvature::Constant {
        (b, a)
    } else {
        return DcpInfo::UNKNOWN;
    };
    match constant.sign {
        Sign::Zero => DcpInfo {
            curvature: Curvature::Constant,
            sign: Sign::Zero,
        },
        Sign::Nonneg => other,
        Sign::Nonpos => other.negate(),
        Sign::Unknown => {
            if other.is_affine() {
                DcpInfo {
                    curvature: other.curvature,
                    sign: Sign::Unknown,
                }
            } else {
                DcpInfo::UNKNOWN
            }
        }
    }
}

fn analyze_call<'a>(checker: &Checker<'a>, call: &'a ExprCall, depth: u8) -> DcpInfo {
    if is_cvxpy_symbol(checker, &call.func, "Variable") {
        return leaf_info(call, Curvature::Affine);
    }
    if is_cvxpy_symbol(checker, &call.func, "Parameter") {
        return leaf_info(call, Curvature::Constant);
    }
    if is_cvxpy_symbol(checker, &call.func, "Constant") {
        return call.arguments.args.first().map_or(
            DcpInfo {
                curvature: Curvature::Constant,
                sign: Sign::Unknown,
            },
            |arg| {
                let inner = analyze_expr(checker, arg, depth);
                DcpInfo {
                    curvature: Curvature::Constant,
                    sign: inner.sign,
                }
            },
        );
    }
    if is_cvxpy_symbol(checker, &call.func, "square") {
        let Some(arg) = call.arguments.find_argument_value("x", 0) else {
            return DcpInfo::UNKNOWN;
        };
        return curvature_square(analyze_expr(checker, arg, depth));
    }
    if is_cvxpy_symbol(checker, &call.func, "sqrt") {
        let Some(arg) = call.arguments.find_argument_value("x", 0) else {
            return DcpInfo::UNKNOWN;
        };
        return curvature_sqrt(analyze_expr(checker, arg, depth));
    }
    if is_cvxpy_symbol(checker, &call.func, "abs") {
        let Some(arg) = call.arguments.find_argument_value("x", 0) else {
            return DcpInfo::UNKNOWN;
        };
        return curvature_square(analyze_expr(checker, arg, depth));
    }
    if is_cvxpy_symbol(checker, &call.func, "sum_squares")
        || is_cvxpy_symbol(checker, &call.func, "norm")
        || is_cvxpy_symbol(checker, &call.func, "norm1")
        || is_cvxpy_symbol(checker, &call.func, "norm2")
    {
        let Some(arg) = call.arguments.args.first() else {
            return DcpInfo::UNKNOWN;
        };
        let inner = analyze_expr(checker, arg, depth);
        let curvature = match (inner.curvature, inner.sign) {
            (Curvature::Constant, _) => Curvature::Constant,
            (Curvature::Affine, _)
            | (Curvature::Convex, Sign::Nonneg)
            | (Curvature::Concave, Sign::Nonpos) => Curvature::Convex,
            (Curvature::Unknown, _) => Curvature::Unknown,
            (Curvature::Convex | Curvature::Concave, Sign::Unknown) => Curvature::Unknown,
            _ => Curvature::NonDcp,
        };
        return DcpInfo {
            curvature,
            sign: Sign::Nonneg,
        };
    }
    DcpInfo::UNKNOWN
}

fn leaf_info(call: &ExprCall, curvature: Curvature) -> DcpInfo {
    if !is_scalar_shape(call) {
        return DcpInfo::UNKNOWN;
    }
    let sign = if kw_is_true(call, "nonneg") || kw_is_true(call, "pos") {
        Sign::Nonneg
    } else if kw_is_true(call, "nonpos") || kw_is_true(call, "neg") {
        Sign::Nonpos
    } else {
        Sign::Unknown
    };
    DcpInfo { curvature, sign }
}

fn is_scalar_shape(call: &ExprCall) -> bool {
    let Some(shape) = call.arguments.find_argument_value("shape", 0) else {
        return true;
    };
    match shape {
        Expr::Tuple(t) => t.elts.is_empty(),
        Expr::NumberLiteral(num) => matches!(&num.value, Number::Int(i) if i.as_i64() == Some(1)),
        _ => false,
    }
}

fn kw_is_true(call: &ExprCall, name: &str) -> bool {
    call.arguments
        .find_keyword(name)
        .is_some_and(|kw| matches!(kw.value, Expr::BooleanLiteral(ref lit) if lit.value))
}

fn curvature_square(arg: DcpInfo) -> DcpInfo {
    let curvature = match arg.curvature {
        Curvature::Constant => Curvature::Constant,
        Curvature::Affine => Curvature::Convex,
        Curvature::Convex if matches!(arg.sign, Sign::Nonneg | Sign::Zero) => Curvature::Convex,
        Curvature::Concave if matches!(arg.sign, Sign::Nonpos | Sign::Zero) => Curvature::Convex,
        Curvature::Unknown => Curvature::Unknown,
        _ => Curvature::NonDcp,
    };
    DcpInfo {
        curvature,
        sign: Sign::Nonneg,
    }
}

fn curvature_sqrt(arg: DcpInfo) -> DcpInfo {
    let curvature = match arg.curvature {
        Curvature::Constant => Curvature::Constant,
        Curvature::Affine | Curvature::Concave => Curvature::Concave,
        Curvature::Convex | Curvature::NonDcp => Curvature::NonDcp,
        Curvature::Unknown => Curvature::Unknown,
    };
    DcpInfo {
        curvature,
        sign: Sign::Nonneg,
    }
}
