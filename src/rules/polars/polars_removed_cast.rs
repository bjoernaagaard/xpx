use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-removed-cast",
    name: "polars-removed-cast",
    pack: Pack::Polars,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace unsupported temporal, categorical and nested Series casts.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::edits::{ImportTarget, resolve_import};
    use crate::rules::polars::typed::targets_since;
    use crate::rules::polars::{
        is_polars,
        typed::{LiteralKind, instances, literal_series, member_name, method_fix},
    };
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, ExprCall};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall, receiver: &Expr) {
        if !targets_since(checker, &[2, 0]) {
            return;
        }
        let Some(dtype) = call.arguments.find_argument_value("dtype", 0) else {
            return;
        };
        let target = dtype.as_call_expr().map_or(dtype, |d| &*d.func);
        let Some(member) = member_name(checker, target) else {
            return;
        };
        let positional = call.arguments.find_positional(0).is_some();
        let simple = positional && call.arguments.len() == 1;
        let (message, fix) = match (literal_series(checker, receiver), member, dtype.is_call_expr()) {
            (Some(LiteralKind::Text), "Date" | "Time" | "Datetime", false) if simple => {
                let method = match member {
                    "Date" => "str.to_date",
                    "Time" => "str.to_time",
                    _ => "str.to_datetime",
                };
                (
                    format!("Polars cannot cast strings to {member}. Parse them with {method}."),
                    method_fix(checker, call, receiver, method),
                )
            }
            (Some(LiteralKind::Text), "Datetime", true)
            | (Some(LiteralKind::Text), "Date" | "Time" | "Datetime", false)
                if !positional || dtype.is_call_expr() =>
            {
                ("Parse temporal strings with str.to_date, str.to_time or str.to_datetime.".into(), None)
            }
            (Some(LiteralKind::Integer), "Categorical", false) if simple || !positional => (
                "Convert integers to string labels before casting to Categorical.".into(),
                if simple { cast_to_string(checker, receiver) } else { None },
            ),
            (Some(LiteralKind::Integer), "List", true) => (
                "Wrap each value in a list before constructing the Series.".into(), None,
            ),
            (None, "Int8" | "Int16" | "Int32" | "Int64" | "Int128" | "UInt8" | "UInt16" | "UInt32" | "UInt64", false)
                if positional && categorical(checker, receiver) =>
            {
                ("Use to_physical for category codes or cast through String to parse numeric labels.".into(), None)
            }
            _ => return,
        };
        let Some(evidence) = instances(checker, receiver, &["Series"]) else {
            return;
        };
        let mut diagnostic = checker.diagnostic(&RULE, call.range(), message);
        diagnostic.evidence = evidence;
        diagnostic.fix = fix;
        checker.emit_variant(diagnostic, RULE.since("2.0"));
    }

    fn categorical(checker: &Checker<'_>, receiver: &Expr) -> bool {
        let Expr::Call(inner) = receiver else {
            return false;
        };
        let Expr::Attribute(attr) = &*inner.func else {
            return false;
        };
        attr.attr.as_str() == "cast"
            && inner
                .arguments
                .find_positional(0)
                .is_some_and(|dtype| is_polars(checker, dtype, "Categorical"))
            && literal_series(checker, &attr.value) == Some(LiteralKind::Text)
    }

    fn cast_to_string(checker: &Checker<'_>, receiver: &Expr) -> Option<Fix> {
        let (module, import) = resolve_import(
            checker,
            ImportTarget::Module {
                module: "polars",
                alias: "pl",
            },
            receiver.start(),
        )?;
        let edit = Edit::insertion(format!(".cast({module}.String)"), receiver.end());
        Some(Fix::unsafe_edits(edit, import.edit).isolate(import.isolation))
    }
}
