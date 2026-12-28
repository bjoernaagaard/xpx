use ruff_python_ast::helpers::is_const_false;
use ruff_python_ast::{Arguments, Expr, ExprCall};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{deletion, has_column_axis, is_pandas_function, method_call, method_suffix_range};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/copy-in-chain",
    name: "copy-in-chain",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Drop `.copy()` next to a method that returns a new frame.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    let finding = if attr.attr.as_str() == "copy" {
        call.arguments
            .is_empty()
            .then(|| copy_after(checker, &attr.value))
            .flatten()
            .map(|message| (message, method_suffix_range(checker, call)))
    } else {
        copy_before(checker, attr.attr.as_str(), &attr.value, &call.arguments)
    };
    if let Some((message, copy)) = finding {
        let fix = copy.and_then(|range| deletion(checker, range));
        checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
    }
}

/// `df.rename(...).copy()`, `df.drop(columns=...).copy()` or `pd.concat(...).copy()`.
fn copy_after<'a>(checker: &Checker<'a>, copied: &'a Expr) -> Option<String> {
    let Expr::Call(inner) = copied else {
        return None;
    };
    if is_pandas_function(checker, &inner.func, "concat") {
        return Some(
            "concat builds a new frame, so the copy after it does the work twice. Drop .copy()."
                .to_string(),
        );
    }
    let (attr, arguments) = method_call(copied)?;
    let method = attr.attr.as_str();
    if !returns_new_frame(method, arguments) {
        return None;
    }
    Some(if method == "drop" {
        "drop returns a new frame, so the copy after it does the work twice. Drop .copy()."
            .to_string()
    } else {
        format!(
            "{method} returns a new frame that shares nothing you can write through, so the copy \
             after it does the work twice. Drop .copy()."
        )
    })
}

/// `df.copy().rename(...)` or `df.copy().drop(columns=...)`, with the range of `.copy()`.
fn copy_before<'a>(
    checker: &Checker<'a>,
    method: &str,
    receiver: &'a Expr,
    arguments: &Arguments,
) -> Option<(String, Option<TextRange>)> {
    let Expr::Call(copy_call) = receiver else {
        return None;
    };
    let (copy, copy_arguments) = method_call(receiver)?;
    (copy.attr.as_str() == "copy"
        && (copy_arguments.is_empty() || (method != "drop" && has_depth_only(copy_arguments)))
        && returns_new_frame(method, arguments))
    .then(|| {
        (
            format!(
                "{method} returns a new frame, so the copy before it is thrown away. Drop .copy()."
            ),
            method_suffix_range(checker, copy_call),
        )
    })
}

/// Returns `true` for `copy(deep=True|False)` and `copy(True|False)`. `np.copy(values)` gets the array itself.
fn has_depth_only(arguments: &Arguments) -> bool {
    match (arguments.args.as_ref(), arguments.keywords.as_ref()) {
        ([depth], []) => depth.is_boolean_literal_expr(),
        ([], [keyword]) => {
            keyword.arg.as_deref() == Some("deep") && keyword.value.is_boolean_literal_expr()
        }
        _ => false,
    }
}

/// A call with `inplace=True` changes its own frame, so the copy before it protects the original.
fn returns_new_frame(method: &str, arguments: &Arguments) -> bool {
    let may_be_inplace = arguments
        .find_keyword("inplace")
        .is_some_and(|inplace| !is_const_false(&inplace.value))
        || (matches!(
            method,
            "rename" | "reset_index" | "set_index" | "fillna" | "drop"
        ) && arguments.keywords.iter().any(|k| k.arg.is_none()));
    !may_be_inplace
        && match method {
            "rename" | "assign" | "reset_index" | "set_index" | "astype" | "fillna" => true,
            // Dropping rows by label is slow enough that the copy hardly counts.
            "drop" => arguments.find_keyword("columns").is_some() || has_column_axis(arguments),
            _ => false,
        }
}
