use ruff_python_ast::{ExprCall, PythonVersion};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{has_keyword_unpacking, in_raises_context};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/json-unknown-keyword",
    name: "json-unknown-keyword",
    pack: Pack::Python,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Avoid unknown keyword arguments forwarded to JSONDecoder or JSONEncoder.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(qualified) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    let ["json", func @ ("loads" | "load" | "dumps" | "dump")] = qualified.segments() else {
        return;
    };
    if !super::imported(checker, &call.func, "json")
        || has_keyword_unpacking(&call.arguments)
        || call.arguments.find_keyword("cls").is_some()
        || in_raises_context(checker)
        || super::in_try_body(checker, call.range(), "TypeError")
    {
        return;
    }
    let func = *func;
    let target = checker.target_version();
    let is_decode = matches!(func, "loads" | "load");
    for kw in &call.arguments.keywords {
        let Some(arg) = kw.arg.as_ref() else {
            continue;
        };
        let name = arg.as_str();
        if accepts_keyword(func, name, target)
            || (name == "array_hook"
                && is_decode
                && super::version_guarded(checker, call.range(), super::VersionGuard::From315))
        {
            continue;
        }
        checker.report(&RULE, kw.range(), format_message(func, name));
    }
}

fn accepts_keyword(func: &str, name: &str, target: PythonVersion) -> bool {
    match func {
        "loads" | "load" => {
            (func == "loads" && name == "s")
                || (func == "load" && name == "fp")
                || (name == "array_hook" && target >= PythonVersion::PY315)
                || matches!(name, "cls" | "object_hook" | "parse_float" | "parse_int")
                || matches!(name, "parse_constant" | "object_pairs_hook" | "strict")
        }
        "dumps" | "dump" => {
            (func == "dump" && name == "fp")
                || matches!(name, "obj" | "skipkeys" | "ensure_ascii" | "check_circular")
                || matches!(name, "allow_nan" | "cls" | "indent" | "separators")
                || matches!(name, "default" | "sort_keys")
        }
        _ => false,
    }
}

fn format_message(func: &str, kw: &str) -> String {
    match (func, kw) {
        ("load", "s") => "`json.load` has no `s` argument: `json.load` passes `fp.read()` to `json.loads` as `s`, which raises TypeError for multiple values for argument `s`. Remove it.".to_owned(),
        ("loads" | "load", "array_hook") => format!(
            "`json.{func}` has no `array_hook` argument before Python 3.15: without `cls=` it reaches the `JSONDecoder` constructor, which raises TypeError. Remove it or target Python 3.15+."
        ),
        ("loads" | "load", "encoding") => format!(
            "`json.{func}` has no `encoding` argument: without `cls=` it reaches the `JSONDecoder` constructor, which raises TypeError. Remove it, and decode non-UTF-8 bytes explicitly before calling `json.{func}`."
        ),
        ("loads" | "load", _) => format!(
            "`json.{func}` has no `{kw}` argument: without `cls=` it reaches the `JSONDecoder` constructor, which raises TypeError. Remove it."
        ),
        _ => format!(
            "`json.{func}` has no `{kw}` argument: without `cls=` it reaches the `JSONEncoder` constructor, which raises TypeError. Remove it."
        ),
    }
}
