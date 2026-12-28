use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, StringFlags};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/orjson-loads-decoded",
    name: "orjson-loads-decoded",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass UTF-8 bytes directly to orjson.loads.",
};

const MESSAGE: &str = "orjson reads UTF-8 bytes directly, and a str has to be turned back into UTF-8 before it is read. Pass the bytes, as orjson.loads($X).";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let [Expr::Call(decode)] = call.arguments.args.as_ref() else {
        return;
    };
    let Expr::Attribute(attr) = decode.func.as_ref() else {
        return;
    };
    if attr.attr.as_str() != "decode"
        || !call.arguments.keywords.is_empty()
        || !utf8(checker, decode)
        || !super::module_member(checker, &call.func, "orjson", "loads")
    {
        return;
    }
    let raw = attr.value.as_ref();
    let msg = MESSAGE.replace("$X", checker.slice(raw));
    let fix = (checker.resolves_unambiguously_to_module(&call.func, "orjson")
        && !checker
            .indexer()
            .comment_ranges()
            .intersects(decode.range())
        && !matches!(raw, Expr::Yield(_) | Expr::YieldFrom(_)))
    .then(|| {
        Fix::unsafe_edit(Edit::range_replacement(
            super::render(checker, raw),
            decode.range(),
        ))
    });
    checker.report_full(&RULE, RULE.severity, call.range(), msg, fix);
}

fn utf8(checker: &Checker<'_>, decode: &ExprCall) -> bool {
    if decode.arguments.is_empty() {
        return true;
    }
    let Some(Expr::StringLiteral(s)) = decode.arguments.find_argument_value("encoding", 0) else {
        return false;
    };
    let Some(literal) = s.as_single_part_string() else {
        return false;
    };
    let text = checker.slice(literal.content_range());
    decode.arguments.len() == 1
        && literal.flags.opener_len().to_u32() == 1
        && ["utf8", "utf-8", "utf_8"]
            .iter()
            .any(|e| text.eq_ignore_ascii_case(e))
}
