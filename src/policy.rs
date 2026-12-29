//! Compile project policies once, then evaluate them in the checker's existing AST walk.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{Result, bail, ensure};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use regex::Regex;
use ruff_python_ast::helpers::{
    format_import_from_member, from_relative_import, resolve_imported_module_path, to_module_path,
};
use ruff_python_ast::{Expr, ExprCall, ExprContext, Number, Stmt, UnaryOp};
use ruff_python_semantic::Imported;
use ruff_text_size::{Ranged, TextRange};
use serde::Deserialize;

use crate::checker::Checker;
use crate::config::{Config, Named, normalize_glob_pattern};
use crate::edits::is_unconditional_in_scope;
use crate::registry::{FixSafety, Pack, RuleMeta, RuleSet, Severity};
use crate::rules::python::canonical_api::{self, Canonical};

#[derive(Debug, Deserialize)]
pub(crate) struct RawPolicy {
    pub id: String,
    message: String,
    severity: Option<Named<Severity>>,
    files: Option<Vec<String>>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(flatten)]
    kind: RawKind,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
enum RawKind {
    BanImports {
        #[serde(alias = "modules", alias = "patterns")]
        imports: Vec<String>,
        #[serde(default)]
        allow: Vec<String>,
    },
    BanKeyword {
        keyword: String,
        value: Option<toml::Value>,
        regex: Option<String>,
        callee: Option<String>,
    },
    ForbidDefinitions {
        name: Option<String>,
        base: Option<String>,
        owner: Option<String>,
    },
}

#[derive(Debug)]
enum Kind {
    Imports {
        imports: GlobSet,
        allow: GlobSet,
    },
    Keyword {
        keyword: GlobSet,
        value: Literal,
        callee: Option<GlobSet>,
    },
    Definitions {
        name: Option<GlobSet>,
        base: Option<GlobSet>,
    },
}

#[derive(Debug)]
enum Literal {
    Bool(bool),
    Integer(i64),
    String(String),
    Pattern(Regex),
}

impl Literal {
    fn compile(value: Option<toml::Value>, regex: Option<String>) -> Result<Self> {
        Ok(match (value, regex) {
            (Some(toml::Value::Boolean(v)), None) => Self::Bool(v),
            (Some(toml::Value::Integer(v)), None) => Self::Integer(v),
            (Some(toml::Value::String(v)), None) => Self::String(v),
            (None, Some(pattern)) => Self::Pattern(Regex::new(&pattern)?),
            _ => bail!(
                "ban-keyword requires exactly one bool, integer or string `value`, or a string `regex`"
            ),
        })
    }

    fn matches(&self, expr: &Expr) -> bool {
        match (self, expr) {
            (Self::Bool(v), Expr::BooleanLiteral(b)) => *v == b.value,
            (Self::String(v), Expr::StringLiteral(s)) => s.value.to_str() == v,
            (Self::Pattern(pattern), Expr::StringLiteral(s)) => pattern.is_match(s.value.to_str()),
            (Self::Integer(v), _) => {
                let (negative, number) = match expr {
                    Expr::UnaryOp(op) if matches!(op.op, UnaryOp::USub | UnaryOp::UAdd) => {
                        (op.op == UnaryOp::USub, op.operand.as_ref())
                    }
                    _ => (false, expr),
                };
                let Expr::NumberLiteral(n) = number else {
                    return false;
                };
                matches!(&n.value, Number::Int(i) if i.as_u64() == Some(v.unsigned_abs()) && (*v == 0 || negative == (*v < 0)))
            }
            _ => false,
        }
    }
}

fn globs(patterns: &[String], paths: bool) -> Result<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for raw in patterns {
        ensure!(!raw.trim().is_empty(), "empty policy pattern");
        let normalized;
        let pattern = if paths {
            normalized = normalize_glob_pattern(raw, "paths", "policy", true)?.0;
            &normalized
        } else {
            raw
        };
        builder.add(GlobBuilder::new(pattern).literal_separator(paths).build()?);
    }
    Ok(builder.build()?)
}

fn glob(pattern: String) -> Result<GlobSet> {
    globs(&[pattern], false)
}

#[derive(Debug)]
pub(crate) struct Files {
    include: Option<GlobSet>,
    exclude: GlobSet,
}

impl Files {
    pub(crate) fn compile(files: Option<Vec<String>>, exclude: &[String]) -> Result<Self> {
        Ok(Self {
            include: files.map(|v| globs(&v, true)).transpose()?,
            exclude: globs(exclude, true)?,
        })
    }

