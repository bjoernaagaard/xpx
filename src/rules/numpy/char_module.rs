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
    let note = match attr.attr.as_str() {
        "equal" | "not_equal" | "greater" | "greater_equal" | "less" | "less_equal" => {
            " Comparisons now preserve trailing whitespace."
        }
        "partition" | "rpartition" => " The result is a tuple of three arrays.",
        "multiply" | "slice" | "add" | "capitalize" | "center" | "count" | "decode" | "encode"
        | "endswith" | "expandtabs" | "find" | "index" | "isalnum" | "isalpha" | "isdecimal"
        | "isdigit" | "islower" | "isnumeric" | "isspace" | "istitle" | "isupper" | "ljust"
        | "lower" | "lstrip" | "mod" | "replace" | "rfind" | "rindex" | "rjust" | "rstrip"
        | "startswith" | "str_len" | "strip" | "swapcase" | "title" | "translate" | "upper"
        | "zfill" => "",
        _ => return,
    };
    let edit = Edit::range_replacement("strings".to_owned(), char_module.attr.range());
    let fix = Fix::unsafe_edit(edit);
    checker.report_with_fix(
        &RULE,
        attr.range(),
        format!(
            "numpy.char is legacy. Use numpy.strings.{} on NumPy 2.0 or later.{note}",
            attr.attr
        ),
        fix,
    );
}
