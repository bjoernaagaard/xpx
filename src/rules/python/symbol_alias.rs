use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::map_subscript;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{
    Expr, Stmt, StmtAnnAssign, StmtAssign, StmtClassDef, StmtFunctionDef, StmtTypeAlias,
};
use ruff_python_semantic::{ScopeId, ScopeKind, SemanticModel};
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/symbol-alias",
    name: "symbol-alias",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid aliasing classes, functions, types, or public attributes under second names.",
};

pub fn check(checker: &mut Checker<'_>, stmt: &Stmt) {
    match stmt {
        Stmt::Assign(assign) => check_assign(checker, stmt, assign),
        Stmt::AnnAssign(ann) => check_type_alias_ann(checker, stmt, ann),
        Stmt::TypeAlias(alias) => check_pep695_type_alias(checker, stmt, alias),
        Stmt::ClassDef(cls) => check_empty_subclass(checker, stmt, cls),
        Stmt::FunctionDef(func) => check_property_alias(checker, func),
        _ => {}
    }
}

fn check_assign(checker: &mut Checker<'_>, stmt: &Stmt, assign: &StmtAssign) {
    let parent = checker.semantic().current_statement_parent();
    let is_module_level = parent.is_none();
    let is_class_level = matches!(parent, Some(Stmt::ClassDef(_)));
    if !is_module_level && !is_class_level {
        return;
    }
    let [Expr::Name(left)] = assign.targets.as_slice() else {
        return;
    };
    let Expr::Name(right) = assign.value.as_ref() else {
        return;
    };
    let left_name = left.id.as_str();
    let right_name = right.id.as_str();
    if is_discard_or_dunder(left_name)
        || (is_upper_constant(left_name) && is_upper_constant(right_name))
    {
        return;
    }
    if is_module_level && bound_to_non_name_earlier_in_module(checker, right_name, stmt.start()) {
        return;
    }

    let message = format!(
        "{left_name} aliases {right_name} under a second name. Use {right_name} directly, update callers, and delete this alias."
    );
    let fix = is_module_level
        .then(|| inline_alias_fix(checker, stmt, left_name, left.range(), right_name))
        .flatten();
    checker.report_full(&RULE, RULE.severity, stmt.range(), message, fix);
}

fn check_pep695_type_alias(checker: &mut Checker<'_>, stmt: &Stmt, alias: &StmtTypeAlias) {
    let Expr::Name(right) = alias.value.as_ref() else {
        return;
    };
    let right_name = right.id.as_str();
    let message = format!(
        "This type alias renames {right_name} without composing a compound type. Use {right_name} directly, or wrap it in typing.NewType if it is a distinct domain type."
    );
    let fix = if alias.type_params.is_none()
        && let Expr::Name(left) = alias.name.as_ref()
    {
        inline_alias_fix(checker, stmt, left.id.as_str(), left.range(), right_name)
    } else {
        None
    };
    checker.report_full(&RULE, RULE.severity, stmt.range(), message, fix);
}

fn check_type_alias_ann(checker: &mut Checker<'_>, stmt: &Stmt, ann: &StmtAnnAssign) {
    if checker.semantic().current_statement_parent().is_some() {
        return;
    }
    let Expr::Name(left) = ann.target.as_ref() else {
        return;
    };
    let left_name = left.id.as_str();
    if is_discard_or_dunder(left_name) || !is_type_alias_annotation(&ann.annotation) {
        return;
    }
    let Some(rhs) = ann.value.as_deref() else {
        return;
    };
    if !matches!(rhs, Expr::Name(_) | Expr::Attribute(_)) {
        return;
    }
    let right_src = checker.slice(rhs);
    let message = format!(
        "{left_name} aliases {right_src} via TypeAlias without composing a compound type. Use {right_src} directly, or wrap it in typing.NewType if it is a distinct domain type."
    );
    checker.report(&RULE, stmt.range(), message);
}

fn check_empty_subclass(checker: &mut Checker<'_>, stmt: &Stmt, cls: &StmtClassDef) {
    if !cls.decorator_list.is_empty() || has_exempt_class_suffix(cls.name.as_str()) {
        return;
    }
    let Some(args) = cls.arguments.as_deref() else {
        return;
    };
    if !args.keywords.is_empty() || args.args.len() != 1 || !is_empty_class_body(&cls.body) {
        return;
    }
    let name = cls.name.as_str();
    match &args.args[0] {
        Expr::Name(base) => {
            let base_name = base.id.as_str();
            if is_exempt_base(base_name) {
                return;
            }
            let message = format!(
                "{name} subclasses {base_name} with an empty body, creating a class alias without behavior. Use {base_name} directly, and delete {name}."
            );
            let fix = inline_alias_fix(checker, stmt, name, cls.name.range(), base_name);
            checker.report_full(&RULE, RULE.severity, stmt.range(), message, fix);
        }
        Expr::Attribute(base_attr) => {
            if is_exempt_base(base_attr.attr.as_str()) {
                return;
            }
            let base_src = checker.slice(base_attr);
            let message = format!(
                "{name} subclasses {base_src} with an empty body, creating a class alias without behavior. Use {base_src} directly, and delete {name}."
            );
            checker.report(&RULE, stmt.range(), message);
        }
        _ => {}
    }
}

