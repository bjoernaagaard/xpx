use ruff_python_ast::{CmpOp, Expr, Operator, Stmt, StmtFor, comparable::ComparableExpr};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/monotone-product-filter",
    name: "monotone-product-filter",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Generate ordered combinations directly instead of filtering Cartesian products.",
};

const MESSAGE: &str = "This loop compares neighboring values from a Cartesian product. If every adjacent pair is checked and all positions share one pool of distinct values ordered in the desired direction, consider itertools.combinations for strict order or itertools.combinations_with_replacement for non-strict order. Preserve position limits and output order.";

pub fn check(checker: &mut Checker<'_>, stmt: &StmtFor) {
    let Expr::Call(call) = stmt.iter.as_ref() else {
        return;
    };
    let sem = checker.semantic();
    let product = match call.func.as_ref() {
        Expr::Name(n) => {
            (n.id == "product" && sem.resolve_name(n).is_none())
                || (sem.matches_qualified_name(&call.func, &["itertools", "product"])
                    && checker.resolves_unambiguously_to_module(&call.func, "itertools"))
        }
        Expr::Attribute(a) if a.attr.as_str() == "product" => {
            super::module_member(checker, &call.func, "itertools", "product")
        }
        _ => false,
    };
    if product
        && stmt
            .body
            .iter()
            .any(|s| matches!(s,Stmt::If(i) if sorted(checker,&stmt.target,&i.test)))
    {
        checker.report(&RULE, stmt.range(), MESSAGE);
    }
}

fn sorted(checker: &Checker<'_>, target: &Expr, test: &Expr) -> bool {
    let Expr::Call(all) = test else { return false };
    let [Expr::Generator(g)] = all.arguments.args.as_ref() else {
        return false;
    };
    let [clause] = g.generators.as_slice() else {
        return false;
    };
    let Expr::Compare(cmp) = g.elt.as_ref() else {
        return false;
    };
    let [Expr::Subscript(left), Expr::Subscript(right)] = cmp.operands.as_ref() else {
        return false;
    };
    let Expr::BinOp(next) = right.slice.as_ref() else {
        return false;
    };
    let same = |a: &Expr, b: &Expr| ComparableExpr::from(a) == ComparableExpr::from(b);
    matches!(
        cmp.ops.as_ref(),
        [CmpOp::Lt | CmpOp::LtE | CmpOp::Gt | CmpOp::GtE]
    ) && all.arguments.keywords.is_empty()
        && checker.semantic().match_builtin_expr(&all.func, "all")
        && clause.ifs.is_empty()
        && !clause.is_async
        && same(target, &left.value)
        && same(target, &right.value)
        && same(&clause.target, &left.slice)
        && same(&clause.target, &next.left)
        && next.op == Operator::Add
        && super::integer(&next.right, 1)
}
