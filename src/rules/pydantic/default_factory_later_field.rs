use ruff_python_ast::{Expr, ExprCall, ExprStringLiteral, Stmt, StmtAnnAssign, StmtClassDef};
use ruff_python_semantic::ScopeKind;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::is_unconditional_in_scope;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{is_name, is_unshadowed_builtin, keyword_value, unique_eager_binding};

pub static RULE: RuleMeta = RuleMeta {
    id: "pydantic/default-factory-later-field",
    name: "default-factory-later-field",
    pack: Pack::Pydantic,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Pydantic default factories can only read fields validated earlier.",
};

pub fn check(checker: &mut Checker<'_>, field: &StmtAnnAssign) {
    let Some(Expr::Call(call)) = field.value.as_deref() else {
        return;
    };
    let Some(key) = factory_key(call) else {
        return;
    };
    let sem = checker.semantic();
    let (ScopeKind::Class(class), Some(Stmt::ClassDef(parent))) =
        (&sem.current_scope().kind, sem.current_statement_parent())
    else {
        return;
    };
    let Expr::Name(target) = field.target.as_ref() else {
        return;
    };
    let Some(later) = scalar_field(checker, class, key.value.to_str()) else {
        return;
    };
    if class.range() != parent.range()
        || later.start() <= field.start()
        || later.value.is_some()
        || scalar_field(checker, class, &target.id).is_none()
        || !is_direct_model(checker, class)
        || !is_pydantic_import(checker, &call.func, "fields", "Field")
    {
        return;
    }
    checker.report(
        &RULE,
        key.range(),
        "This default factory reads a later field. Validated data contains only earlier fields; declare the dependency first or change the factory.",
    );
}

fn factory_key(call: &ExprCall) -> Option<&ExprStringLiteral> {
    if call.arguments.len() != 1 {
        return None;
    }
    let lambda = keyword_value(call, "default_factory")?.as_lambda_expr()?;
    let params = lambda.parameters.as_deref()?;
    let param = params.posonlyargs.first().or_else(|| params.args.first())?;
    let subscript = lambda.body.as_subscript_expr()?;
    if params.len() != 1 || param.default.is_some() || !is_name(&subscript.value, param.name()) {
        return None;
    }
    subscript.slice.as_string_literal_expr()
}

fn scalar_field<'a>(
    checker: &Checker<'a>,
    class: &StmtClassDef,
    name: &str,
) -> Option<&'a StmtAnnAssign> {
    if name.starts_with('_') || name == "model_config" {
        return None;
    }
    let sem = checker.semantic();
    let mut bindings = sem.current_scope().get_all(name);
    let binding = sem.binding(bindings.next()?);
    if bindings.next().is_some() || sem.parent_statement(binding.source?)?.range() != class.range()
    {
        return None;
    }
    let field = binding.statement(sem)?.as_ann_assign_stmt()?;
    let scalar @ ("str" | "int" | "float" | "bool" | "bytes") =
        sem.resolve_builtin_symbol(&field.annotation)?
    else {
        return None;
    };
    if !field.simple || !is_name(&field.target, name) {
        return None;
    }
    if is_name(&field.annotation, scalar) && is_unshadowed_builtin(checker, scalar) {
        return sem.current_scope().get(scalar).is_none().then_some(field);
    }
    let import = sem.binding(super::explicit_builtin_binding(checker, &field.annotation)?);
    is_unconditional_in_scope(checker, import.scope, import.statement(sem)?).then_some(field)
}

fn is_direct_model(checker: &Checker<'_>, class: &StmtClassDef) -> bool {
    let [base] = class.bases() else {
        return false;
    };
    let Some(outer) = checker.semantic().current_scope_ids().nth(1) else {
        return false;
    };
    class.decorator_list.is_empty()
        && class.type_params.is_none()
        && class.keywords().is_empty()
        && checker.with_eval_scope(outer, || {
            is_pydantic_import(checker, base, "main", "BaseModel")
        })
}

fn is_pydantic_import(checker: &Checker<'_>, expr: &Expr, module: &str, member: &str) -> bool {
    let sem = checker.semantic();
    if !sem.matches_qualified_name(expr, &["pydantic", member])
        && !sem.matches_qualified_name(expr, &["pydantic", module, member])
    {
        return false;
    }
    let Some(id) = unique_eager_binding(checker, expr, None) else {
        return false;
    };
    let binding = sem.binding(id);
    checker.resolves_unambiguously_to_module(expr, "pydantic")
        && binding
            .statement(sem)
            .is_some_and(|stmt| is_unconditional_in_scope(checker, binding.scope, stmt))
}
