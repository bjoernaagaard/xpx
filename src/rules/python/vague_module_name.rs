use std::ffi::OsStr;
use std::path::Path;

use ruff_text_size::TextRange;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/vague-module-name",
    name: "vague-module-name",
    pack: Pack::Python,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Name modules after what they hold instead of generic catch-all names.",
};

const MESSAGE: &str = "This module's name does not say what it holds. Name it after its contents, and split it when the contents have no single name.";

const VAGUE_NAMES: &[&str] = &[
    "base",
    "util",
    "utils",
    "helper",
    "helpers",
    "common",
    "misc",
    "config",
    "types",
    "constants",
    "handlers",
];

pub fn check(checker: &mut Checker<'_>) {
    if is_vague_module_path(checker.path()) {
        checker.report(&RULE, TextRange::default(), MESSAGE);
    }
}

fn is_vague_module_path(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    let module_name = if file_name == "__init__.py" {
        path.parent()
            .and_then(Path::file_name)
            .and_then(OsStr::to_str)
    } else if path.extension() == Some(OsStr::new("py")) {
        path.file_stem().and_then(OsStr::to_str)
    } else {
        None
    };
    module_name.is_some_and(|name| VAGUE_NAMES.contains(&name))
}
