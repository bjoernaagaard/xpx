use ruff_python_ast::{Expr, Operator, Stmt, StmtFor};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/counting-loop-without-counter",
    name: "counting-loop-without-counter",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use collections.Counter for loops that count items.",
};

pub fn check<'a>(checker: &mut Checker<'a>, stmt: &'a StmtFor) {
    if stmt.is_async {
        return;
    }
    let Some(dict) = counted_dict(stmt) else {
        return;
    };
    let Some(name) = dict.as_name_expr() else {
        return;
    };
    let name = name.id.as_str();
    // Require immediate preceding empty-dict initialization so pre-seeded dicts are not flagged.
    let adjacent = super::current_suite(checker)
        .and_then(|suite| suite.previous_sibling())
        .and_then(super::assignment)
        .is_some_and(|(target, value)| target == name && empty_dict(checker, value));
    if !adjacent {
        return;
    }
    let items = checker.slice(stmt.iter.as_ref());
    let msg = format!(
        "This loop only counts the items of {items}. Consider {name} = collections.Counter({items}) if missing-key 0 defaults and skipping the loop variable are acceptable."
    );
    checker.report(&RULE, stmt.range(), msg);
}

fn counted_dict(stmt: &StmtFor) -> Option<&Expr> {
    let [Stmt::Assign(assign)] = stmt.body.as_slice() else {
        return None;
    };
    let [Expr::Subscript(target)] = assign.targets.as_slice() else {
        return None;
    };
    let key = &stmt.target.as_name_expr()?.id;
    let add = assign.value.as_bin_op_expr()?;
    let get = add.left.as_call_expr()?;
    let attr = get.func.as_attribute_expr()?;
    let [Expr::Name(arg), default] = get.arguments.args.as_ref() else {
        return None;
    };
    (stmt.orelse.is_empty()
        && target.slice.as_name_expr()?.id == *key
        && arg.id == *key
        && attr.attr.as_str() == "get"
        && attr.value.as_name_expr()?.id == target.value.as_name_expr()?.id
        && get.arguments.keywords.is_empty()
        && add.op == Operator::Add
        && super::integer(&add.right, 1)
        && super::integer(default, 0))
    .then_some(target.value.as_ref())
}

fn empty_dict(checker: &Checker<'_>, value: &Expr) -> bool {
    matches!(value, Expr::Dict(d) if d.items.is_empty())
        || matches!(
            value,
            Expr::Call(c)
                if c.arguments.is_empty()
                    && checker.semantic().match_builtin_expr(&c.func, "dict")
        )
}
