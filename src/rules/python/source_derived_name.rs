use ruff_python_ast::visitor::{Visitor, walk_pattern};
use ruff_python_ast::{
    Comprehension, Expr, ModModule, Parameters, Pattern, Stmt, TypeParam, TypeParams,
};
use ruff_python_semantic::{BindingKind, ScopeId, ScopeKind};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::config::CollectedReferences;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/source-derived-name",
    name: "source-derived-name",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Name declarations and Literal options after their purpose, not source references.",
};

const MESSAGE: &str =
    "Rename the declaration or Literal value to describe its purpose and update its uses.";

/// Lazily initialize project-wide reference collection once per file, reusing the already-parsed
/// module when the checked file itself is under `title-acronym-paths` / `surname-reference-paths`.
pub fn check_module(checker: &mut Checker<'_>, module: &ModModule) {
    if !checker.is_rule_enabled(&RULE)
        || !checker.config().has_source_reference_config()
        || !checker.config().matches_name_path(checker.path())
    {
        return;
    }
    let refs = checker
        .config()
        .collected_references_with_module(checker.path(), module);
    if !refs.is_empty() {
        checker.set_source_references(refs);
    }
}

pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    let Some(refs) = checker.source_references() else {
        return;
    };
    let mut findings = Vec::new();
    let scope_id = checker.semantic().scope_id;

    match stmt {
        Stmt::FunctionDef(func) => {
            check_declaration(refs, func.name.as_str(), func.name.range(), &mut findings);
            if let Some(type_params) = &func.type_params {
                check_type_params(refs, type_params, &mut findings);
            }
            check_parameters(refs, &func.parameters, &mut findings);
        }
        Stmt::ClassDef(cls) => {
            check_declaration(refs, cls.name.as_str(), cls.name.range(), &mut findings);
            if let Some(type_params) = &cls.type_params {
                check_type_params(refs, type_params, &mut findings);
            }
        }
        Stmt::Assign(assign) => {
            for target in &assign.targets {
                check_target(checker, refs, scope_id, target, &mut findings);
            }
        }
        Stmt::AnnAssign(ann) => {
            check_target(checker, refs, scope_id, &ann.target, &mut findings);
        }
        Stmt::For(for_stmt) => {
            check_target(checker, refs, scope_id, &for_stmt.target, &mut findings);
        }
        Stmt::With(with_stmt) => {
            for item in &with_stmt.items {
                if let Some(vars) = &item.optional_vars {
                    check_target(checker, refs, scope_id, vars, &mut findings);
                }
            }
        }
        Stmt::Try(try_stmt) => {
            for handler in &try_stmt.handlers {
                let ruff_python_ast::ExceptHandler::ExceptHandler(h) = handler;
                if let Some(name) = &h.name {
                    check_variable_binding(
                        checker,
                        refs,
                        scope_id,
                        name.as_str(),
                        name.range(),
                        &mut findings,
                    );
                }
            }
        }
        Stmt::TypeAlias(alias) => {
            if let Expr::Name(name) = alias.name.as_ref() {
                check_declaration(refs, name.id.as_str(), name.range(), &mut findings);
            }
            if let Some(type_params) = &alias.type_params {
                check_type_params(refs, type_params, &mut findings);
            }
        }
        Stmt::Match(match_stmt) => {
            for case in &match_stmt.cases {
                check_pattern(checker, refs, scope_id, &case.pattern, &mut findings);
            }
        }
        _ => {}
    }

    for range in findings {
        checker.report(&RULE, range, MESSAGE);
    }
}

pub fn check_expr(checker: &mut Checker<'_>, expr: &Expr) {
    let Some(refs) = checker.source_references() else {
        return;
    };
    let mut findings = Vec::new();

    match expr {
        Expr::Subscript(sub) if is_typing_literal(checker, &sub.value) => {
            check_literal_slice(refs, &sub.slice, &mut findings);
        }
        Expr::Named(named) => {
            let target_scope = enclosing_non_comprehension_scope(checker);
            check_target(checker, refs, target_scope, &named.target, &mut findings);
        }
        Expr::Lambda(lambda) => {
            if let Some(params) = &lambda.parameters {
                check_parameters(refs, params, &mut findings);
            }
        }
        Expr::ListComp(comp) => {
            check_comprehension_targets(
                checker,
                refs,
                comp.range(),
                &comp.generators,
                &mut findings,
            );
        }
        Expr::SetComp(comp) => {
            check_comprehension_targets(
                checker,
                refs,
                comp.range(),
                &comp.generators,
                &mut findings,
            );
        }
        Expr::DictComp(comp) => {
            check_comprehension_targets(
                checker,
                refs,
                comp.range(),
                &comp.generators,
                &mut findings,
            );
        }
        Expr::Generator(comp) => {
            check_comprehension_targets(
                checker,
                refs,
                comp.range(),
                &comp.generators,
                &mut findings,
            );
        }
        _ => {}
    }

    for range in findings {
        checker.report(&RULE, range, MESSAGE);
    }
}

