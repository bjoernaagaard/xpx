use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, Stmt, StmtFunctionDef, helpers::body_without_leading_docstring};
use ruff_python_semantic::Scope;
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::Ranged;

use super::numpy_attr;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/array-default-argument",
    name: "array-default-argument",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Create mutable array defaults inside the function.",
};

pub fn check(checker: &mut Checker<'_>, func: &StmtFunctionDef) {
    for param in &func.parameters {
        let Some(Expr::Call(default)) = param.default() else {
            continue;
        };
        let Some(attr) = numpy_attr(checker, &default.func) else {
            continue;
        };
        let name = param.name().as_str();
        if !matches!(
            attr.attr.as_str(),
            "zeros"
                | "ones"
                | "empty"
                | "full"
                | "array"
                | "asarray"
                | "arange"
                | "linspace"
                | "eye"
                | "identity"
                | "zeros_like"
                | "ones_like"
                | "full_like"
        ) {
            continue;
        }
        let Some(scope) = checker.semantic().function_scope(func) else {
            continue;
        };
        if !mutated(checker, scope, name) {
            continue;
        }
        let fix = if matches!(&*attr.value,Expr::Name(n) if scope.get(n.id.as_str()).is_none()) {
            replacement(checker, func, name, default)
        } else {
            None
        };
        let message = format!(
            "Every call shares the default array for {name}. Default to None and build the array inside the function before modifying it."
        );
        checker.report_full(&RULE, RULE.severity, param.range(), message, fix);
    }
}

fn mutated(checker: &Checker<'_>, scope: &Scope<'_>, name: &str) -> bool {
    let semantic = checker.semantic();
    scope.get_all(name).any(|id| {
        let binding = semantic.binding(id);
        if let Some(Stmt::AugAssign(aug)) = binding.statement(semantic)
            && matches!(&*aug.target, Expr::Name(n) if n.id == name)
        {
            return true;
        }
        binding.references().any(|id| {
            let reference = semantic.reference(id);
            if reference.scope_id() != binding.scope {
                return false;
            }
            let Some(parent) = reference
                .expression_id()
                .and_then(|node| semantic.parent_expression_id(node))
            else {
                return false;
            };
            match semantic.expression(parent) {
                Some(Expr::Subscript(sub)) => {
                    sub.ctx.is_store() && sub.value.range() == reference.range()
                }
                Some(Expr::Attribute(attr))
                    if matches!(
                        attr.attr.as_str(),
                        "fill" | "sort" | "resize" | "put" | "itemset" | "setfield" | "partition"
                    ) =>
                {
                    let receiver = semantic
                        .parent_expression_id(parent)
                        .and_then(|p| semantic.expression(p));
                    matches!(receiver, Some(Expr::Call(c)) if c.func.range() == attr.range())
                }
                _ => false,
            }
        })
    })
}

fn replacement(
    checker: &Checker<'_>,
    func: &StmtFunctionDef,
    name: &str,
    default: &ruff_python_ast::ExprCall,
) -> Option<Fix> {
    let first = body_without_leading_docstring(&func.body).first()?;
    let indent = indentation_at_offset(first.start(), checker.source())?;
    let nl = checker.stylist().line_ending().as_str();
    let init = format!(
        "{name} = {} if {name} is None else {name}{nl}{indent}",
        checker.slice(default)
    );
    Some(Fix::unsafe_edits(
        Edit::range_replacement("None".to_owned(), default.range()),
        [Edit::insertion(init, first.start())],
    ))
}