    pub(crate) fn matches(&self, path: &Path) -> bool {
        self.include
            .as_ref()
            .is_none_or(|files| files.is_match(path))
            && !self.exclude.is_match(path)
    }
}

// Diagnostics retain static metadata. Intern only bounded identifiers and severity,
// never project messages, matchers or paths. Reloading an unchanged ID reuses its slot.
fn metadata(id: &str, severity: Severity) -> Result<&'static RuleMeta> {
    static REGISTRY: Mutex<BTreeMap<(&str, Severity), &RuleMeta>> = Mutex::new(BTreeMap::new());
    ensure!(
        (1..=128).contains(&id.len())
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
        "invalid policy id `{id}`"
    );
    let mut registry = REGISTRY
        .lock()
        .map_err(|_| anyhow::anyhow!("policy registry unavailable"))?;
    if let Some(rule) = registry.get(&(id, severity)) {
        return Ok(rule);
    }
    ensure!(
        registry.len() < 4096,
        "policy registry full (4096 distinct policy IDs and severities)"
    );
    let full_id: &'static str = format!("policy/{id}").leak();
    let rule = Box::leak(Box::new(RuleMeta {
        id: full_id,
        name: full_id,
        pack: Pack::Policy,
        severity,
        fix_safety: FixSafety::None,
        summary: "Follow the configured project policy.",
    }));
    registry.insert((&full_id["policy/".len()..], severity), rule);
    Ok(rule)
}

#[derive(Debug)]
struct Policy {
    rule: &'static RuleMeta,
    message: String,
    files: Files,
    kind: Kind,
}

impl RawPolicy {
    fn compile(mut self) -> Result<Policy> {
        ensure!(!self.message.trim().is_empty(), "empty policy message");
        let kind = match self.kind {
            RawKind::BanImports { imports, allow } => {
                ensure!(!imports.is_empty(), "ban-imports needs import patterns");
                Kind::Imports {
                    imports: globs(&imports, false)?,
                    allow: globs(&allow, false)?,
                }
            }
            RawKind::BanKeyword {
                keyword,
                value,
                regex,
                callee,
            } => Kind::Keyword {
                keyword: glob(keyword)?,
                value: Literal::compile(value, regex)?,
                callee: callee.map(glob).transpose()?,
            },
            RawKind::ForbidDefinitions { name, base, owner } => {
                ensure!(
                    name.is_some() || base.is_some(),
                    "forbid-definitions needs a name or base"
                );
                if let Some(owner) = owner {
                    if !owner.ends_with('/') && !owner.ends_with("/**") {
                        self.exclude.push(format!("{owner}/**"));
                    }
                    self.exclude.push(owner);
                }
                Kind::Definitions {
                    name: name.map(glob).transpose()?,
                    base: base.map(glob).transpose()?,
                }
            }
        };
        Ok(Policy {
            files: Files::compile(self.files, &self.exclude)?,
            rule: metadata(&self.id, self.severity.map_or(Severity::Warning, |v| v.0))?,
            message: self.message,
            kind,
        })
    }
}

#[derive(Debug)]
pub(crate) struct Policies {
    policies: Vec<Policy>,
    canonical: Vec<Canonical>,
}

impl Policies {
    pub(crate) fn compile(
        raw: Vec<RawPolicy>,
        apis: BTreeMap<String, toml::Value>,
    ) -> Result<Option<Arc<Self>>> {
        if raw.is_empty() && apis.is_empty() {
            return Ok(None);
        }
        let mut ids = BTreeSet::new();
        let mut policies = Vec::new();
        for policy in raw {
            let rule = policy.compile()?;
            ensure!(
                ids.insert(rule.rule.id),
                "duplicate policy `{}`",
                rule.rule.id
            );
            policies.push(rule);
        }
        let canonical = apis
            .into_iter()
            .map(|(key, value)| Canonical::compile(key, value))
            .collect::<Result<_>>()?;
        Ok(Some(Arc::new(Self {
            policies,
            canonical,
        })))
    }

