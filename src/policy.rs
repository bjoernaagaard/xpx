//! Compile project policies once, then evaluate them in the checker's existing AST walk.
use std::collections::BTreeMap;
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
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use serde::Deserialize;

use crate::architecture::Architecture;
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
            let (path, anchored) = normalize_glob_pattern(raw, "paths", "policy", true)?;
            ensure!(
                !path.split('/').any(|part| matches!(part, "" | "." | "..")),
                "empty or relative component in policy glob `{raw}`"
            );
            normalized = if !anchored && !path.contains('/') {
                format!("**/{path}")
            } else {
                path
            };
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
        ensure!(
            files.as_ref().is_none_or(|v| !v.is_empty()),
            "policy files cannot be empty"
        );
        Ok(Self {
            include: files.map(|v| globs(&v, true)).transpose()?,
            exclude: globs(exclude, true)?,
        })
    }

    pub(crate) fn has_include(&self) -> bool {
        self.include.is_some()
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
static REGISTRY: Mutex<FxHashMap<(&str, Severity), &RuleMeta>> =
    Mutex::new(FxHashMap::with_hasher(FxBuildHasher));
const MAX_RULES: usize = 4096;

struct PreparedPolicy {
    id: String,
    severity: Severity,
    message: String,
    files: Files,
    kind: Kind,
}

// All validation precedes this transaction. Keep the lock across both the
// capacity check and insertion so concurrently loaded projects cannot race.
fn register(prepared: Vec<PreparedPolicy>) -> Result<Vec<Policy>> {
    let mut registry = REGISTRY
        .lock()
        .map_err(|_| anyhow::anyhow!("policy registry unavailable"))?;
    let needed = prepared
        .iter()
        .filter(|p| !registry.contains_key(&(p.id.as_str(), p.severity)))
        .count();
    ensure!(
        needed <= MAX_RULES - registry.len(),
        "policy registry full ({MAX_RULES} distinct policy IDs and severities)"
    );
    let mut policies = Vec::with_capacity(prepared.len());
    for p in prepared {
        let key = (p.id.as_str(), p.severity);
        let rule = if let Some(&rule) = registry.get(&key) {
            rule
        } else {
            let full_id: &'static str = format!("policy/{}", p.id).leak();
            let rule: &'static RuleMeta = Box::leak(Box::new(RuleMeta {
                id: full_id,
                name: full_id,
                pack: Pack::Policy,
                severity: p.severity,
                fix_safety: FixSafety::None,
                summary: "Follow the configured project policy.",
            }));
            registry.insert((&full_id["policy/".len()..], p.severity), rule);
            rule
        };
        policies.push(Policy {
            rule,
            message: p.message,
            files: p.files,
            kind: p.kind,
        });
    }
    Ok(policies)
}

#[derive(Debug)]
struct Policy {
    rule: &'static RuleMeta,
    message: String,
    files: Files,
    kind: Kind,
}

impl RawPolicy {
    fn compile(mut self) -> Result<PreparedPolicy> {
        ensure!(
            (1..=128).contains(&self.id.len())
                && self
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
            "invalid policy id `{}`",
            self.id
        );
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
        Ok(PreparedPolicy {
            id: self.id,
            severity: self.severity.map_or(Severity::Warning, |v| v.0),
            message: self.message,
            files: Files::compile(self.files, &self.exclude)?,
            kind,
        })
    }
}

#[derive(Debug)]
pub(crate) struct Policies {
    pub architecture: Option<Architecture>,
    local: Vec<Policy>,
    canonical: Vec<Canonical>,
}

impl Policies {
    pub(crate) fn compile(
        raw: Vec<RawPolicy>,
        apis: BTreeMap<String, toml::Value>,
        architecture: Option<Architecture>,
    ) -> Result<Option<Arc<Self>>> {
        if raw.is_empty() && apis.is_empty() && architecture.is_none() {
            return Ok(None);
        }
        let mut ids = FxHashSet::default();
        for policy in &raw {
            ensure!(
                ids.insert(policy.id.as_str()),
                "duplicate policy `policy/{}`",
                policy.id
            );
        }
        let prepared = raw
            .into_iter()
            .map(RawPolicy::compile)
            .collect::<Result<_>>()?;
        let canonical = apis
            .into_iter()
            .map(|(key, value)| Canonical::compile(key, value))
            .collect::<Result<_>>()?;
        Ok(Some(Arc::new(Self {
            architecture,
            local: register(prepared)?,
            canonical,
        })))
    }

