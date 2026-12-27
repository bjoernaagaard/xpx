use anyhow::{Result, bail};
use rustc_hash::FxHashSet;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
#[repr(u8)]
pub enum Pack {
    Arch = 0,
    Pandas = 1,
}

#[derive(Debug, Clone, Copy)]
pub struct PackMeta {
    pub name: &'static str,
    pub every_file: bool,
    pub import_roots: &'static [&'static str],
}

impl Pack {
    pub const ALL: &'static [Self] = &[Self::Arch, Self::Pandas];

    #[must_use]
    pub const fn meta(self) -> PackMeta {
        match self {
            Self::Arch => PackMeta {
                name: "arch",
                every_file: false,
                import_roots: &["arch"],
            },
            Self::Pandas => PackMeta {
                name: "pandas",
                every_file: false,
                import_roots: &["pandas"],
            },
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.meta().name
    }

    #[inline]
    const fn bit(self) -> u64 {
        1u64 << (self as u8)
    }
}

/// Compact O(1) bitset of library packs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PackSet(u64);

const _: () = assert!(Pack::ALL.len() <= 64);

impl PackSet {
    #[inline]
    pub fn insert(&mut self, pack: Pack) {
        self.0 |= pack.bit();
    }

    #[inline]
    #[must_use]
    pub const fn contains(self, pack: Pack) -> bool {
        (self.0 & pack.bit()) != 0
    }

    #[inline]
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FixSafety {
    Safe,
    Unsafe,
    Mixed,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuleMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub pack: Pack,
    pub severity: Severity,
    pub fix_safety: FixSafety,
    pub summary: &'static str,
}

pub static ALL_RULES: &[&RuleMeta] = &[
    &crate::rules::arch::reindex_is_default::RULE,
    &crate::rules::pandas::apply_pd_series::RULE,
];

/// Precompiled set of enabled rules and packs, built once per invocation.
#[derive(Debug, Clone)]
pub struct RuleSet {
    all_enabled: bool,
    enabled_ids: FxHashSet<&'static str>,
    enabled_packs: PackSet,
}

impl Default for RuleSet {
    fn default() -> Self {
        let mut enabled_packs = PackSet::default();
        for rule in ALL_RULES {
            enabled_packs.insert(rule.pack);
        }
        Self {
            all_enabled: true,
            enabled_ids: FxHashSet::default(),
            enabled_packs,
        }
    }
}

impl RuleSet {
    /// Compile `--select` / `--ignore` selectors once, failing on any unknown selector.
    pub fn from_selectors(select: &[String], ignore: &[String]) -> Result<Self> {
        if select.is_empty() && ignore.is_empty() {
            return Ok(Self::default());
        }

        for selector in select.iter().chain(ignore.iter()) {
            if !is_known_selector(selector) {
                bail!("unknown rule or pack selector `{selector}`");
            }
        }

        let mut enabled_ids = FxHashSet::default();
        let mut enabled_packs = PackSet::default();

        for rule in ALL_RULES {
            let selected = select.is_empty() || select.iter().any(|s| matches_selector(rule, s));
            let ignored = ignore.iter().any(|s| matches_selector(rule, s));
            if selected && !ignored {
                enabled_ids.insert(rule.id);
                enabled_packs.insert(rule.pack);
            }
        }

        Ok(Self {
            all_enabled: false,
            enabled_ids,
            enabled_packs,
        })
    }

    #[inline]
    #[must_use]
    pub fn is_enabled(&self, rule: &RuleMeta) -> bool {
        self.all_enabled || self.enabled_ids.contains(rule.id)
    }

    #[inline]
    #[must_use]
    pub const fn enabled_packs(&self) -> PackSet {
        self.enabled_packs
    }

    /// Compute the active packs for a file given its non-relative top-level imported roots.
    #[must_use]
    pub fn active_packs(&self, imported_roots: &FxHashSet<&str>) -> PackSet {
        let mut active = PackSet::default();
        for &pack in Pack::ALL {
            if !self.enabled_packs.contains(pack) {
                continue;
            }
            let meta = pack.meta();
            if meta.every_file
                || meta
                    .import_roots
                    .iter()
                    .any(|root| imported_roots.contains(root))
            {
                active.insert(pack);
            }
        }
        active
    }
}

fn is_known_selector(selector: &str) -> bool {
    Pack::ALL.iter().any(|p| p.as_str() == selector)
        || ALL_RULES
            .iter()
            .any(|rule| rule.id == selector || rule.name == selector)
}

fn matches_selector(rule: &RuleMeta, selector: &str) -> bool {
    selector == rule.id || selector == rule.name || selector == rule.pack.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_ids_are_unique_and_canonical() {
        let mut seen = FxHashSet::default();
        for rule in ALL_RULES {
            assert!(
                seen.insert(rule.id),
                "duplicate rule id in registry: {}",
                rule.id
            );
            assert_eq!(
                rule.id,
                format!("{}/{}", rule.pack.as_str(), rule.name),
                "rule id must match `<pack>/<name>`"
            );
        }
    }

    #[test]
    fn rejects_unknown_selector() {
        assert!(RuleSet::from_selectors(&["nonexistent-rule".to_string()], &[]).is_err());
        assert!(RuleSet::from_selectors(&[], &["no-such-pack".to_string()]).is_err());
    }
}