    pub(crate) fn rules(&self) -> impl Iterator<Item = &'static RuleMeta> {
        self.policies.iter().map(|p| p.rule)
    }

    pub(crate) fn active_for_path(&self, config: &Config, path: &Path, rule: &RuleMeta) -> bool {
        let Some(rel) = config.relative_path(path) else {
            return false;
        };
        if rule.pack == Pack::Policy {
            return self
                .policies
                .iter()
                .any(|p| p.rule.id == rule.id && p.files.matches(&rel));
        }
        let module = module_path(config.project_root(), &rel);
        self.canonical.iter().any(|api| api.active(&rel, &module))
    }

    pub(crate) fn for_file<'a>(
        &'a self,
        config: &Config,
        path: &Path,
        rules: &RuleSet,
    ) -> Option<Box<FilePolicies<'a>>> {
        let rel = config.relative_path(path)?;
        let policies: Vec<_> = self
            .policies
            .iter()
            .filter(|p| rules.is_enabled(p.rule) && p.files.matches(&rel))
            .collect();
        let canonical = !self.canonical.is_empty() && rules.is_enabled(&canonical_api::RULE);
        if policies.is_empty() && !canonical {
            return None;
        }
        let module = module_path(config.project_root(), &rel);
        let apis: Vec<_> = self
            .canonical
            .iter()
            .filter(|api| canonical && api.active(&rel, &module))
            .collect();
        if policies.is_empty() && apis.is_empty() {
            return None;
        }
        let track_origins = !apis.is_empty()
            || policies.iter().any(|p| {
                matches!(
                    p.kind,
                    Kind::Keyword {
                        callee: Some(_),
                        ..
                    } | Kind::Definitions { base: Some(_), .. }
                )
            });
        Some(Box::new(FilePolicies {
            policies,
            apis,
            module,
            track_origins,
            ..FilePolicies::default()
        }))
    }
}

fn module_path(root: &Path, rel: &Path) -> Vec<String> {
    let Some(top) = rel.iter().next().map(Path::new) else {
        return Vec::new();
    };
    let mut package = top;
    if matches!(top.to_str(), Some("src" | "python"))
        && !root.join(top).join("__init__.py").is_file()
    {
        if let Some(next) = rel.ancestors().find(|p| p.parent() == Some(top)) {
            package = next;
        }
    } else if let Some(pkg) = rel
        .ancestors()
        .skip(1)
        .filter(|p| !p.as_os_str().is_empty())
        .filter(|p| root.join(p).join("__init__.py").is_file())
        .last()
    {
        package = pkg;
    }
    to_module_path(package, rel).unwrap_or_default()
}

