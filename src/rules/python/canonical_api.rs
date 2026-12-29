use std::path::Path;

use anyhow::{Result, ensure};
use ruff_text_size::TextRange;
use serde::Deserialize;

use crate::policy::Files;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/canonical-api",
    name: "canonical-api",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use the project's canonical implementation of an external API.",
};

#[derive(Debug)]
pub(crate) struct Canonical {
    pub external: String,
    pub replacement: String,
    files: Files,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mapping {
    replacement: String,
    files: Option<Vec<String>>,
    #[serde(default, alias = "exempt")]
    exclude: Vec<String>,
}

impl Canonical {
    pub(crate) fn compile(external: String, raw: toml::Value) -> Result<Self> {
        let mapping = match raw {
            toml::Value::String(replacement) => Mapping {
                replacement,
                files: None,
                exclude: Vec::new(),
            },
            value => value.try_into()?,
        };
        for name in [&external, &mapping.replacement] {
            ensure!(
                name.contains('.') && name.split('.').all(crate::rules::pandas::is_identifier),
                "canonical-apis requires dotted names, got `{name}`"
            );
        }
        Ok(Self {
            external,
            replacement: mapping.replacement,
            files: Files::compile(mapping.files, &mapping.exclude)?,
        })
    }

    pub(crate) fn active(&self, path: &Path, module: &[String]) -> bool {
        let Some((owner, _)) = self.replacement.rsplit_once('.') else {
            return false;
        };
        !super::test_path(path)
            && self.files.matches(path)
            && module.first().map(String::as_str) == owner.split('.').next()
            && !module
                .iter()
                .map(String::as_str)
                .take(owner.split('.').count())
                .eq(owner.split('.'))
    }
}

pub(crate) fn check<'a>(
    apis: &[&'a Canonical],
    symbol: &str,
    range: TextRange,
    hits: &mut Vec<(&'a Canonical, TextRange)>,
) {
    if let Some(&api) = apis.iter().find(|api| api.external == symbol)
        && !hits.iter().any(|(previous, _)| previous.external == symbol)
    {
        hits.push((api, range));
    }
}
