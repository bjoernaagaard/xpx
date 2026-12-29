use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprAttribute;
use ruff_text_size::Ranged;

use super::numpy_attr;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/char-module",
    name: "char-module",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use numpy.strings on NumPy 2.0 and later.",
};

pub fn check(checker: &mut Checker<'_>, attr: &ExprAttribute) {
    let Some(char_module) = numpy_attr(checker, &attr.value) else {
        return;
    };
    if char_module.attr.as_str() != "char" {
        return;
    }
    let (note, min_numpy): (&str, Option<&[u64]>) = match attr.attr.as_str() {
        "equal" | "not_equal" | "greater" | "greater_equal" | "less" | "less_equal" => {
            (" Comparisons now preserve trailing whitespace.", None)
        }
        "partition" | "rpartition" => (" The result is a tuple of three arrays.", None),
        "multiply" => ("", None),
        "slice" => ("", Some(&[2, 3])),
        "add" | "capitalize" | "center" | "count" | "decode" | "encode" | "endswith"
        | "expandtabs" | "find" | "index" | "isalnum" | "isalpha" | "isdecimal" | "isdigit"
        | "islower" | "isnumeric" | "isspace" | "istitle" | "isupper" | "ljust" | "lower"
        | "lstrip" | "mod" | "replace" | "rfind" | "rindex" | "rjust" | "rstrip" | "startswith"
        | "str_len" | "strip" | "swapcase" | "title" | "translate" | "upper" | "zfill" => {
            ("", Some(&[2, 0]))
        }
        _ => return,
    };
    let edit = Edit::range_replacement("strings".to_owned(), char_module.attr.range());
    let fix = match min_numpy {
        Some(_) if attr.ctx.is_load() => Fix::safe_edit(edit),
        _ => Fix::unsafe_edit(edit),
    };
    let release =
        if attr.attr.as_str() == "slice" && checker.config().targets.get("numpy").is_some() {
            "2.3"
        } else {
            "2.0"
        };
    checker.report_with_fix(
        RULE.since("2.0").optional_replacement(min_numpy),
        attr.range(),
        format!(
            "numpy.char is legacy. Use numpy.strings.{} on NumPy {release} or later.{note}",
            attr.attr
        ),
        fix,
    );
}
