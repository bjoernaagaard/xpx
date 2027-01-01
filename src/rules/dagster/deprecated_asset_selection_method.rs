use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, InterpolatedStringElements, Operator};
use ruff_python_semantic::{BindingKind, ScopeId, ScopeKind};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::unique_eager_binding;

use super::is_import;

pub static RULE: RuleMeta = RuleMeta {
    id: "dagster/deprecated-asset-selection-method",
    name: "deprecated-asset-selection-method",
    pack: Pack::Dagster,
    severity: Severity::Warning,
    fix_safety: FixSafety::Safe,
    summary: "Replace deprecated `AssetSelection.keys()` and `.sources()` with `.assets()` and `.roots()`.",
};

const KEYS_MSG: &str =
    "`AssetSelection.keys()` is deprecated; use `AssetSelection.assets()` instead.";
const SOURCES_MSG: &str = "`AssetSelection.sources()` is deprecated; use `.roots()` instead.";
const ASSET_SELECTION: &[&str] = &["dagster", "AssetSelection"];
const FACTORIES: &[&str] = &[
    "all",
    "assets",
    "keys",
    "groups",
    "key_prefixes",
    "tag",
    "kind",
    "checks",
    "checks_for_assets",
    "all_asset_checks",
    "from_string",
];
const COMBINATORS: &[&str] = &[
    "upstream",
    "downstream",
    "required_multi_asset_neighbors",
    "sinks",
    "roots",
    "sources",
    "without_checks",
    "upstream_source_assets",
    "tag",
    "kind",
];

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    let sem = checker.semantic();
    if sem.in_annotation() || sem.in_type_alias_value() {
        return;
    }
    let (message, replacement) = match attr.attr.as_str() {
        "keys"
            if call.arguments.keywords.is_empty()
                && is_import(checker, &attr.value, ASSET_SELECTION) =>
        {
            (KEYS_MSG, "assets")
        }
        "sources"
            if call.arguments.is_empty()
                && is_asset_selection_expr(checker, &attr.value, 0)
                && !has_asset_selection_override(checker) =>
        {
            (SOURCES_MSG, "roots")
        }
        _ => return,
    };

    let fix = (!exposes_source_spelling(checker, call.range())).then(|| {
        Fix::safe_edit(Edit::range_replacement(
            replacement.into(),
            attr.attr.range(),
        ))
    });
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn exposes_source_spelling(checker: &Checker<'_>, range: TextRange) -> bool {
    checker
        .semantic()
        .current_expressions()
        .skip(1)
        .any(|expr| match expr {
            Expr::TString(_) => true,
            Expr::FString(f) => f.value.f_strings().any(|p| in_debug(&p.elements, range)),
            _ => false,
        })
}

fn in_debug(elements: &InterpolatedStringElements, range: TextRange) -> bool {
    elements.interpolations().any(|e| {
        (e.debug_text.is_some() && e.expression.range().contains_range(range))
            || e.format_spec
                .as_deref()
                .is_some_and(|s| in_debug(&s.elements, range))
    })
}

fn is_asset_selection_expr(checker: &Checker<'_>, expr: &Expr, depth: usize) -> bool {
    if depth >= 8 {
        return false;
    }
    match expr {
        Expr::Call(call) => {
            let Expr::Attribute(attr) = call.func.as_ref() else {
                return false;
            };
            let name = attr.attr.as_str();
            (FACTORIES.contains(&name) && is_import(checker, &attr.value, ASSET_SELECTION))
                || (COMBINATORS.contains(&name)
                    && is_asset_selection_expr(checker, &attr.value, depth + 1))
        }
        Expr::BinOp(b) if matches!(b.op, Operator::BitOr | Operator::BitAnd | Operator::Sub) => {
            is_asset_selection_expr(checker, &b.left, depth + 1)
                && is_asset_selection_expr(checker, &b.right, depth + 1)
        }
        Expr::Name(_) => {
            unique_eager_binding(checker, expr, None).is_some_and(|id| {
                matches!(checker.semantic().binding(id).kind, BindingKind::Assignment)
            }) && checker
                .all_assignments_match(expr, |rhs| is_asset_selection_expr(checker, rhs, depth + 1))
        }
        _ => false,
    }
}

fn has_asset_selection_override(checker: &Checker<'_>) -> bool {
    let sem = checker.semantic();
    sem.scopes.iter_enumerated().any(|(id, scope)| {
        let ScopeKind::Class(cls) = scope.kind else {
            return false;
        };
        (scope.get("keys").is_some() || scope.get("sources").is_some())
            && checker.with_eval_scope(
                sem.scopes
                    .ancestor_ids(id)
                    .nth(1)
                    .unwrap_or_else(ScopeId::global),
                || {
                    cls.bases()
                        .iter()
                        .any(|b| is_asset_selection_base(checker, b, 0))
                },
            )
    })
}

fn is_asset_selection_base(checker: &Checker<'_>, expr: &Expr, depth: usize) -> bool {
    if depth >= 4 {
        return false;
    }
    let sem = checker.semantic();
    if (sem.matches_qualified_name(expr, ASSET_SELECTION)
        && checker.resolves_unambiguously_to_module(expr, "dagster"))
        || checker
            .all_assignments_match(expr, |rhs| is_asset_selection_base(checker, rhs, depth + 1))
    {
        return true;
    }
    expr.as_name_expr()
        .and_then(|name| sem.resolve_name(name))
        .is_some_and(|bid| {
            let binding = sem.binding(bid);
            let BindingKind::ClassDefinition(class_scope) = binding.kind else {
                return false;
            };
            let ScopeKind::Class(cls) = sem.scopes[class_scope].kind else {
                return false;
            };
            checker.with_eval_scope(binding.scope, || {
                cls.bases()
                    .iter()
                    .any(|base| is_asset_selection_base(checker, base, depth + 1))
            })
        })
}