    pub(crate) fn rules(&self) -> impl Iterator<Item = &'static RuleMeta> {
        self.local
            .iter()
            .map(|p| p.rule)
            .chain(self.architecture.iter().flat_map(Architecture::rules))
    }

    pub fn enable_architecture(&self, rules: &mut RuleSet) {
        if self
            .architecture
            .iter()
            .flat_map(Architecture::rules)
            .any(|r| rules.is_enabled(r))
        {
            rules.enable_architecture();
        }
    }

    pub(crate) fn active_for_path(
        &self,
        config: &Config,
        path: &Path,
        rule: &RuleMeta,
        rules: &RuleSet,
    ) -> bool {
        let Some(rel) = config.relative_path(path) else {
            return false;
        };
        if self
            .architecture
            .iter()
            .flat_map(Architecture::rules)
            .any(|r| r.id == rule.id)
        {
            return rules.type_packs().contains(Pack::Policy);
        }
        if rule.pack == Pack::Policy {
            return self
                .local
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
            .local
            .iter()
            .filter(|p| rules.is_enabled(p.rule) && p.files.matches(&rel))
            .collect();
        let canonical = !self.canonical.is_empty() && rules.is_enabled(&canonical_api::RULE);
        let architecture = rules.type_packs().contains(Pack::Policy);
        if policies.is_empty() && !canonical && !architecture {
            return None;
        }
        let module = if policies.is_empty() && !canonical {
            Vec::new()
        } else {
            module_path(config.project_root(), &rel)
        };
        let apis: Vec<_> = self
            .canonical
            .iter()
            .filter(|api| canonical && api.active(&rel, &module))
            .collect();
        if policies.is_empty() && apis.is_empty() && !architecture {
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
            #[cfg(feature = "typed")]
            architecture: self
                .architecture
                .as_ref()
                .filter(|_| architecture)
                .map(crate::types::architecture::ImportGraph::new),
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
    #[cfg(feature = "typed")]
    architecture: Option<crate::types::architecture::ImportGraph<'a>>,
    policies: Vec<&'a Policy>,
    apis: Vec<&'a Canonical>,
    module: Vec<String>,
    track_origins: bool,
    mutated: FxHashSet<String>,
    // A finding with no origin filter is unconditional. Otherwise any stable
    // origin suffices, even if a different matching base escaped.
    pending: Vec<(&'a Policy, TextRange, Vec<String>)>,
    canonical: Vec<canonical_api::Hit<'a>>,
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

// A short-circuit expression can return an operand, unless its result
// is used only for truth testing. Stop at any intervening value consumer.
fn boolean_test(checker: &Checker<'_>, expr: &Expr) -> bool {
    let model = checker.semantic();
    let mut range = expr.range();
    for parent in model.current_expressions().skip(1) {
        match parent {
            Expr::BoolOp(_) => range = parent.range(),
            Expr::UnaryOp(op) => return op.op == UnaryOp::Not,
            Expr::If(branch) => return branch.test.range() == range,
            _ => return false,
        }
    }
    match model.current_statement() {
        Stmt::If(s) => {
            s.test.range() == range
                || s.elif_else_clauses
                    .iter()
                    .any(|c| c.test.as_ref().is_some_and(|test| test.range() == range))
        }
        Stmt::While(s) => s.test.range() == range,
        Stmt::Assert(s) => s.test.range() == range,
        _ => false,
    }
}

impl<'a> FilePolicies<'a> {
    pub(crate) fn check_stmt(&mut self, checker: &Checker<'_>, stmt: &'a Stmt) {
        #[cfg(feature = "typed")]
        if let Some(graph) = &mut self.architecture {
            graph.collect(stmt);
        }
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
            Stmt::Match(s) => self.escape(checker, &s.subject),
            Stmt::Return(s) => {
                if let Some(value) = &s.value {
                    self.escape(checker, value);
                }
            }
            Stmt::FunctionDef(f) => {
                if self.track_origins {
                    for param in &f.parameters {
                        if let Some(default) = param.default() {
                            self.escape(checker, default);
                        }
                    }
                }
                self.definition(checker, &f.name, &[]);
            }
            Stmt::ClassDef(c) => {
                for kw in c.keywords() {
                    self.escape(checker, &kw.value);
                }
                self.definition(checker, &c.name, c.bases());
            }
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
                crate::baseline::capture_policy_target(policy.rule.id, range, symbol);
                self.pending.push((policy, range, Vec::new()));
            }
        }
        for name in module.into_iter().chain([symbol]) {
            canonical_api::check(
                &self.apis,
                name,
                canonical_api::Evidence::Import(range),
                &mut self.canonical,
            );
        }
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
                let matched: Vec<_> = bases
                    .iter()
                    .filter_map(|expr| {
                        let expr = if let Expr::Subscript(s) = expr {
                            &s.value
                        } else {
                            expr
                        };
                        qualified(checker, expr, &self.module)
                    })
                    .filter(|q| pattern.is_match(q))
                    .collect();
                if matched.is_empty() {
                    continue;
                }
                matched
            } else {
                Vec::new()
            };
            self.pending.push((policy, id.range(), resolved));
        }
    }

    pub(crate) fn check_expr(&mut self, checker: &Checker<'_>, expr: &Expr) {
        if self.track_origins
            && matches!(expr, Expr::Name(_) | Expr::Attribute(_))
            && matches!(
                checker.semantic().current_expression_parent(),
                Some(
                    Expr::Tuple(_)
                        | Expr::List(_)
                        | Expr::Set(_)
                        | Expr::Dict(_)
                        | Expr::Starred(_)
                        | Expr::ListComp(_)
                        | Expr::DictComp(_)
                        | Expr::SetComp(_)
                        | Expr::Generator(_)
                        | Expr::Lambda(_)
                        | Expr::Yield(_)
                        | Expr::YieldFrom(_)
                )
            )
        {
            self.escape(checker, expr);
        }
        match expr {
            Expr::Attribute(attr)
                if attr.ctx != ExprContext::Load || attr.attr.as_str() == "__dict__" =>
            {
                self.escape(checker, &attr.value);
            }
            Expr::Attribute(_) if !self.apis.is_empty() => {
                if let Some(name) = qualified(checker, expr, &self.module) {
                    canonical_api::check(
                        &self.apis,
                        &name,
                        canonical_api::Evidence::Access(expr.range()),
                        &mut self.canonical,
                    );
                }
            }
            Expr::BoolOp(op) if self.track_origins && !boolean_test(checker, expr) => {
                for value in &op.values {
                    self.escape(checker, value);
                }
            }
            Expr::If(branch) => {
                self.escape(checker, &branch.body);
                self.escape(checker, &branch.orelse);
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
                    self.pending
                        .push((policy, kw.range(), resolved.as_slice().to_vec()));
                }
            }
        }
    }

    pub(crate) fn finish(mut self, checker: &mut Checker<'_>) -> Vec<canonical_api::Hit<'a>> {
        // A later store can precede a deferred function invocation. Reject uncertain
        // origins over the entire file, independent of statement traversal order.
        let stable = |name: &str| {
            !name
                .match_indices('.')
                .any(|(end, _)| self.mutated.contains(&name[..end]))
        };
        for (policy, range, origins) in self.pending {
            if origins.is_empty() || origins.iter().any(|name| stable(name)) {
                if let (Kind::Keyword { .. }, [callee]) = (&policy.kind, origins.as_slice()) {
                    crate::baseline::capture_policy_target(policy.rule.id, range, callee);
                }
                checker.report(policy.rule, range, policy.message.as_str());
            }
        }
        #[cfg(feature = "typed")]
        if let Some(graph) = self.architecture {
            graph.report(checker);
        }
        self.canonical.retain(|hit| hit.stable(stable));
        self.canonical
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_reloads_leave_registry_untouched() {
        let project = Path::new("/project");
        let raw = "[[policy]]\nid='never-intern'\nkind='ban-imports'\nimports=['a']\nmessage='invalid reload'\n";
        for invalid in [
            format!("{raw}{raw}"),
            format!("{raw}[canonical-apis]\n'bad'='pkg.api.use'"),
            format!("exclude = ['[']\n{raw}"),
            format!(
                "{raw}[[policy]]\nid='bad'\nkind='ban-keyword'\nkeyword='k'\nregex='['\nmessage='bad'"
            ),
        ] {
            assert!(Config::parse_xpx_toml(&invalid, project, None).is_err());
        }
        let mut oversized = raw.to_owned();
        for n in 0..MAX_RULES {
            use std::fmt::Write;
            writeln!(
                oversized,
                "[[policy]]\nid='too-many-{n}'\nkind='ban-imports'\nimports=['a']\nmessage='test'"
            )
            .unwrap();
        }
        let err = Config::parse_xpx_toml(&oversized, project, None).unwrap_err();
        assert!(format!("{err:#}").contains("policy registry full"));
        assert!(
            !REGISTRY
                .lock()
                .unwrap()
                .contains_key(&("never-intern", Severity::Warning))
        );
    }

    #[cfg(unix)]
    #[test]
    fn broken_sibling_does_not_intern_explicit_or_discovered_policies() {
        use std::fs;
        let root = std::env::temp_dir().join(format!("xpx-policy-sibling-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let config = root.join("xpx.toml");
        std::os::unix::fs::symlink("missing.toml", root.join("pyproject.toml")).unwrap();
        for id in ["explicit-sibling", "discovered-sibling"] {
            fs::write(
                &config,
                format!("[[policy]]\nid='{id}'\nkind='ban-imports'\nimports=['a']\nmessage='test'"),
            )
            .unwrap();
            let result = if id == "explicit-sibling" {
                Config::load_file(&config)
            } else {
                Config::discover(std::slice::from_ref(&root))
            };
            assert!(result.unwrap_err().to_string().contains("broken symlink"));
        }
        fs::remove_dir_all(&root).unwrap();
        for id in ["explicit-sibling", "discovered-sibling"] {
            let registered = REGISTRY
                .lock()
                .unwrap()
                .contains_key(&(id, Severity::Warning));
            assert!(!registered, "{id}");
        }
    }
}
