use ruff_python_ast::{
    Comprehension, Expr, ModModule, Parameters, Pattern, PythonVersion, Stmt, TypeParam, TypeParams,
};
use ruff_python_semantic::{ScopeId, ScopeKind, SemanticModelFlags};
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

/// Lazily initialize project-wide reference collection once per file without mutating the shared
/// on-disk cache with in-memory buffers, reusing the already-parsed module AST.
pub fn check_module(checker: &mut Checker<'_>, module: &ModModule) {
    if !checker.is_rule_enabled(&RULE)
        || !checker.config().has_source_reference_config()
        || !checker.config().matches_name_path(checker.path())
    {
        return;
    }
    let refs =
        checker
            .config()
            .collected_references_for_module(checker.path(), checker.source(), module);
    if !refs.is_empty() {
        checker.set_source_references(refs);
    }
}

pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if checker.source_references().is_none() {
        return;
    }
    let mut findings = Vec::new();
    let scope_id = checker.semantic().scope_id;

    match stmt {
        Stmt::FunctionDef(func) => {
            if let Some(refs) = checker.source_references() {
                check_declaration(refs, func.name.as_str(), func.name.range(), &mut findings);
                if let Some(type_params) = &func.type_params {
                    check_type_params(refs, type_params, &mut findings);
                }
                check_parameters(refs, &func.parameters, &mut findings);
            }
        }
        Stmt::ClassDef(cls) => {
            if let Some(refs) = checker.source_references() {
                check_declaration(refs, cls.name.as_str(), cls.name.range(), &mut findings);
                if let Some(type_params) = &cls.type_params {
                    check_type_params(refs, type_params, &mut findings);
                }
            }
        }
        Stmt::Assign(assign) => {
            for target in &assign.targets {
                check_target(checker, scope_id, target, &mut findings);
            }
        }
        Stmt::AnnAssign(ann) => {
            check_target(checker, scope_id, &ann.target, &mut findings);
        }
        Stmt::For(for_stmt) => {
            check_target(checker, scope_id, &for_stmt.target, &mut findings);
        }
        Stmt::With(with_stmt) => {
            for item in &with_stmt.items {
                if let Some(vars) = &item.optional_vars {
                    check_target(checker, scope_id, vars, &mut findings);
                }
            }
        }
        Stmt::Try(try_stmt) => {
            for handler in &try_stmt.handlers {
                let ruff_python_ast::ExceptHandler::ExceptHandler(h) = handler;
                if let Some(name) = &h.name {
                    check_variable_binding(
                        checker,
                        scope_id,
                        name.as_str(),
                        name.range(),
                        &mut findings,
                    );
                }
            }
        }
        Stmt::TypeAlias(alias) => {
            if let Some(refs) = checker.source_references() {
                if let Expr::Name(name) = alias.name.as_ref() {
                    check_declaration(refs, name.id.as_str(), name.range(), &mut findings);
                }
                if let Some(type_params) = &alias.type_params {
                    check_type_params(refs, type_params, &mut findings);
                }
            }
        }
        _ => {}
    }

    for range in findings {
        checker.report(&RULE, range, MESSAGE);
    }
}

pub fn check_pattern<'a>(checker: &mut Checker<'a>, pattern: &'a Pattern) {
    if checker.source_references().is_none() {
        return;
    }
    let scope_id = checker.semantic().scope_id;
    let mut findings = Vec::new();
    match pattern {
        Pattern::MatchAs(p) => {
            if let Some(name) = &p.name {
                check_variable_binding(
                    checker,
                    scope_id,
                    name.as_str(),
                    name.range(),
                    &mut findings,
                );
            }
        }
        Pattern::MatchStar(p) => {
            if let Some(name) = &p.name {
                check_variable_binding(
                    checker,
                    scope_id,
                    name.as_str(),
                    name.range(),
                    &mut findings,
                );
            }
        }
        Pattern::MatchMapping(p) => {
            if let Some(rest) = p.rest() {
                check_variable_binding(
                    checker,
                    scope_id,
                    rest.as_str(),
                    rest.range(),
                    &mut findings,
                );
            }
        }
        _ => {}
    }
    for range in findings {
        checker.report(&RULE, range, MESSAGE);
    }
}

