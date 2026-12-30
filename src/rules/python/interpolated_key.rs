use ruff_python_ast::{Expr, ExprFString, Operator, StringFlags};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::last_identifier;

pub static RULE: RuleMeta = RuleMeta {
    id: "python/interpolated-key",
    name: "interpolated-key",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Write searchable keys and attribute names in full.",
};

const MESSAGE: &str = "This name is built from parts, so a search for the whole name finds nothing. Write each name out whole, such as a dict from each value to its full name.";

pub fn check(checker: &mut Checker<'_>, string: &ExprFString) {
    let lookup = match checker.semantic().current_expression_parent() {
        Some(Expr::BinOp(op)) if op.op == Operator::Div => return,
        Some(Expr::Call(call))
            if call
                .arguments
                .args
                .iter()
                .any(|a| a.range() == string.range()) =>
        {
            if matches!(
                last_identifier(&call.func),
                Some(
                    "Path"
                        | "PurePath"
                        | "PosixPath"
                        | "WindowsPath"
                        | "open"
                        | "joinpath"
                        | "with_name"
                )
            ) {
                return;
            }
            matches!(
                checker.slice(call.func.as_ref()),
                "getattr"
                    | "setattr"
                    | "hasattr"
                    | "delattr"
                    | "import_module"
                    | "importlib.import_module"
                    | "__import__"
            )
        }
        _ => false,
    };
    for part in string.value.f_strings() {
        if part.flags.is_triple_quoted()
            || part.flags.opener_len().to_u32() != 2
            || part.elements.interpolations().next().is_none()
        {
            continue;
        }
        let text = checker.slice(ruff_text_size::TextRange::new(
            part.start() + part.flags.opener_len(),
            part.end() - part.flags.closer_len(),
        ));
        if text.contains(char::is_whitespace) || text.contains(['\'', '"']) || file_name(text) {
            continue;
        }
        if lookup
            || !text.contains('/')
                && text.match_indices(".{").any(|(i, _)| {
                    text[..i]
                        .bytes()
                        .rev()
                        .take_while(|b| b.is_ascii_alphabetic() || *b == b'_')
                        .nth(1)
                        .is_some()
                })
        {
            checker.report(&RULE, part.range(), MESSAGE);
        }
    }
}

fn file_name(text: &str) -> bool {
    matches!(
        text.rsplit_once('.'),
        Some((
            _,
            "toml"
                | "json"
                | "jsonl"
                | "yaml"
                | "yml"
                | "plist"
                | "py"
                | "csv"
                | "tsv"
                | "txt"
                | "md"
                | "log"
                | "ini"
                | "cfg"
                | "conf"
                | "service"
                | "timer"
                | "socket"
                | "html"
                | "png"
                | "svg"
                | "pdf"
                | "parquet"
                | "feather"
                | "sqlite"
                | "db"
                | "lock"
                | "sh"
                | "pkl"
                | "npy"
                | "npz"
                | "zip"
                | "gz"
                | "tar"
        ))
    )
}
