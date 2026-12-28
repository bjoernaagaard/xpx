use super::{following, import_member, member, same, single_arg, single_use};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::own_line_indentation;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, ExprCall, Stmt, StmtAssign,
    visitor::{self, Visitor},
};
use ruff_source_file::LineRanges;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/prefit-before-cross-validation",
    name: "prefit-before-cross-validation",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Fit preprocessing within each cross-validation fold.",
};

pub fn check<'a>(checker: &mut Checker<'a>, assignment: &'a StmtAssign) {
    let ([target], Expr::Call(fit)) = (assignment.targets.as_slice(), &*assignment.value) else {
        return;
    };
    let (Expr::Attribute(method), Some(input)) = (&*fit.func, single_arg(fit)) else {
        return;
    };
    if method.attr.as_str() != "fit_transform"
        || input.is_starred_expr()
        || matches!(target, Expr::Name(n) if matches!(n.id.split('_').next(), Some("y" | "target" | "label")))
    {
        return;
    }
    let step = checker.slice(&*method.value).to_ascii_lowercase();
    if step == "pipe" || step.contains("pipeline") {
        return;
    }
    let later = following(checker);
    let mut finder = LaterCvFinder {
        checker,
        target,
        found: false,
    };
    finder.visit_body(later);
    if !finder.found {
        return;
    }
    let fix = later.first().and_then(|next| {
        let cv = match next {
            Stmt::Assign(a) => a.value.as_call_expr()?,
            Stmt::Expr(e) => e.value.as_call_expr()?,
            _ => return None,
        };
        if !validation(checker, cv, target) || !single_use(checker, &target.as_name_expr()?.id) {
            return None;
        }
        pipeline(checker, cv, &method.value, input)
    });
    checker.report_full(
        &RULE,
        RULE.severity,
        assignment.range(),
        "Fit preprocessing within each fold by passing an unfitted Pipeline to cross-validation.",
        fix,
    );
}

struct LaterCvFinder<'c, 'a> {
    checker: &'c Checker<'a>,
    target: &'a Expr,
    found: bool,
}

impl<'a> Visitor<'a> for LaterCvFinder<'_, 'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.found || matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            return;
        }
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.found {
            return;
        }
        if let Expr::Call(c) = expr
            && (validation(self.checker, c, self.target) || grid_fit(self.checker, c, self.target))
        {
            self.found = true;
            return;
        }
        visitor::walk_expr(self, expr);
    }
}

fn validation(checker: &Checker<'_>, call: &ExprCall, target: &Expr) -> bool {
    call.arguments
        .find_argument_value("X", 1)
        .is_some_and(|x| same(target, x))
        && matches!(
            member(checker, &call.func, "model_selection"),
            Some("cross_val_score" | "cross_validate")
        )
}

fn grid_fit(checker: &Checker<'_>, call: &ExprCall, target: &Expr) -> bool {
    let Expr::Attribute(m) = &*call.func else {
        return false;
    };
    if m.attr.as_str() != "fit"
        || !call
            .arguments
            .find_positional(0)
            .is_some_and(|x| same(target, x))
    {
        return false;
    }
    let semantic = checker.semantic();
    let constructor = match &*m.value {
        Expr::Call(c) => c,
        Expr::Name(n) => {
            let Some(Stmt::Assign(a)) = semantic
                .only_binding(n)
                .and_then(|id| semantic.binding(id).statement(semantic))
            else {
                return false;
            };
            let Expr::Call(c) = &*a.value else {
                return false;
            };
            c
        }
        _ => return false,
    };
    member(checker, &constructor.func, "model_selection") == Some("GridSearchCV")
}

fn pipeline(checker: &Checker<'_>, cv: &ExprCall, step: &Expr, input: &Expr) -> Option<Fix> {
    let stmt = checker.semantic().current_statement();
    let source = checker.source();
    let model = cv.arguments.find_argument_value("estimator", 0)?;
    let features = cv.arguments.find_argument_value("X", 1)?;
    let comments = checker.indexer().comment_ranges();
    own_line_indentation(checker, stmt)?;
    if !input.is_name_expr()
        || !matches!(step, Expr::Call(_) | Expr::Name(_) | Expr::Attribute(_))
        || !matches!(model, Expr::Call(_) | Expr::Name(_) | Expr::Attribute(_))
        || comments.intersects(stmt.range())
        || ruff_python_trivia::has_trailing_content(stmt.end(), source)
    {
        return None;
    }
    let lines = source.full_lines_range(stmt.range());
    let remove = if comments.intersects(lines) {
        stmt.range()
    } else {
        lines
    };
    let import = import_member(checker, "sklearn.pipeline", "make_pipeline", stmt.start())?;
    let pipe = format!(
        "make_pipeline({}, {})",
        checker.slice(step),
        checker.slice(model)
    );
    let edits = [
        Edit::range_replacement(pipe, model.range()),
        Edit::range_replacement(checker.slice(input).into(), features.range()),
    ];
    Some(Fix::unsafe_edits(
        Edit::range_deletion(remove),
        edits.into_iter().chain(import),
    ))
}