pub fn check_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    if checker.source_references().is_none() {
        return;
    }
    let mut findings = Vec::new();

    match expr {
        Expr::Subscript(sub) if is_typing_literal(checker, &sub.value) => {
            if let Some(refs) = checker.source_references() {
                check_literal_slice(refs, &sub.slice, &mut findings);
            }
        }
        Expr::Named(named) => {
            let target_scope = enclosing_non_comprehension_scope(checker);
            check_target(checker, target_scope, &named.target, &mut findings);
        }
        Expr::Lambda(lambda) => {
            if let Some(params) = &lambda.parameters
                && let Some(refs) = checker.source_references()
            {
                check_parameters(refs, params, &mut findings);
            }
        }
        Expr::ListComp(comp) => {
            check_comprehension_targets(checker, comp.range(), &comp.generators, &mut findings);
        }
        Expr::SetComp(comp) => {
            check_comprehension_targets(checker, comp.range(), &comp.generators, &mut findings);
        }
        Expr::DictComp(comp) => {
            check_comprehension_targets(checker, comp.range(), &comp.generators, &mut findings);
        }
        Expr::Generator(comp) => {
            check_comprehension_targets(checker, comp.range(), &comp.generators, &mut findings);
        }
        _ => {}
    }

    for range in findings {
        checker.report(&RULE, range, MESSAGE);
    }
}

fn check_comprehension_targets<'a>(
    checker: &mut Checker<'a>,
    comp_range: TextRange,
    generators: &'a [Comprehension],
    findings: &mut Vec<TextRange>,
) {
    let scope_id = checker
        .scope_id_for_range(comp_range)
        .unwrap_or(checker.semantic().scope_id);
    for comp in generators {
        check_target(checker, scope_id, &comp.target, findings);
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

fn check_variable_binding<'a>(
    checker: &mut Checker<'a>,
    scope_id: ScopeId,
    name: &'a str,
    range: TextRange,
    findings: &mut Vec<TextRange>,
) {
    if !checker
        .source_references()
        .is_some_and(|refs| refs.matches_name(name))
    {
        return;
    }
    if checker.first_variable_declaration_range(scope_id, name) == Some(range) {
        findings.push(range);
    }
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

fn check_target<'a>(
    checker: &mut Checker<'a>,
    scope_id: ScopeId,
    target: &'a Expr,
    findings: &mut Vec<TextRange>,
) {
    match target {
        Expr::Name(name) => {
            check_variable_binding(checker, scope_id, name.id.as_str(), name.range(), findings);
        }
        Expr::Tuple(tuple) => {
            for elt in &tuple.elts {
                check_target(checker, scope_id, elt, findings);
            }
        }
        Expr::List(list) => {
            for elt in &list.elts {
                check_target(checker, scope_id, elt, findings);
            }
        }
        Expr::Starred(starred) => {
            check_target(checker, scope_id, &starred.value, findings);
        }
        _ => {}
    }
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

fn head_name_str(mut expr: &Expr) -> Option<&str> {
    while let Expr::Attribute(attr) = expr {
        expr = &attr.value;
    }
    match expr {
        Expr::Name(name) => Some(name.id.as_str()),
        _ => None,
    }
}

fn is_typing_literal(checker: &Checker<'_>, expr: &Expr) -> bool {
    const TYPING_ROOTS: &[&str] = &["typing", "typing_extensions", "_typeshed"];
    let Some(head_name) = head_name_str(expr) else {
        return false;
    };

    let semantic = checker.semantic();
    let in_annotation = semantic.in_annotation();
    let in_deferred_alias = semantic.in_deferred_type_alias_value();
    let is_future_function_annotation = checker.in_function_signature()
        && in_annotation
        && !in_deferred_alias
        && semantic
            .flags
            .contains(SemanticModelFlags::FUTURE_ANNOTATIONS);

    let deferred_annotations = semantic.future_annotations_or_stub()
        || checker
            .config()
            .python_version()
            .is_some_and(|v| v >= PythonVersion::PY314);
    let is_deferred_typing_expr = in_deferred_alias || (in_annotation && deferred_annotations);

    if is_deferred_typing_expr {
        if let Some(resolved) = checker.resolve_deferred_member_in_modules(
            expr,
            TYPING_ROOTS,
            "Literal",
            is_future_function_annotation,
        ) {
            return resolved;
        }
    } else if semantic.match_typing_expr(expr, "Literal") {
        let eager_scope = checker.eager_head_binding_scope(expr);
        if checker.is_shadowed_by_active_type_param(head_name, eager_scope) {
            return false;
        }
        return checker.resolves_unambiguously_to_any_module(expr, TYPING_ROOTS);
    }

    if checker.is_shadowed_by_active_type_param(head_name, None)
        || semantic
            .current_scopes()
            .any(ruff_python_semantic::Scope::uses_star_imports)
    {
        return false;
    }
    match expr {
        Expr::Name(name) if name.id == "Literal" => {
            semantic.resolve_name(name).is_none()
                && semantic
                    .lookup_symbol(name.id.as_str())
                    .binding_id()
                    .is_none()
        }
        Expr::Attribute(attr) if attr.attr.as_str() == "Literal" => {
            matches!(
                attr.value.as_ref(),
                Expr::Name(n)
                    if matches!(n.id.as_str(), "typing" | "typing_extensions")
                        && semantic.resolve_name(n).is_none()
                        && semantic.lookup_symbol(n.id.as_str()).binding_id().is_none()
            )
        }
        _ => false,
    }
}