fn check_property_alias(checker: &mut Checker<'_>, func: &StmtFunctionDef) {
    let Some(Stmt::ClassDef(owner)) = checker.semantic().current_statement_parent() else {
        return;
    };
    let [dec] = func.decorator_list.as_slice() else {
        return;
    };
    if !matches!(&dec.expression, Expr::Name(n) if n.id == "property") {
        return;
    }
    let mut returned_attr: Option<&str> = None;
    for stmt in &func.body {
        match stmt {
            Stmt::Expr(expr_stmt) if expr_stmt.value.is_string_literal_expr() => {}
            Stmt::Return(ret) => {
                if returned_attr.is_some() {
                    return;
                }
                let Some(Expr::Attribute(attr)) = ret.value.as_deref() else {
                    return;
                };
                if !matches!(attr.value.as_ref(), Expr::Name(n) if n.id == "self")
                    || attr.attr.as_str().starts_with('_')
                {
                    return;
                }
                returned_attr = Some(attr.attr.as_str());
            }
            _ => return,
        }
    }
    let Some(attr_name) = returned_attr else {
        return;
    };
    if is_redefined_in_hierarchy(checker, owner, func.name.as_str()) {
        return;
    }
    let message = format!(
        "This property only aliases self.{attr_name} under a second name. Read self.{attr_name} directly, and delete this property unless a class in another file overrides it."
    );
    checker.report(&RULE, func.range(), message);
}

/// Another class in the same inheritance chain defines `name`, so callers rely on dispatch.
fn is_redefined_in_hierarchy(checker: &Checker<'_>, owner: &StmtClassDef, name: &str) -> bool {
    let semantic = checker.semantic();
    let Some(owner) = checker.scope_id_for_range(owner.range()) else {
        return false;
    };
    let ancestors = class_ancestors(semantic, owner);
    semantic.scopes.iter_enumerated().any(|(id, scope)| {
        id != owner
            && scope.kind.is_class()
            && scope.has(name)
            && (ancestors.contains(&id) || class_ancestors(semantic, id).contains(&owner))
    })
}

/// The classes in this file that `class` inherits from. Each base resolves where it is written,
/// unlike in `ruff_python_semantic::analyze::class`, which looks names up from the current scope.
fn class_ancestors(semantic: &SemanticModel<'_>, class: ScopeId) -> Vec<ScopeId> {
    let mut ancestors = Vec::new();
    let mut unvisited = vec![class];
    while let Some(id) = unvisited.pop() {
        let ScopeKind::Class(class_def) = semantic.scopes[id].kind else {
            continue;
        };
        for base in class_def.bases() {
            if let Some(base) = resolve_local_class(semantic, map_subscript(base))
                && base != class
                && !ancestors.contains(&base)
            {
                ancestors.push(base);
                unvisited.push(base);
            }
        }
    }
    ancestors
}

fn resolve_local_class(semantic: &SemanticModel<'_>, expr: &Expr) -> Option<ScopeId> {
    match expr {
        Expr::Name(name) => {
            let binding = semantic.resolve_name(name)?;
            semantic
                .binding(binding)
                .kind
                .as_class_definition()
                .copied()
        }
        Expr::Attribute(attr) => {
            let parent = resolve_local_class(semantic, &attr.value)?;
            let binding = semantic.scopes[parent].get(attr.attr.as_str())?;
            semantic
                .binding(binding)
                .kind
                .as_class_definition()
                .copied()
        }
        _ => None,
    }
}

fn is_discard_or_dunder(name: &str) -> bool {
    name == "_" || (name.len() >= 4 && name.starts_with("__") && name.ends_with("__"))
}

