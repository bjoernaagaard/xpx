use super::{category_member, handles_errors};
use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, ExprAttribute, ExprCall, ExprContext, Stmt,
    helpers::{any_over_body, any_over_expr},
    token::TokenKind,
};
use ruff_python_semantic::BindingKind;
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/removed-in-category-encoders",
    name: "removed-in-category-encoders",
    pack: Pack::CategoryEncoders,
    severity: Severity::Error,
    fix_safety: FixSafety::Mixed,
    summary: "Replace APIs removed from category_encoders.",
};

pub fn check<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    match expr {
        Expr::Call(call) => {
            if call.arguments.find_keyword("impute_missing").is_some()
                || call.arguments.find_keyword("randomized").is_some()
            {
                removed_options(checker, call);
            }
            if let Expr::Attribute(method) = &*call.func {
                removed_method(checker, call, method);
            }
        }
        Expr::Subscript(sub) if sub.ctx == ExprContext::Del && intercept(&sub.slice) => {
            check_intercept(
                checker,
                &sub.value,
                checker.semantic().current_statement().range(),
            );
        }
        Expr::Attribute(attr)
            if matches!(
                attr.attr.as_str(),
                "get_obj_cols" | "TransformerWithTargetMixin"
            ) =>
        {
            renamed(checker, expr);
        }
        Expr::Name(name)
            if name.ctx == ExprContext::Load
                && let Some(id) = checker.semantic().resolve_name(name)
                && matches!(
                    checker.semantic().binding(id).kind,
                    BindingKind::FromImport(_)
                )
                && checker
                    .semantic()
                    .binding(id)
                    .references()
                    .next()
                    .is_some_and(|first| {
                        checker.semantic().reference(first).range() == name.range()
                    }) =>
        {
            renamed(checker, expr);
        }
        _ => {}
    }
}

fn removed_options<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(name) = category_member(checker, &call.func) else {
        return;
    };
    if !name.ends_with("Encoder") || handles_errors(checker) {
        return;
    }
    let args = &call.arguments;
    if let Some(kw) = args.find_keyword("impute_missing") {
        let fix = (args.find_keyword("handle_missing").is_none()
            && matches!(&kw.value,Expr::BooleanLiteral(b) if b.value)
            && !checker.indexer().comment_ranges().intersects(kw.range()))
        .then(|| {
            Fix::unsafe_edit(Edit::range_replacement(
                "handle_missing=\"value\"".into(),
                kw.range(),
            ))
        });
        checker.report_full(&RULE,RULE.severity,call.range(),
            "category_encoders 2.0 removed impute_missing. Use handle_missing=\"value\" to impute or \"return_nan\" to preserve missing values.",fix);
    }
    if name == "LeaveOneOutEncoder"
        && let Some(kw) = args.find_keyword("randomized")
    {
        let fix = if args.find_keyword("sigma").is_some()
            || matches!(&kw.value,Expr::BooleanLiteral(b) if !b.value)
        {
            remove_keyword_argument(args, kw, checker.tokens(), checker.source())
                .map(Fix::unsafe_edit)
        } else {
            None
        };
        checker.report_full(&RULE,RULE.severity,call.range(),
            "category_encoders 2.0 removed randomized from LeaveOneOutEncoder. Pass sigma alone to add noise.",fix);
    }
}

fn renamed<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    let Some(old) = category_member(checker, expr) else {
        return;
    };
    let (new, version) = match old {
        "get_obj_cols" => ("get_categorical_cols", "2.6.3"),
        "TransformerWithTargetMixin" => ("SupervisedTransformerMixin", "2.8"),
        _ => return,
    };
    if !checker
        .semantic()
        .matches_qualified_name(expr, &["category_encoders", "utils", old])
        || handles_errors(checker)
        || (old == "get_obj_cols"
            && checker.semantic().bindings.iter().any(|binding| {
                matches!(binding.kind, BindingKind::FunctionDefinition(_))
                    && binding.name(checker.source()) == old
            }))
    {
        return;
    }
    let (range, replacement) = match expr {
        Expr::Attribute(attr) => (attr.attr.range(), new.to_owned()),
        Expr::Name(name) => {
            let Some(id) = checker.semantic().resolve_name(name) else {
                return;
            };
            let binding = checker.semantic().binding(id);
            let Some(Stmt::ImportFrom(import)) = binding.statement(checker.semantic()) else {
                return;
            };
            let Some(alias) = import.names.iter().find(|alias| {
                alias.name.as_str() == old && alias.range().contains_range(binding.range)
            }) else {
                return;
            };
            // Preserve all uses, including references in other scopes.
            let replacement = if alias.asname.is_some() {
                new.to_owned()
            } else {
                format!("{new} as {old}")
            };
            (alias.name.range(), replacement)
        }
        _ => return,
    };
    checker.report_with_fix(
        RULE.since(version),
        range,
        format!("category_encoders {version} removed utils.{old}. Use utils.{new}."),
        Fix::unsafe_edit(Edit::range_replacement(replacement, range)),
    );
}