fn check_comprehension_targets(
    checker: &Checker<'_>,
    refs: &CollectedReferences,
    comp_range: TextRange,
    generators: &[Comprehension],
    findings: &mut Vec<TextRange>,
) {
    let scope_id = checker
        .scope_id_for_range(comp_range)
        .unwrap_or(checker.semantic().scope_id);
    for comp in generators {
        check_target(checker, refs, scope_id, &comp.target, findings);
    }
}

fn check_declaration(
    refs: &CollectedReferences,
    name: &str,
    range: TextRange,
    findings: &mut Vec<TextRange>,
) {
    if refs.matches_name(name) {
        findings.push(range);
    }
}

fn check_variable_binding(
    checker: &Checker<'_>,
    refs: &CollectedReferences,
    scope_id: ScopeId,
    name: &str,
    range: TextRange,
    findings: &mut Vec<TextRange>,
) {
    if !refs.matches_name(name) {
        return;
    }
    if is_first_variable_declaration(checker, scope_id, name, range) {
        findings.push(range);
    }
}

fn is_first_variable_declaration(
    checker: &Checker<'_>,
    scope_id: ScopeId,
    name: &str,
    range: TextRange,
) -> bool {
    let semantic = checker.semantic();
    let scope = &semantic.scopes[scope_id];
    let mut earliest: Option<TextRange> = None;
    for bid in scope.get_all(name) {
        let binding = semantic.binding(bid);
        match binding.kind {
            // Rebinding an already-declared outer variable via `global`/`nonlocal`.
            BindingKind::Global(Some(_)) | BindingKind::Nonlocal(_, _) => return false,
            BindingKind::Global(None)
            | BindingKind::Deletion
            | BindingKind::UnboundException(_)
            | BindingKind::Builtin => {}
            _ => {
                // `Scope::get_all` iterates newest-to-oldest, so the last matching binding is earliest.
                earliest = Some(binding.range());
            }
        }
    }
    earliest == Some(range)
}

fn enclosing_non_comprehension_scope(checker: &Checker<'_>) -> ScopeId {
    let semantic = checker.semantic();
    for scope_id in semantic.scopes.ancestor_ids(semantic.scope_id) {
        if !matches!(semantic.scopes[scope_id].kind, ScopeKind::Generator { .. }) {
            return scope_id;
        }
    }
    ScopeId::global()
}

fn check_target(
    checker: &Checker<'_>,
    refs: &CollectedReferences,
    scope_id: ScopeId,
    target: &Expr,
    findings: &mut Vec<TextRange>,
) {
    match target {
        Expr::Name(name) => {
            check_variable_binding(
                checker,
                refs,
                scope_id,
                name.id.as_str(),
                name.range(),
                findings,
            );
        }
        Expr::Tuple(tuple) => {
            for elt in &tuple.elts {
                check_target(checker, refs, scope_id, elt, findings);
            }
        }
        Expr::List(list) => {
            for elt in &list.elts {
                check_target(checker, refs, scope_id, elt, findings);
            }
        }
        Expr::Starred(starred) => {
            check_target(checker, refs, scope_id, &starred.value, findings);
        }
        _ => {}
    }
}

struct PatternBindingCollector<'a, 'b> {
    checker: &'b Checker<'a>,
    refs: &'b CollectedReferences,
    scope_id: ScopeId,
    findings: &'b mut Vec<TextRange>,
}

