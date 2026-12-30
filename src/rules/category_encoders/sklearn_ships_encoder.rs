use super::{category_member, inside_column_transformer};
use crate::checker::Checker;
use crate::edits::{ensure_from_import, ensure_import};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{last_identifier, lists_every_argument};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_python_semantic::Imported;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/sklearn-ships-encoder",
    name: "sklearn-ships-encoder",
    pack: Pack::CategoryEncoders,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Consider scikit-learn equivalents for basic encoder configurations.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
    let (options, note) = match name {
        "OneHotEncoder" => (
            "handle_unknown=\"ignore\", sparse_output=False",
            "Use handle_unknown=\"ignore\" to encode unseen categories as zeros.",
        ),
        "OrdinalEncoder" => (
            "handle_unknown=\"use_encoded_value\", unknown_value=-1",
            "Its codes start at zero and follow sorted order.",
        ),
        "TargetEncoder" => (
            "",
            "Available since scikit-learn 1.3, it cross-fits training rows.",
        ),
        _ => return,
    };
    let args = &call.arguments;
    if !lists_every_argument(args)
        || args.keywords.iter().any(|kw| match kw.arg.as_deref() {
            Some("cols" | "verbose" | "return_df") => false,
            Some("use_cat_names") => name != "OneHotEncoder",
            _ => true,
        })
    {
        return;
    }
    if let Some(Expr::Call(parent)) = checker.semantic().current_expression_parent()
        && matches!(
            category_member(checker, &parent.func).or_else(|| last_identifier(&parent.func)),
            Some("PolynomialWrapper" | "NestedCVWrapper")
        )
    {
        return;
    }
    let cols = args.find_keyword("cols").map(|kw| &kw.value);
    if cols.is_none() && inside_column_transformer(checker) {
        return;
    }
    let fix = replacement(checker, call, name, options, cols);
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!("Consider the faster sklearn.preprocessing.{name} in a ColumnTransformer. {note}"),
        fix,
    );
}

fn replacement(
    checker: &Checker<'_>,
    call: &ExprCall,
    name: &str,
    options: &str,
    cols: Option<&Expr>,
) -> Option<Fix> {
    if !call.arguments.args.is_empty()
        || checker.indexer().comment_ranges().intersects(call.range())
        || !can_import(checker, "sklearn", &["sklearn"])
    {
        return None;
    }
    let mut imports = Vec::new();
    imports.extend(ensure_import(checker, "sklearn.preprocessing", None));
    let encoder = format!("sklearn.preprocessing.{name}({options})");
    let replacement = match cols {
        None | Some(Expr::NoneLiteral(_)) => encoder,
        Some(Expr::StringLiteral(s)) if s.value.to_str() == "all" => encoder,
        Some(columns) => {
            if !can_import(
                checker,
                "make_column_transformer",
                &["sklearn", "compose", "make_column_transformer"],
            ) {
                return None;
            }
            imports.extend(ensure_from_import(
                checker,
                "sklearn.compose",
                "make_column_transformer",
            ));
            let columns = checker.slice(columns);
            format!("make_column_transformer(({encoder}, {columns}), remainder=\"passthrough\")")
        }
    };
    Some(Fix::unsafe_edits(
        Edit::range_replacement(replacement, call.range()),
        imports,
    ))
}

fn can_import(checker: &Checker<'_>, name: &str, expected: &[&str]) -> bool {
    let semantic = checker.semantic();
    let Some(id) = semantic.lookup_symbol(name).binding_id() else {
        return true;
    };
    let scope = &semantic.scopes[semantic.binding(id).scope];
    scope.get_all(name).all(|candidate| {
        semantic
            .binding(candidate)
            .as_any_import()
            .is_some_and(|import| {
                let path = import.qualified_name().segments();
                if name == "sklearn" {
                    path.starts_with(expected)
                } else {
                    path == expected
                }
            })
    })
}