fn removed_method(checker: &mut Checker<'_>, call: &ExprCall, method: &ExprAttribute) {
    let name = method.attr.as_str();
    let args = &call.arguments;
    let receiver = &*method.value;
    if name == "drop"
        && (args.args.iter().any(|arg| any_over_expr(arg, intercept))
            || args
                .keywords
                .iter()
                .any(|kw| any_over_expr(&kw.value, intercept)))
        && !args.find_keyword("errors").is_some_and(
            |kw| matches!(&kw.value,Expr::StringLiteral(s) if s.value.to_str()=="ignore"),
        )
    {
        check_intercept(checker, receiver, call.range());
        return;
    }
    if !matches!(
        name,
        "index" | "count" | "remove" | "append" | "extend" | "insert" | "pop"
    ) {
        return;
    }
    let version = match receiver {
        Expr::Attribute(attr) if attr.attr.as_str() == "feature_names_out_" => "2.7",
        Expr::Call(get)
            if get.arguments.is_empty()
                && matches!(&*get.func,Expr::Attribute(attr) if attr.attr.as_str()=="get_feature_names_out") =>
        {
            "2.6.1"
        }
        _ => {
            if name == "pop" && matches!(&*args.args,[key] if intercept(key)) {
                check_intercept(checker, receiver, call.range());
            }
            return;
        }
    };
    if handles_errors(checker) {
        return;
    }
    let fix = (matches!(name, "index" | "count") && checker.semantic().has_builtin_binding("list"))
        .then(|| {
            Fix::safe_edit(Edit::range_replacement(
                format!("list({})", checker.slice(receiver)),
                receiver.range(),
            ))
        });
    checker.report_full(
        RULE.since(version),
        RULE.severity,
        call.range(),
        format!("Output feature names are a NumPy array since category_encoders {version}. Convert to a list before calling {name}()."),
        fix,
    );
}

fn intercept(expr: &Expr) -> bool {
    matches!(expr,Expr::StringLiteral(s) if s.value.to_str()=="intercept")
}

fn check_intercept(checker: &mut Checker<'_>, frame: &Expr, range: TextRange) {
    if handles_errors(checker)
        || !checker.tokens().iter().any(|token| {
            token.kind() == TokenKind::Identifier
                && matches!(
                    checker.slice(token),
                    "BackwardDifferenceEncoder"
                        | "HelmertEncoder"
                        | "PolynomialEncoder"
                        | "SumEncoder"
                )
        })
    {
        return;
    }
    let same_frame = |other: &Expr| checker.slice(other) == checker.slice(frame);
    let own_column = any_over_body(checker.module_body(), |expr| match expr {
        Expr::Subscript(sub) => {
            sub.ctx == ExprContext::Store && same_frame(&sub.value) && intercept(&sub.slice)
        }
        Expr::Call(call) => {
            let Expr::Attribute(method) = &*call.func else {
                return false;
            };
            match method.attr.as_str() {
                "assign" => call.arguments.find_keyword("intercept").is_some(),
                "insert" => same_frame(&method.value) && call.arguments.args.iter().any(intercept),
                _ => false,
            }
        }
        _ => false,
    });
    if !own_column {
        checker.report(
            RULE.since("2.7"),
            range,
            "Contrast encoders stopped adding the intercept column in category_encoders 2.7. Remove this drop to avoid KeyError.",
        );
    }
}
