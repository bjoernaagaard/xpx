//! Configured import contracts use normal policy selectors, even in a pure build.
use anyhow::{Result, ensure};
use serde::Deserialize;

use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub(crate) static LAYERS: RuleMeta = RuleMeta {
    id: "policy/layers",
    name: "policy/layers",
    pack: Pack::Policy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Do not import a higher layer.",
};

pub(crate) static FORBIDDEN: RuleMeta = RuleMeta {
    id: "policy/forbidden",
    name: "policy/forbidden",
    pack: Pack::Policy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Avoid forbidden dependencies, including indirect imports.",
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Architecture {
    pub layers: Option<Vec<String>>,
    #[serde(default, deserialize_with = "forbidden_tables")]
    pub forbidden: Vec<Forbidden>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Forbidden {
    pub from: Vec<String>,
    pub to: Vec<String>,
}

// Serde otherwise accepts positional arrays for a named struct.
fn forbidden_tables<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Vec<Forbidden>, D::Error> {
    Vec::<toml::Table>::deserialize(de)?
        .into_iter()
        .map(|table| table.try_into().map_err(serde::de::Error::custom))
        .collect()
}

impl Architecture {
    pub fn rules(&self) -> impl Iterator<Item = &'static RuleMeta> {
        self.layers
            .as_ref()
            .map(|_| &LAYERS)
            .into_iter()
            .chain((!self.forbidden.is_empty()).then_some(&FORBIDDEN))
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.rules().next().is_some(),
            "architecture needs layers or forbidden dependencies"
        );
        if let Some(layers) = &self.layers {
            ensure!(
                layers.len() >= 2,
                "architecture.layers needs at least two modules"
            );
            validate_modules(layers, "layers")?;
        }
        for ban in &self.forbidden {
            validate_modules(&ban.from, "forbidden.from")?;
            validate_modules(&ban.to, "forbidden.to")?;
        }
        Ok(())
    }
}

fn validate_modules(names: &[String], field: &str) -> Result<()> {
    ensure!(!names.is_empty(), "architecture.{field} cannot be empty");
    for (i, name) in names.iter().enumerate() {
        ensure!(
            name.split('.').all(crate::diagnostic::is_python_identifier),
            "invalid module name `{name}` in architecture.{field}"
        );
        for other in &names[..i] {
            ensure!(
                !contains_module(name, other) && !contains_module(other, name),
                "overlapping modules `{name}` and `{other}` in architecture.{field}"
            );
        }
    }
    Ok(())
}

pub(crate) fn contains_module(package: &str, module: &str) -> bool {
    module == package
        || module
            .strip_prefix(package)
            .is_some_and(|tail| tail.starts_with('.'))
}
