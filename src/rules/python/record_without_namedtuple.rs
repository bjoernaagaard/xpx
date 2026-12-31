use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, Stmt, StmtClassDef,
    helpers::{any_over_stmt, is_docstring_stmt, map_callable},
};
use ruff_python_semantic::Imported;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::last_identifier;

pub static RULE: RuleMeta = RuleMeta {
    id: "python/record-without-namedtuple",
    name: "record-without-namedtuple",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use NamedTuple for small frozen records with simple fields.",
};

const MESSAGE: &str = "This small frozen record can be a NamedTuple. Write class Name(NamedTuple) to keep the fields without the decorator.";

pub fn check(checker: &mut Checker<'_>, class: &StmtClassDef) {
    if class.arguments.is_some()
        || class.type_params.is_some()
        || !class
            .decorator_list
            .iter()
            .any(|d| frozen(checker, &d.expression))
        || class
            .decorator_list
            .iter()
            .any(|d| is_pydantic_dataclass(checker, &d.expression))
        || !simple_fields(checker, &class.body)
    {
        return;
    }
    let range = super::definition_range(
        checker,
        class.range(),
        &class.decorator_list,
        class.name.start(),
    );
    let fix = convert(checker, class, range);
    checker.report_full(&RULE, RULE.severity, range, MESSAGE, fix);
}

// NamedTuple would drop validation even if a different decorator supplies `frozen`.
fn is_pydantic_dataclass(checker: &Checker<'_>, decorator: &Expr) -> bool {
    let Expr::Call(call) = decorator else {
        return false;
    };
    checker
        .semantic()
        .matches_qualified_name(&call.func, &["pydantic", "dataclasses", "dataclass"])
        && checker.resolves_unambiguously_to_module(&call.func, "pydantic")
}

fn frozen(checker: &Checker<'_>, decorator: &Expr) -> bool {
    let callable = map_callable(decorator);
    let name = checker.slice(callable);
    let implicit = matches!(name, "frozen" | "attr.frozen" | "attrs.frozen");
    let Expr::Call(call) = decorator else {
        return implicit;
    };
    if !implicit
        && !matches!(
            name,
            "dataclass"
                | "dataclasses.dataclass"
                | "pydantic.dataclasses.dataclass"
                | "define"
                | "s"
                | "attrs"
                | "attr.define"
                | "attrs.define"
                | "attr.s"
                | "attrs.s"
                | "attr.attrs"
                | "attrs.attrs"
        )
    {
        return false;
    }
    let mut frozen = implicit;
    if !call.arguments.args.is_empty() {
        return false;
    }
    for kw in &call.arguments.keywords {
        let Expr::BooleanLiteral(b) = &kw.value else {
            return false;
        };
        match (kw.arg.as_deref(), b.value) {
            (Some("frozen"), true) => frozen = true,
            (Some("slots"), _)
            | (Some("init" | "eq" | "repr" | "match_args"), true)
            | (Some("order" | "kw_only" | "unsafe_hash" | "weakref_slot"), false) => {}
            _ => return false,
        }
    }
    frozen
}

fn simple_fields(checker: &Checker<'_>, body: &[Stmt]) -> bool {
    let mut fields = 0;
    for stmt in body {
        if let Stmt::FunctionDef(f) = stmt
            && matches!(f.name.as_str(), "__post_init__" | "__attrs_post_init__")
        {
            return false;
        }
        if !matches!(stmt, Stmt::Assign(_) | Stmt::AnnAssign(_)) {
            continue;
        }
        if any_over_stmt(
            stmt,
            |e| matches!(e,Expr::Call(c) if matches!(last_identifier(&c.func),Some("field"|"ib"))),
        ) {
            return false;
        }
        let Stmt::AnnAssign(a) = stmt else { continue };
        fields += 1;
        if fields > 4
            || a.target
                .as_name_expr()
                .is_none_or(|n| n.id.starts_with('_'))
            || excluded_type(checker.slice(a.annotation.as_ref()))
        {
            return false;
        }
    }
    fields > 0
}

fn excluded_type(text: &str) -> bool {
    // Quoted annotations have the same exclusions as ordinary annotations.
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|word| {
            matches!(
                word,
                "ClassVar"
                    | "InitVar"
                    | "KW_ONLY"
                    | "NDArray"
                    | "ndarray"
                    | "DataFrame"
                    | "Series"
                    | "list"
                    | "dict"
                    | "set"
                    | "List"
                    | "Dict"
                    | "Set"
            )
        })
}

fn convert(checker: &Checker<'_>, class: &StmtClassDef, range: TextRange) -> Option<Fix> {
    let [decorator] = class.decorator_list.as_slice() else {
        return None;
    };
    let sem = checker.semantic();
    if !sem.at_top_level()
        || class.name.as_str() == "NamedTuple"
        || !class
            .body
            .iter()
            .all(|s| s.is_ann_assign_stmt() || is_docstring_stmt(s))
    {
        return None;
    }
    let prefix = TextRange::new(class.start(), range.start());
    if checker.indexer().comment_ranges().intersects(prefix) {
        return None;
    }
    let import = if let Some(id) = sem.lookup_symbol("NamedTuple").binding_id() {
        let binding = sem.binding(id);
        if binding.as_any_import()?.qualified_name().segments() != ["typing", "NamedTuple"]
            || binding.start() > class.start()
            || sem.global_scope().get_all("NamedTuple").count() != 1
            || !binding.statement(sem).is_some_and(|s| {
                checker
                    .module_body()
                    .iter()
                    .any(|top| top.range() == s.range())
            })
        {
            return None;
        }
        None
    } else {
        replace_import(checker, map_callable(&decorator.expression))
            .or_else(|| crate::edits::ensure_from_import(checker, "typing", "NamedTuple"))
    };
    let base = Edit::insertion("(NamedTuple)".to_owned(), class.name.end());
    Some(Fix::unsafe_edits(
        Edit::range_deletion(prefix),
        [Some(base), import].into_iter().flatten(),
    ))
}

fn replace_import(checker: &Checker<'_>, callee: &Expr) -> Option<Edit> {
    let sem = checker.semantic();
    let binding = sem.binding(sem.resolve_name(callee.as_name_expr()?)?);
    let Stmt::ImportFrom(stmt) = binding.statement(sem)? else {
        return None;
    };
    if stmt.level != 0
        || !matches!(
            stmt.module.as_deref(),
            Some("dataclasses" | "attrs" | "attr")
        )
        || stmt.names.len() != 1
        || binding.references().count() != 1
        || checker.indexer().comment_ranges().intersects(stmt.range())
    {
        return None;
    }
    Some(Edit::range_replacement(
        "from typing import NamedTuple".to_owned(),
        stmt.range(),
    ))
}
