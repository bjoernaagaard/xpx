use std::path::Path;

use anyhow::{Result, ensure};
use ruff_text_size::TextRange;
use serde::Deserialize;

use crate::checker::Checker;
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
    external: String,
    replacement: String,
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
        let root = owner.split('.').next();
        let owning_module = if owner.contains('.') {
            module
                .iter()
                .map(String::as_str)
                .take(owner.split('.').count())
                .eq(owner.split('.'))
        } else {
            matches!(module, [name] if name == owner)
                || matches!(module, [name, init] if name == owner && init == "__init__")
        };
        !super::test_path(path)
            && !owning_module
            && (self.files.has_include() || module.first().map(String::as_str) == root)
            && self.files.matches(path)
    }
}

pub(crate) enum Evidence {
    Access(TextRange),
    Import(TextRange),
}

pub(crate) struct Hit<'a> {
    api: &'a Canonical,
    evidence: Evidence,
}

impl Hit<'_> {
    pub(crate) fn report(self, checker: &mut Checker<'_>, stable: impl Fn(&str) -> bool) {
        let range = match self.evidence {
            Evidence::Import(range) => range,
            Evidence::Access(range) if stable(&self.api.external) => range,
            Evidence::Access(_) => return,
        };
        checker.report(
            &RULE,
            range,
            format!(
                "Use `{}` instead of `{}`.",
                self.api.replacement, self.api.external
            ),
        );
    }
}

pub(crate) fn check<'a>(
    apis: &[&'a Canonical],
    symbol: &str,
    evidence: Evidence,
    hits: &mut Vec<Hit<'a>>,
) {
    let Some(&api) = apis.iter().find(|api| api.external == symbol) else {
        return;
    };
    if let Some(hit) = hits.iter_mut().find(|h| h.api.external == symbol) {
        // An explicit import remains evidence even when a module escapes.
        if matches!(hit.evidence, Evidence::Access(_)) && matches!(evidence, Evidence::Import(_)) {
            hit.evidence = evidence;
        }
    } else {
        hits.push(Hit { api, evidence });
    }
}