#[derive(Default)]
pub(crate) struct FilePolicies<'a> {
    policies: Vec<&'a Policy>,
    apis: Vec<&'a Canonical>,
    module: Vec<String>,
    track_origins: bool,
    mutated: BTreeSet<String>,
    pending: Vec<(&'a Policy, TextRange, Option<String>)>,
    canonical: Vec<(&'a Canonical, TextRange)>,
}

fn qualified(checker: &Checker<'_>, expr: &Expr, module: &[String]) -> Option<String> {
    let head = crate::checker::expr_head_name(expr)?;
    let semantic = checker.semantic();
    let binding = semantic.binding(semantic.resolve_name(head)?);
    let import = binding.as_any_import()?;
    let name = import.qualified_name();
    let root = *name.segments().first()?;
    if !checker.resolves_unambiguously_to_module(expr, root)
        || checker.is_shadowed_by_active_type_param(&head.id, Some(binding.scope))
        || !is_unconditional_in_scope(checker, binding.scope, binding.statement(semantic)?)
    {
        return None;
    }
    if name.is_unresolved_import() {
        let (_, tail) = crate::checker::expr_head_and_attrs(expr)?;
        if name
            .segments()
            .iter()
            .take_while(|&&part| part == ".")
            .count()
            >= module.len()
        {
            return None;
        }
        return Some(from_relative_import(module, name.segments(), &tail)?.to_string());
    }
    Some(semantic.resolve_qualified_name(expr)?.to_string())
}

impl FilePolicies<'_> {
    pub(crate) fn check_stmt(&mut self, checker: &Checker<'_>, stmt: &Stmt) {
        match stmt {
            Stmt::Import(s) => {
                for alias in &s.names {
                    self.import(None, &alias.name, alias.range());
                }
            }
            Stmt::ImportFrom(s) => {
                let Some(module) =
                    resolve_imported_module_path(s.level, s.module.as_deref(), Some(&self.module))
                else {
                    return;
                };
                for alias in &s.names {
                    let symbol = format_import_from_member(0, Some(&module), &alias.name);
                    self.import(Some(&module), &symbol, alias.range());
                }
            }
            Stmt::Assign(s) => self.escape(checker, &s.value),
            Stmt::AnnAssign(s) => {
                if let Some(value) = &s.value {
                    self.escape(checker, value);
                }
            }
            Stmt::FunctionDef(f) => self.definition(checker, &f.name, &[]),
            Stmt::ClassDef(c) => self.definition(checker, &c.name, c.bases()),
            _ => {}
        }
    }

    fn import(&mut self, module: Option<&str>, symbol: &str, range: TextRange) {
        for &policy in &self.policies {
            if let Kind::Imports { imports, allow } = &policy.kind
                && (imports.is_match(symbol) || module.is_some_and(|m| imports.is_match(m)))
                && !allow.is_match(symbol)
                && !module.is_some_and(|m| allow.is_match(m))
            {
                self.pending.push((policy, range, None));
            }
        }
        canonical_api::check(&self.apis, symbol, range, &mut self.canonical);
    }

    fn definition(
        &mut self,
        checker: &Checker<'_>,
        id: &ruff_python_ast::Identifier,
        bases: &[Expr],
    ) {
        for &policy in &self.policies {
            let Kind::Definitions { name, base } = &policy.kind else {
                continue;
            };
            if name.as_ref().is_some_and(|n| !n.is_match(id.as_str())) {
                continue;
            }
            let resolved = if let Some(pattern) = base {
                let Some(matched) = bases
                    .iter()
                    .filter_map(|expr| {
                        let expr = if let Expr::Subscript(s) = expr {
                            &s.value
                        } else {
                            expr
                        };
                        qualified(checker, expr, &self.module)
                    })
                    .find(|q| pattern.is_match(q))
                else {
                    continue;
                };
                Some(matched)
            } else {
                None
            };
            self.pending.push((policy, id.range(), resolved));
        }
    }

    pub(crate) fn check_expr(&mut self, checker: &Checker<'_>, expr: &Expr) {
        match expr {
            Expr::Attribute(attr)
                if attr.ctx != ExprContext::Load || attr.attr.as_str() == "__dict__" =>
            {
                self.escape(checker, &attr.value);
            }
            Expr::Attribute(_) if !self.apis.is_empty() => {
                if let Some(name) = qualified(checker, expr, &self.module) {
                    canonical_api::check(&self.apis, &name, expr.range(), &mut self.canonical);
                }
            }
            Expr::Named(named) => self.escape(checker, &named.value),
            Expr::Call(call) => self.call(checker, call),
            _ => {}
        }
    }

    // A reference handed to other code can be used to replace its attributes,
    // including via an alias of setattr. Do not try to model the callee's effects.
    fn escape(&mut self, checker: &Checker<'_>, value: &Expr) {
        if self.track_origins
            && let Some(name) = qualified(checker, value, &self.module)
        {
            self.mutated.insert(name);
        }
    }

    fn call(&mut self, checker: &Checker<'_>, call: &ExprCall) {
        for arg in &call.arguments.args {
            self.escape(checker, arg);
        }
        for kw in &call.arguments.keywords {
            self.escape(checker, &kw.value);
        }
        for &policy in &self.policies {
            let Kind::Keyword {
                keyword,
                value,
                callee,
            } = &policy.kind
            else {
                continue;
            };
            let resolved = if let Some(pattern) = callee {
                let Some(name) =
                    qualified(checker, &call.func, &self.module).filter(|q| pattern.is_match(q))
                else {
                    continue;
                };
                Some(name)
            } else {
                None
            };
            for kw in &call.arguments.keywords {
                if kw
                    .arg
                    .as_ref()
                    .is_some_and(|id| keyword.is_match(id.as_str()))
                    && value.matches(&kw.value)
                {
                    self.pending.push((policy, kw.range(), resolved.clone()));
                }
            }
        }
    }

    pub(crate) fn finish(self, checker: &mut Checker<'_>) {
        // A later store can precede a deferred function invocation. Reject uncertain
        // origins over the entire file, independent of statement traversal order.
        let stable = |name: &str| {
            !name
                .match_indices('.')
                .any(|(end, _)| self.mutated.contains(&name[..end]))
        };
        for (policy, range, origin) in self.pending {
            if origin.as_deref().is_none_or(stable) {
                checker.report(policy.rule, range, policy.message.as_str());
            }
        }
        for (api, range) in self.canonical {
            if stable(&api.external) {
                checker.report(
                    &canonical_api::RULE,
                    range,
                    format!("Use `{}` instead of `{}`.", api.replacement, api.external),
                );
            }
        }
    }
}
