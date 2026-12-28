use ruff_python_ast::{BoolOp, CmpOp, Expr, ExprIf, Stmt, comparable::ComparableExpr};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/dual-key-fallback",
    name: "dual-key-fallback",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Normalize legacy key and attribute aliases at the boundary.",
};

#[derive(PartialEq, Eq, Clone, Copy)]
enum Access {
    Get,
    Attribute,
    Index,
}

struct Lookup<'a> {
    kind: Access,
    obj: &'a Expr,
    key: &'a Expr,
    default: Option<&'a Expr>,
}

fn lookup<'a>(checker: &Checker<'_>, expr: &'a Expr) -> Option<Lookup<'a>> {
    let (kind, obj, key, rest) = match expr {
        Expr::Subscript(sub) => (
            Access::Index,
            sub.value.as_ref(),
            sub.slice.as_ref(),
            &[][..],
        ),
        Expr::Call(call) if call.arguments.keywords.is_empty() => match call.func.as_ref() {
            Expr::Attribute(a) if a.attr.as_str() == "get" => {
                let (key, rest) = call.arguments.args.split_first()?;
                (Access::Get, a.value.as_ref(), key, rest)
            }
            Expr::Name(n)
                if n.id == "getattr"
                    && checker.semantic().match_builtin_expr(&call.func, "getattr") =>
            {
                let [obj, key, rest @ ..] = call.arguments.args.as_ref() else {
                    return None;
                };
                (Access::Attribute, obj, key, rest)
            }
            _ => return None,
        },
        _ => return None,
    };
    if rest.len() > 1
        || key
            .as_string_literal_expr()?
            .value
            .is_implicit_concatenated()
    {
        return None;
    }
    Some(Lookup {
        kind,
        obj,
        key,
        default: rest.first(),
    })
}

fn conditional<'a>(checker: &Checker<'_>, branch: &'a ExprIf) -> Option<(Lookup<'a>, Lookup<'a>)> {
    let test = branch.test.as_compare_expr()?;
    let [key, obj] = test.operands.as_ref() else {
        return None;
    };
    let left = lookup(checker, &branch.body)?;
    if test.ops.as_ref() != [CmpOp::In]
        || left.kind != Access::Index
        || ComparableExpr::from(key) != ComparableExpr::from(left.key)
        || ComparableExpr::from(obj) != ComparableExpr::from(left.obj)
    {
        return None;
    }
    let right = lookup(checker, &branch.orelse)?;
    (right.kind != Access::Attribute).then_some((left, right))
}

fn pair<'a>(checker: &Checker<'_>, expr: &'a Expr) -> Option<(Lookup<'a>, Lookup<'a>)> {
    match expr {
        Expr::If(branch) => conditional(checker, branch),
        Expr::Call(_) => {
            let left = lookup(checker, expr)?;
            let right = lookup(checker, left.default?)?;
            (left.kind == right.kind).then_some((left, right))
        }
        Expr::BoolOp(op) if op.op == BoolOp::Or => {
            let [first, second, rest @ ..] = op.values.as_slice() else {
                return None;
            };
            let left = lookup(checker, first)?;
            if left.kind == Access::Index
                || left.default.is_some_and(|d| !d.is_none_literal_expr())
                || left.kind == Access::Attribute && left.default.is_none()
            {
                return None;
            }
            let second = match second {
                Expr::BoolOp(inner) if inner.op == BoolOp::Or => inner.values.first()?,
                other => other,
            };
            let right = lookup(checker, second)?;
            if left.kind != right.kind
                || (!rest.is_empty() && right.default.is_some_and(|v| !v.is_none_literal_expr()))
            {
                return None;
            }
            if let Stmt::If(stmt) = checker.semantic().current_statement()
                && (stmt.test.range().contains_range(expr.range())
                    || stmt.elif_else_clauses.iter().any(|c| {
                        c.test
                            .as_ref()
                            .is_some_and(|test| test.range().contains_range(expr.range()))
                    }))
            {
                return None;
            }
            Some((left, right))
        }
        _ => None,
    }
}

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    let Some((left, right)) = pair(checker, expr) else {
        return;
    };
    if ComparableExpr::from(left.obj) != ComparableExpr::from(right.obj)
        || ComparableExpr::from(left.key) == ComparableExpr::from(right.key)
    {
        return;
    }
    let obj = checker.slice(left.obj);
    let first = checker.slice(left.key);
    let second = checker.slice(right.key);
    let message = match (expr, right.kind) {
        (Expr::If(_), Access::Index) => format!(
            "Branching on {first} in {obj} to fall back to {obj}[{second}] keeps a legacy key alias alive. Normalize keys once at the boundary and read one canonical key."
        ),
        (Expr::If(_), _) => format!(
            "Branching on {first} in {obj} to fall back to {obj}.get({second}, ...) keeps a legacy key alias alive. Normalize keys once at the boundary and read one canonical key."
        ),
        (Expr::Call(_), Access::Attribute) => format!(
            "Nesting getattr({obj}, {first}, getattr({obj}, {second}, ...)) keeps a legacy attribute alias alive. Read one canonical attribute name."
        ),
        (Expr::Call(_), _) => format!(
            "Nesting {obj}.get({first}, {obj}.get({second})) keeps a legacy key alias alive. Normalize keys once at the boundary and read one canonical key."
        ),
        (_, Access::Attribute) => format!(
            "Chaining getattr({obj}, {first}, None) or getattr({obj}, {second}, ...) keeps a legacy attribute alias alive and silently skips falsy values. Read one canonical attribute name."
        ),
        _ => format!(
            "Chaining {obj}.get({first}) or {obj}.get({second}) keeps a legacy key alias alive and silently skips falsy values such as 0 or \"\". Normalize keys once at the boundary and read one canonical key."
        ),
    };
    checker.report(&RULE, expr.range(), message);
}
