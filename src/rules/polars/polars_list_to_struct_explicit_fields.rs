use ruff_python_ast::{Arguments, Expr, ExprAttribute};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-list-to-struct-explicit-fields",
    name: "polars-list-to-struct-explicit-fields",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Specify field names for Polars 2.x list.to_struct.",
};

pub fn check<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute, arguments: &'a Arguments) {
    let Expr::Attribute(namespace) = attr.value.as_ref() else {
        return;
    };
    let Expr::Call(origin) = namespace.value.as_ref() else {
        return;
    };
    if namespace.attr.as_str() != "list"
        || !["col", "Series"]
            .iter()
            .any(|member| super::is_polars(checker, &origin.func, member))
        || !lists_every_argument(arguments)
    {
        return;
    }
    let range = if let Some(keyword) = arguments.keywords.iter().find(|keyword| {
        keyword
            .arg
            .as_ref()
            .is_some_and(|arg| matches!(arg.as_str(), "upper_bound" | "n_field_strategy"))
    }) {
        keyword.range()
    } else if let Some(value @ Expr::Lambda(_)) = arguments.find_argument_value("fields", 0) {
        value.range()
    } else if arguments.args.is_empty() && arguments.keywords.is_empty() {
        attr.attr.range()
    } else {
        return;
    };
    checker.report(&RULE, range, "Polars 2.x list.to_struct needs a sequence of field names. The number of names sets the output width.");
}
