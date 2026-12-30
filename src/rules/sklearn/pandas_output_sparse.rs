use super::{any_arg, has_call, member, method, origin};
use crate::checker::Checker;
use crate::edits::append_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/pandas-output-sparse",
    name: "pandas-output-sparse",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use dense OneHotEncoder output with pandas.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Expr::Attribute(m) = &*call.func
        && method(call) == Some("set_output")
        && pandas(call, "transform")
        && origin(checker, &m.value, |e| holds_sparse_encoder(checker, e))
    {
        checker.report(
            &RULE,
            call.range(),
            "Pandas output requires dense data. Pass sparse_output=False to the OneHotEncoder.",
        );
    }
    if sparse_encoder(checker, call)
        && has_call(checker.module_body(), |c| pandas(c, "transform_output"))
    {
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            "This file enables pandas output. Set sparse_output=False so OneHotEncoder returns dense data.",
            dense_fix(checker, call),
        );
    }
}

fn pandas(call: &ExprCall, key: &str) -> bool {
    matches!(
        call.arguments.find_keyword(key).map(|k| &k.value),
        Some(Expr::StringLiteral(s)) if s.value.to_str() == "pandas"
    )
}

fn sparse_encoder(checker: &Checker<'_>, call: &ExprCall) -> bool {
    member(checker, &call.func, "preprocessing") == Some("OneHotEncoder")
        && !has_keyword_unpacking(&call.arguments)
        && ["sparse", "sparse_output"].iter().all(|key| {
            call.arguments
                .find_keyword(key)
                .is_none_or(|k| matches!(&k.value,Expr::BooleanLiteral(b) if b.value))
        })
}

fn holds_sparse_encoder(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else { return false };
    if sparse_encoder(checker, call) {
        return true;
    }
    let container = matches!(
        member(checker, &call.func, "pipeline"),
        Some("Pipeline" | "make_pipeline" | "FeatureUnion" | "make_union")
    ) || matches!(
        member(checker, &call.func, "compose"),
        Some("ColumnTransformer" | "make_column_transformer")
    );
    container
        && any_arg(
            call,
            |e| matches!(e,Expr::Call(c) if sparse_encoder(checker,c)),
        )
}

fn dense_fix(checker: &Checker<'_>, call: &ExprCall) -> Option<Fix> {
    let args = &call.arguments;
    let old = args.find_keyword("sparse");
    if let Some(current) = args.find_keyword("sparse_output") {
        let change = Edit::range_replacement("False".into(), current.value.range());
        return Some(if let Some(old) = old {
            let remove = crate::edits::remove_keyword_argument(
                args,
                old,
                checker.tokens(),
                checker.source(),
            )?;
            Fix::unsafe_edits(change, [remove])
        } else {
            Fix::unsafe_edit(change)
        });
    }
    if let Some(old) = old {
        return Some(Fix::unsafe_edits(
            Edit::range_replacement("sparse_output".into(), old.arg.as_ref()?.range()),
            [Edit::range_replacement("False".into(), old.value.range())],
        ));
    }
    append_keyword(checker, args, "sparse_output=False").map(Fix::unsafe_edit)
}
