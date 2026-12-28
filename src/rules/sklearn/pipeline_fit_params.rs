use super::{called, enclosing_suite, member, routed_file, same};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/pipeline-fit-params",
    name: "pipeline-fit-params",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Prefix Pipeline.fit parameters with the receiving step name.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(key) = call
        .arguments
        .keywords
        .iter()
        .filter_map(|k| k.arg.as_ref())
        .find(|k| {
            !matches!(k.as_str(), "X" | "y")
                && !k.contains("__")
                && k.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        })
    else {
        return;
    };
    let Some(method) = call.func.as_attribute_expr() else {
        return;
    };
    let Some(pipeline) = constructor(checker, &method.value) else {
        return;
    };
    let Some(kind @ ("Pipeline" | "make_pipeline")) = member(checker, &pipeline.func, "pipeline")
    else {
        return;
    };
    if routed_file(checker) {
        return;
    }
    let fix = last_step(checker, pipeline, kind).and_then(|step| {
        let name = format!("{step}__{key}");
        if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            || !step.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            || step.is_empty()
            || step.contains("__")
            || call.arguments.find_keyword(&name).is_some()
        {
            return None;
        }
        Some(Fix::unsafe_edit(Edit::range_replacement(name, key.range())))
    });
    checker.report_full(&RULE, RULE.severity, call.range(), format!("Pipeline.fit rejects {key} with metadata routing off. Prefix it with the step name, as in <step>__{key}."), fix);
}

fn constructor<'a>(checker: &Checker<'a>, receiver: &'a Expr) -> Option<&'a ExprCall> {
    if let Expr::Call(c) = receiver {
        return Some(c);
    }
    let name = receiver.as_name_expr()?;
    let semantic = checker.semantic();
    let stmt = semantic
        .binding(semantic.only_binding(name)?)
        .statement(semantic)?;
    let assignment = stmt.as_assign_stmt()?;
    if !matches!(assignment.targets.as_slice(), [t] if same(t, receiver))
        || !enclosing_suite(checker)?
            .iter()
            .take_while(|s| s.start() < semantic.current_statement().start())
            .any(|s| s.range() == stmt.range())
    {
        return None;
    }
    assignment.value.as_call_expr()
}

fn last_step(checker: &Checker<'_>, pipeline: &ExprCall, kind: &str) -> Option<String> {
    if kind == "Pipeline" {
        let steps = pipeline
            .arguments
            .find_argument_value("steps", 0)?
            .as_list_expr()?;
        let pair = steps.elts.last()?.as_tuple_expr()?;
        return Some(
            pair.elts
                .first()?
                .as_string_literal_expr()?
                .value
                .to_str()
                .to_owned(),
        );
    }
    let (last, earlier) = pipeline.arguments.args.split_last()?;
    let class = |e: &Expr| {
        let c = e.as_call_expr()?;
        let path = checker.semantic().resolve_qualified_name(&c.func);
        Some(
            path.as_ref()
                .and_then(|q| q.segments().last().copied())
                .or_else(|| called(c))?
                .to_ascii_lowercase(),
        )
    };
    let name = class(last)?;
    // Repeated estimator classes get numbered names that cannot be bare keywords.
    for step in earlier {
        if class(step)? == name {
            return None;
        }
    }
    Some(name)
}
