use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{LazyLock, OnceLock};

use serde::{Deserialize, Serialize};
use xpx::registry::FixSafety;

const RAW_RULE_DOCS_JSON: &str = include_str!("../assets/rule-docs.json");

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RuleExample {
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RuleDoc {
    pub explanation: String,
    pub examples: Vec<RuleExample>,
    #[serde(skip)]
    pub explanation_uri: OnceLock<Option<lsp_types::Url>>,
}

static RULE_DOCS: LazyLock<BTreeMap<String, RuleDoc>> = LazyLock::new(|| {
    serde_json::from_str(RAW_RULE_DOCS_JSON)
        .expect("embedded assets/rule-docs.json must be valid JSON matching RuleDoc schema")
});

pub fn lookup(rule_id: &str) -> Option<&'static RuleDoc> {
    RULE_DOCS.get(rule_id)
}

pub const fn fix_advice(fix_safety: FixSafety) -> &'static str {
    match fix_safety {
        FixSafety::Safe => {
            "Safe autofix available. Run `xpx check --fix` to apply it, or `xpx check --diff` to preview changes."
        }
        FixSafety::Unsafe => {
            "Unsafe autofix available. Run `xpx check --fix --unsafe-fixes` (or `xpx check --diff --unsafe-fixes` to preview) and review the result."
        }
        FixSafety::Mixed => {
            "Safe and unsafe autofixes available depending on the pattern. Run `xpx check --fix` for safe fixes, or `xpx check --fix --unsafe-fixes` to include unsafe fixes (preview with `--diff`)."
        }
        FixSafety::None => "No automatic fix is available for this rule; update the code manually.",
    }
}

pub fn append_terminal_sections(buf: &mut String, fix_safety: FixSafety, doc: Option<&RuleDoc>) {
    let _ = writeln!(buf);
    let _ = writeln!(buf, "## Fix");
    let _ = writeln!(buf);
    let _ = writeln!(buf, "{}", fix_advice(fix_safety));

    let Some(doc) = doc else {
        return;
    };

    if !doc.explanation.is_empty() {
        let _ = writeln!(buf);
        let _ = writeln!(buf, "## Explanation");
        let _ = writeln!(buf);
        let _ = writeln!(buf, "{}", doc.explanation);
    }

    if !doc.examples.is_empty() {
        let _ = writeln!(buf);
        if doc.examples.len() == 1 {
            let _ = writeln!(buf, "## Example");
        } else {
            let _ = writeln!(buf, "## Examples");
        }
        for (idx, example) in doc.examples.iter().enumerate() {
            let _ = writeln!(buf);
            if doc.examples.len() > 1 {
                let _ = writeln!(buf, "### Example {}", idx + 1);
                let _ = writeln!(buf);
            }
            let _ = writeln!(buf, "Before:");
            let _ = writeln!(buf, "```python");
            let _ = writeln!(buf, "{}", example.before);
            let _ = writeln!(buf, "```");
            let _ = writeln!(buf);
            let _ = writeln!(buf, "After:");
            let _ = writeln!(buf, "```python");
            let _ = writeln!(buf, "{}", example.after);
            let _ = writeln!(buf, "```");
        }
    }
}
