use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number, UnaryOp};
use ruff_text_size::Ranged;

use super::{argument_text, import_edit_fits, imported_name, needs_import};
use crate::checker::Checker;
use crate::edits::insert_import_statement;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/dict-mapper-not-int",
    name: "dict-mapper-not-int",
    pack: Pack::Sklego,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "`DictMapper` converts mapped values and the default to integers.",
};

const FRACTION: &str = "DictMapper casts every mapped value and the default to int, so a float loses its fraction without a warning. {\"a\": 0.5, \"b\": 1.7} came back as 0 and 1. Map to whole numbers, or map the column with pandas Series.map before the pipeline.";
const TEXT: &str = "DictMapper casts every mapped value and the default to int, so a text value that is no whole number raises ValueError \"invalid literal for int()\" in transform, and a NaN default raises \"cannot convert float NaN to integer\". Map to whole numbers, or map the column with pandas Series.map before the pipeline.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let mapper = call.arguments.find_argument_value("mapper", 0);
    let default = call.arguments.find_argument_value("default", 1);
    let mut values = mapper
        .and_then(Expr::as_dict_expr)
        .into_iter()
        .flat_map(|d| d.items.iter())
        .filter(|item| item.key.is_some())
        .map(|item| &item.value);
    let fractional = values.clone().any(|v| fraction(checker, v))
        || default.is_some_and(|v| fraction(checker, v));
    let invalid = values.any(text) || default.is_some_and(|v| text(v) || nan(checker, v));
    for (matched, message) in [(fractional, FRACTION), (invalid, TEXT)] {
        if matched {
            let fix = mapper
                .zip(default)
                .and_then(|(mapping, fallback)| transformer(checker, call, mapping, fallback));
            checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
        }
    }
}

fn fraction(checker: &Checker<'_>, value: &Expr) -> bool {
    let value = match value {
        Expr::UnaryOp(op) if matches!(op.op, UnaryOp::UAdd | UnaryOp::USub) => op.operand.as_ref(),
        _ => value,
    };
    value
        .as_number_literal_expr()
        .is_some_and(|n| matches!(n.value, Number::Float(_)))
        && checker
            .slice(value)
            .split_once('.')
            .is_some_and(|(_, digits)| {
                digits
                    .bytes()
                    .take_while(u8::is_ascii_digit)
                    .any(|b| b != b'0')
            })
}

fn text(value: &Expr) -> bool {
    let Some(s) = value.as_string_literal_expr() else {
        return false;
    };
    let trimmed = s.value.to_str().trim();
    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit())
}

fn nan(checker: &Checker<'_>, value: &Expr) -> bool {
    match value {
        Expr::Attribute(a) if a.attr.as_str() == "nan" => ["numpy", "math"]
            .iter()
            .any(|root| imported_name(checker, value, root) == Some("nan")),
        Expr::Call(c) if checker.semantic().match_builtin_expr(&c.func, "float") => {
            matches!(c.arguments.args.as_ref(), [Expr::StringLiteral(s)] if s.value.to_str() == "nan")
                && c.arguments.keywords.is_empty()
        }
        _ => false,
    }
}

fn transformer(
    checker: &Checker<'_>,
    call: &ExprCall,
    mapping: &Expr,
    fallback: &Expr,
) -> Option<Fix> {
    if call.arguments.len() != 2
        || mapping.is_starred_expr()
        || fallback.is_starred_expr()
        || call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
        || checker.indexer().comment_ranges().intersects(call.range())
    {
        return None;
    }
    let nl = checker.stylist().line_ending().as_str();
    let imports = match (
        needs_import(
            checker,
            call.start(),
            "sklearn.preprocessing",
            "FunctionTransformer",
        )?,
        needs_import(checker, call.start(), "numpy", "vectorize")?,
    ) {
        (true, true) => Some(format!(
            "from sklearn.preprocessing import FunctionTransformer{nl}from numpy import vectorize"
        )),
        (true, false) => Some("from sklearn.preprocessing import FunctionTransformer".to_string()),
        (false, true) => Some("from numpy import vectorize".to_string()),
        _ => None,
    };
    let import_edit = imports.map(|s| insert_import_statement(checker, &s));
    if let Some(ref edit) = import_edit
        && !import_edit_fits(checker, checker.semantic().scope_id, call.start(), edit)
    {
        return None;
    }
    let replacement = format!(
        "FunctionTransformer(lambda X, mapping={}, default={}: vectorize(lambda value: mapping.get(value, default), otypes=[object])(X))",
        argument_text(checker, mapping),
        argument_text(checker, fallback)
    );
    let edit = Edit::range_replacement(replacement, call.range());
    Some(Fix::unsafe_edits(edit, import_edit))
}