fn is_upper_constant(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_uppercase()
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn bound_to_non_name_earlier_in_module(
    checker: &Checker<'_>,
    name: &str,
    before: ruff_text_size::TextSize,
) -> bool {
    for stmt in checker.module_body() {
        if stmt.start() >= before {
            break;
        }
        match stmt {
            Stmt::Assign(assign)
                if assign
                    .targets
                    .iter()
                    .any(|t| matches!(t, Expr::Name(n) if n.id.as_str() == name))
                    && !assign.value.is_name_expr() =>
            {
                return true;
            }
            Stmt::AnnAssign(ann)
                if matches!(ann.target.as_ref(), Expr::Name(n) if n.id.as_str() == name)
                    && ann.value.as_deref().is_some_and(|v| !v.is_name_expr()) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn is_type_alias_annotation(expr: &Expr) -> bool {
    match expr {
        Expr::Name(name) => name.id == "TypeAlias",
        Expr::Attribute(attr) => {
            attr.attr.as_str() == "TypeAlias"
                && matches!(
                    attr.value.as_ref(),
                    Expr::Name(n) if matches!(n.id.as_str(), "typing" | "typing_extensions" | "t")
                )
        }
        _ => false,
    }
}

fn has_exempt_class_suffix(name: &str) -> bool {
    name.ends_with("Error")
        || name.ends_with("Exception")
        || name.ends_with("Warning")
        || name.ends_with("Protocol")
        || name.ends_with("ABC")
        || name.ends_with("Mixin")
}

fn is_exempt_base(name: &str) -> bool {
    matches!(
        name,
        "Exception"
            | "BaseException"
            | "Warning"
            | "Protocol"
            | "ABC"
            | "BaseModel"
            | "TypedDict"
            | "Enum"
            | "IntEnum"
            | "StrEnum"
            | "Flag"
            | "IntFlag"
    ) || has_exempt_class_suffix(name)
}

fn is_empty_class_body(body: &[Stmt]) -> bool {
    body.iter().all(|stmt| match stmt {
        Stmt::Pass(_) => true,
        Stmt::Expr(expr_stmt) => {
            expr_stmt.value.is_ellipsis_literal_expr() || expr_stmt.value.is_string_literal_expr()
        }
        _ => false,
    })
}

fn inline_alias_fix(
    checker: &Checker<'_>,
    stmt: &Stmt,
    alias_name: &str,
    alias_range: TextRange,
    target_name: &str,
) -> Option<Fix> {
    let sem = checker.semantic();
    if !matches!(
        sem.current_scope().kind,
        ScopeKind::Module | ScopeKind::Function(_)
    ) {
        return None;
    }
    if checker.indexer().comment_ranges().intersects(stmt.range()) {
        return None;
    }
    // Do not delete the sole statement in a suite (would break indentation/syntax).
    let suite = super::current_suite(checker)?;
    if suite.len() <= 1 {
        return None;
    }

    let scope = sem.current_scope();
    let binding_id = scope.get(alias_name)?;
    let binding = sem.binding(binding_id);
    if binding.range() != alias_range
        || scope.get_all(alias_name).count() != 1
        || sem.rebinding_scopes(binding_id).is_some()
    {
        return None;
    }

    // Refuse if the alias name appears in a string literal (e.g. `__all__` or string annotation)
    // or if an f-string/t-string might interpolate it.
    for token in checker.tokens() {
        if token.kind() == TokenKind::String && checker.slice(token).contains(alias_name) {
            return None;
        }
    }

    let source = checker.source();
    let line_start = source.line_start(stmt.start());
    let line_end = source.line_end(stmt.end());
    let full_end = source.full_line_end(stmt.end());
    let before = &source[usize::from(line_start)..usize::from(stmt.start())];
    let after = &source[usize::from(stmt.end())..usize::from(line_end)];
    if !before.bytes().all(|b| matches!(b, b' ' | b'\t'))
        || !(after.bytes().all(|b| matches!(b, b' ' | b'\t'))
            || after.trim_start().starts_with('#'))
    {
        return None;
    }

    let target_binding = sem.lookup_symbol(target_name).binding_id()?;
    let target_info = sem.binding(target_binding);
    if sem.scopes[target_info.scope].get_all(target_name).count() != 1
        || sem.rebinding_scopes(target_binding).is_some()
        || (target_info.scope != binding.scope && scope.get_all(target_name).count() > 0)
    {
        return None;
    }

    let mut ref_edits = Vec::new();
    for ref_id in binding.references() {
        let reference = sem.reference(ref_id);
        let ref_scope = reference.scope_id();
        // Ensure `target_name` resolves to the exact same canonical binding in the reference's scope.
        let resolved_in_ref_scope = sem
            .lookup_symbol_in_scope(target_name, ref_scope, false)
            .binding_id();
        if resolved_in_ref_scope != Some(target_binding) {
            return None;
        }
        ref_edits.push(Edit::range_replacement(
            target_name.to_owned(),
            reference.range(),
        ));
    }

    let delete_stmt = Edit::range_deletion(TextRange::new(line_start, full_end));
    Some(Fix::unsafe_edits(delete_stmt, ref_edits))
}
