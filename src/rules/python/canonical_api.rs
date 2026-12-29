use std::path::Path;

use anyhow::{Result, ensure};
use ruff_text_size::TextRange;
use rustc_hash::FxHashSet;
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
    pub(crate) fn stable(&self, stable: impl Fn(&str) -> bool) -> bool {
        matches!(self.evidence, Evidence::Import(_)) || stable(&self.api.external)
    }

    pub(crate) fn range(&self) -> TextRange {
        match self.evidence {
            Evidence::Import(range) | Evidence::Access(range) => range,
        }
    }
}

// Only unsuppressed occurrences compete for the single diagnostic per symbol.
// An explicit import takes priority over an access, even if it occurs later.
pub(crate) fn report(checker: &mut Checker<'_>, hits: &[Hit<'_>]) {
    let imports: FxHashSet<_> = hits
        .iter()
        .filter(|hit| matches!(hit.evidence, Evidence::Import(_)))
        .map(|hit| hit.api.external.as_str())
        .collect();
    let mut seen = FxHashSet::default();
    for hit in hits {
        let external = hit.api.external.as_str();
        if (matches!(hit.evidence, Evidence::Access(_)) && imports.contains(external))
            || !seen.insert(external)
        {
            continue;
        }
        let message = format!("Use `{}` instead of `{external}`.", hit.api.replacement);
        crate::baseline::capture_canonical(&message, external);
        checker.report(&RULE, hit.range(), message);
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
    hits.push(Hit { api, evidence });
}
