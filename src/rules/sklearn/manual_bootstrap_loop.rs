use super::{any_arg, called, indexed_by, method};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{
    Expr, Stmt, StmtAssign, StmtFor,
    helpers::any_over_body,
    visitor::{self, Visitor},
};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/manual-bootstrap-loop",
    name: "manual-bootstrap-loop",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use bagging for repeated fits on resampled rows.",
};

pub fn check(checker: &mut Checker<'_>, loop_: &StmtFor) {
    if !matches!(&*loop_.iter,Expr::Call(c) if checker.semantic().match_builtin_expr(&c.func,"range"))
    {
        return;
    }
    let mut samples = Samples::default();
    samples.visit_body(&loop_.body);
    if !samples.0.is_empty()
        && any_over_body(&loop_.body, |e| {
            let Expr::Call(c) = e else { return false };
            method(c) == Some("fit")
                && any_arg(c, |arg| {
                    samples.0.iter().any(|&(name, rows)| {
                        if rows {
                            matches!(arg,Expr::Name(n) if n.id==name)
                        } else {
                            indexed_by(arg, name)
                        }
                    })
                })
        })
    {
        checker.report(
            &RULE,
            loop_.range(),
            "This loop refits on bootstrap samples. BaggingRegressor or BaggingClassifier can fit the resampled estimators in parallel.",
        );
    }
}

#[derive(Default)]
struct Samples<'a>(Vec<(&'a str, bool)>);
impl<'a> Visitor<'a> for Samples<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Assign(a) => {
                if let Some(sample) = sample(a) {
                    self.0.push(sample);
                }
            }
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
            _ => visitor::walk_stmt(self, stmt),
        }
    }
    fn visit_expr(&mut self, _: &'a Expr) {}
}

fn sample(a: &StmtAssign) -> Option<(&str, bool)> {
    let [target] = a.targets.as_slice() else {
        return None;
    };
    let c = a.value.as_call_expr()?;
    let rows = match called(c)? {
        "choice" | "integers" | "randint" => false,
        "resample" => true,
        "sample"
            if method(c).is_some()
                && matches!(c.arguments.find_keyword("replace")?.value,Expr::BooleanLiteral(ref b) if b.value) =>
        {
            true
        }
        _ => return None,
    };
    let first = match target {
        Expr::Tuple(t) if rows => t.elts.first()?,
        Expr::List(l) if rows => l.elts.first()?,
        _ => target,
    };
    Some((first.as_name_expr()?.id.as_str(), rows))
}
