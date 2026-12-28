use super::{called, evaluates, has_call, method, same};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{
    CmpOp, Expr, ExprCall, Number, Stmt, StmtFor,
    helpers::{any_over_body, any_over_expr},
    visitor::{self, Visitor},
};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/manual-importance-loop",
    name: "manual-importance-loop",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use dedicated tools for permutation importance and partial dependence.",
};

pub fn check<'a>(checker: &mut Checker<'a>, loop_: &'a StmtFor) {
    if loop_.target.is_name_expr() && ablation(loop_) {
        checker.report(
            &RULE,
            loop_.range(),
            "This loop drops features and refits the estimator. Consider backward SequentialFeatureSelector or RFECV for cross-validated feature selection.",
        );
    }
    if has_call(&loop_.body, evaluates) {
        Importance { checker, loop_ }.visit_body(&loop_.body);
    }
}

struct Importance<'c, 'a> {
    checker: &'c mut Checker<'a>,
    loop_: &'a StmtFor,
}

impl Importance<'_, '_> {
    fn scored(&self, data: &Expr, grid: bool) -> bool {
        data.is_name_expr()
            && has_call(&self.loop_.body, |c| {
                evaluates(c)
                    && (!grid || method(c) != Some("score"))
                    && c.arguments
                        .find_positional(0)
                        .is_some_and(|x| same(data, x))
            })
    }
}

const PERMUTE: &str = "This loop shuffles a feature and evaluates the model. Use sklearn.inspection.permutation_importance for repeated parallel scoring.";

impl<'a> Visitor<'a> for Importance<'_, 'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) | Stmt::For(_) => return,
            Stmt::Assign(a) if let [Expr::Subscript(sub)] = a.targets.as_slice() => {
                match &*a.value {
                    Expr::Call(c)
                        if matches!(called(c), Some("permutation" | "shuffle" | "sample"))
                            && self.scored(&sub.value, false) =>
                    {
                        self.checker.report(&RULE, a.range(), PERMUTE);
                        return;
                    }
                    Expr::Name(_)
                        if same(&a.value, &self.loop_.target) && self.scored(&sub.value, true) =>
                    {
                        self.checker.report(
                            &RULE,
                            a.range(),
                            "This loop predicts at each grid value of a feature. Use sklearn.inspection.partial_dependence.",
                        );
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        visitor::walk_stmt(self, stmt);
    }
    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Call(c) = expr
            && method(c) == Some("shuffle")
            && let Some(Expr::Subscript(sub)) = c.arguments.find_positional(0)
            && self.scored(&sub.value, false)
        {
            self.checker.report(&RULE, c.range(), PERMUTE);
        }
        visitor::walk_expr(self, expr);
    }
}

fn ablation(f: &StmtFor) -> bool {
    let group = &*f.target;
    has_call(&f.body, |c| method(c) == Some("fit"))
        && any_over_body(&f.body, |expr| match expr {
            Expr::ListComp(comp) => comp.generators.iter().flat_map(|g| &g.ifs).any(|cond| {
                any_over_expr(cond, |e| {
                    let Expr::Compare(c) = e else { return false };
                    matches!(&*c.ops, [CmpOp::NotIn | CmpOp::NotEq])
                        && matches!(&*c.operands, [_, v] if same(v, group))
                })
            }),
            Expr::Call(c) if method(c) == Some("drop") => drops(c, group),
            _ => false,
        })
        && !any_over_body(&f.body, |e| {
            let Expr::Subscript(s) = e else { return false };
            match &*s.slice {
                Expr::Tuple(t) => matches!(t.elts.as_slice(), [_, v] if same(v, group)),
                index => same(index, group),
            }
        })
}

fn drops(c: &ExprCall, group: &Expr) -> bool {
    let [kw] = &*c.arguments.keywords else {
        return false;
    };
    let value = match (&*c.arguments.args, kw.arg.as_deref()) {
        ([], Some("columns")) => &kw.value,
        ([v], Some("axis")) if matches!(&kw.value,Expr::NumberLiteral(n) if matches!(&n.value,Number::Int(i) if i.as_i64()==Some(1))) => {
            v
        }
        _ => return false,
    };
    same(value, group)
        || matches!(value,Expr::List(l) if matches!(l.elts.as_slice(),[v] if same(v,group)))
}