impl<'a> Visitor<'a> for PatternBindingCollector<'a, '_> {
    fn visit_pattern(&mut self, pattern: &'a Pattern) {
        match pattern {
            Pattern::MatchAs(p) => {
                if let Some(name) = &p.name {
                    check_variable_binding(
                        self.checker,
                        self.refs,
                        self.scope_id,
                        name.as_str(),
                        name.range(),
                        self.findings,
                    );
                }
            }
            Pattern::MatchStar(p) => {
                if let Some(name) = &p.name {
                    check_variable_binding(
                        self.checker,
                        self.refs,
                        self.scope_id,
                        name.as_str(),
                        name.range(),
                        self.findings,
                    );
                }
            }
            Pattern::MatchMapping(p) => {
                if let Some(rest) = p.rest() {
                    check_variable_binding(
                        self.checker,
                        self.refs,
                        self.scope_id,
                        rest.as_str(),
                        rest.range(),
                        self.findings,
                    );
                }
            }
            _ => {}
        }
        walk_pattern(self, pattern);
    }
}

fn check_pattern<'a>(
    checker: &Checker<'a>,
    refs: &CollectedReferences,
    scope_id: ScopeId,
    pattern: &'a Pattern,
    findings: &mut Vec<TextRange>,
) {
    let mut collector = PatternBindingCollector {
        checker,
        refs,
        scope_id,
        findings,
    };
    collector.visit_pattern(pattern);
}

fn check_parameters(
    refs: &CollectedReferences,
    params: &Parameters,
    findings: &mut Vec<TextRange>,
) {
    for param in params {
        check_declaration(refs, param.name().as_str(), param.name().range(), findings);
    }
}

fn check_type_params(
    refs: &CollectedReferences,
    type_params: &TypeParams,
    findings: &mut Vec<TextRange>,
) {
    for param in &type_params.type_params {
        let ident = match param {
            TypeParam::TypeVar(tv) => &tv.name,
            TypeParam::TypeVarTuple(tvt) => &tvt.name,
            TypeParam::ParamSpec(ps) => &ps.name,
        };
        check_declaration(refs, ident.as_str(), ident.range(), findings);
    }
}

fn check_literal_slice(refs: &CollectedReferences, expr: &Expr, findings: &mut Vec<TextRange>) {
    match expr {
        Expr::StringLiteral(lit) => {
            if refs.matches_name(lit.value.to_str()) {
                findings.push(lit.range());
            }
        }
        Expr::Tuple(tuple) => {
            for elt in &tuple.elts {
                // Nested `Literal[...]` expressions are visited separately by `Checker`'s walk.
                if let Expr::StringLiteral(lit) = elt
                    && refs.matches_name(lit.value.to_str())
                {
                    findings.push(lit.range());
                }
            }
        }
        _ => {}
    }
}

fn has_future_annotations(checker: &Checker<'_>) -> bool {
    if checker
        .path()
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pyi"))
    {
        return true;
    }
    let mut stmts = checker.module_body().iter();
    if let Some(Stmt::Expr(expr_stmt)) = stmts.clone().next()
        && expr_stmt.value.is_string_literal_expr()
    {
        stmts.next();
    }
    for stmt in stmts {
        let Stmt::ImportFrom(import_from) = stmt else {
            break;
        };
        if import_from.level != 0 || import_from.module.as_deref() != Some("__future__") {
            break;
        }
        if import_from
            .names
            .iter()
            .any(|alias| alias.name.as_str() == "annotations")
        {
            return true;
        }
    }
    false
}

fn is_typing_literal(checker: &Checker<'_>, expr: &Expr) -> bool {
    const TYPING_ROOTS: &[&str] = &["typing", "typing_extensions", "_typeshed"];
    if checker.semantic().match_typing_expr(expr, "Literal") {
        return checker.resolves_unambiguously_to_any_module(expr, TYPING_ROOTS)
            && (!has_future_annotations(checker)
                || checker.symbol_resolves_unambiguously_to_any_module(expr, TYPING_ROOTS));
    }
    if checker
        .semantic()
        .current_scopes()
        .any(ruff_python_semantic::Scope::uses_star_imports)
    {
        return false;
    }
    match expr {
        Expr::Name(name) if name.id == "Literal" => {
            checker.semantic().resolve_name(name).is_none()
                && checker
                    .semantic()
                    .lookup_symbol(name.id.as_str())
                    .binding_id()
                    .is_none()
        }
        Expr::Attribute(attr) if attr.attr.as_str() == "Literal" => {
            matches!(
                attr.value.as_ref(),
                Expr::Name(n)
                    if matches!(n.id.as_str(), "typing" | "typing_extensions")
                        && checker.semantic().resolve_name(n).is_none()
                        && checker
                            .semantic()
                            .lookup_symbol(n.id.as_str())
                            .binding_id()
                            .is_none()
            )
        }
        _ => false,
    }
}
