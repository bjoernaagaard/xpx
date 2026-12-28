use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "dspy/direct-forward-call",
    name: "direct-forward-call",
    pack: Pack::Dspy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Invoke DSPy modules directly instead of calling `.forward(...)`.",
};

const MESSAGE: &str = "Calling .forward(...) directly bypasses dspy.Module.__call__ hooks, MLflow tracing, usage tracking, and optimizer trace capture. Call the module directly instead.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if is_super_call(&attr.value) {
        return;
    }
    if is_self_name(&attr.value) && is_inside_dunder_call(checker) {
        return;
    }

    let (assigned_from_dspy, assigned_from_non_dspy) =
        inspect_enclosing_class_assignments(checker, &attr.value);
    if assigned_from_non_dspy {
        return;
    }

    let has_keyword_arg = call.arguments.keywords.iter().any(|kw| kw.arg.is_some());
    if !has_keyword_arg && !assigned_from_dspy {
        return;
    }

    if let Some(edit) = drop_method_edit(checker, attr) {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn is_super_call(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Call(inner)
            if matches!(inner.func.as_ref(), Expr::Name(name) if name.id.as_str() == "super")
    )
}

fn is_self_name(expr: &Expr) -> bool {
    matches!(expr, Expr::Name(name) if name.id.as_str() == "self")
}

fn is_inside_dunder_call(checker: &Checker<'_>) -> bool {
    checker
        .semantic()
        .current_statements()
        .any(|stmt| matches!(stmt, Stmt::FunctionDef(func) if func.name.as_str() == "__call__"))
}

fn inspect_enclosing_class_assignments(checker: &Checker<'_>, receiver: &Expr) -> (bool, bool) {
    let mut finder = ClassAssignmentFinder {
        checker,
        receiver,
        assigned_from_dspy: false,
        assigned_from_non_dspy: false,
    };
    for stmt in checker.semantic().current_statements() {
        if let Stmt::ClassDef(cls) = stmt {
            finder.visit_body(&cls.body);
        }
    }
    (finder.assigned_from_dspy, finder.assigned_from_non_dspy)
}

struct ClassAssignmentFinder<'a, 'b> {
    checker: &'b Checker<'a>,
    receiver: &'b Expr,
    assigned_from_dspy: bool,
    assigned_from_non_dspy: bool,
}

impl<'a> StatementVisitor<'a> for ClassAssignmentFinder<'_, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Assign(assign) => {
                if assign
                    .targets
                    .iter()
                    .any(|target| targets_equal(target, self.receiver))
                {
                    self.record_rhs(&assign.value);
                }
            }
            Stmt::AnnAssign(ann) => {
                if let Some(value) = ann.value.as_deref()
                    && targets_equal(&ann.target, self.receiver)
                {
                    self.record_rhs(value);
                }
            }
            _ => {}
        }
        walk_stmt(self, stmt);
    }
}

impl ClassAssignmentFinder<'_, '_> {
    fn record_rhs(&mut self, rhs: &Expr) {
        let Expr::Call(rhs_call) = rhs else {
            return;
        };
        if self
            .checker
            .resolves_unambiguously_to_module(&rhs_call.func, "dspy")
        {
            self.assigned_from_dspy = true;
        } else {
            self.assigned_from_non_dspy = true;
        }
    }
}

fn targets_equal(a: &Expr, b: &Expr) -> bool {
    match (a, b) {
        (Expr::Name(lhs), Expr::Name(rhs)) => lhs.id.as_str() == rhs.id.as_str(),
        (Expr::Attribute(lhs), Expr::Attribute(rhs)) => {
            lhs.attr.as_str() == rhs.attr.as_str() && targets_equal(&lhs.value, &rhs.value)
        }
        _ => false,
    }
}

fn drop_method_edit(checker: &Checker<'_>, attr: &ExprAttribute) -> Option<Edit> {
    let between = checker
        .tokens()
        .in_range(TextRange::new(attr.value.end(), attr.attr.start()));
    let dot = between
        .iter()
        .rev()
        .find(|token| token.kind() == TokenKind::Dot)?;
    let delete_range = TextRange::new(dot.start(), attr.end());
    if checker
        .tokens()
        .in_range(delete_range)
        .iter()
        .any(|token| token.kind() == TokenKind::Comment)
    {
        return None;
    }
    Some(Edit::range_deletion(delete_range))
}
