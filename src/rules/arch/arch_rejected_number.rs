use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Keyword, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{
    COMPARISONS, Callee, expected_to_raise, has_keyword_unpacking, int_value, is_arch_model_result,
    is_option, keyword_value,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "arch/arch-rejected-number",
    name: "arch-rejected-number",
    pack: Pack::Arch,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Give `arch` whole counts, a `size` below 1, and `o=1` for `vol=\"ngarch\"`.",
};

const SIZE_FACT: &str = "arch 9.0.0 raises ValueError, \"size must be a finite float in (0, 1)\".";
const NGARCH_DEFAULT_MESSAGE: &str = "arch_model needs o of at least 1 with vol=\"ngarch\", where o is the number of shifted innovations, and o is 0 here, which is its default. arch 9.0.0 raises ValueError, \"o must be at least 1 when vol='ngarch'\". Pass o=1.";
const NGARCH_ZERO_MESSAGE: &str = "arch_model needs o of at least 1 with vol=\"ngarch\", where o is the number of shifted innovations, and o is 0 here. arch 9.0.0 raises ValueError, \"o must be at least 1 when vol='ngarch'\". Write o=1.";

/// What a keyword counts, which decides the releases that the message names.
#[derive(Clone, Copy)]
enum Count {
    Order,
    Reps,
    Steps,
}

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, callee: Callee<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    for keyword in &call.arguments.keywords {
        let Some(name) = keyword.arg.as_deref() else {
            continue;
        };
        if let Expr::NumberLiteral(number) = &keyword.value
            && matches!(number.value, Number::Float(_))
            && let Some(count) = counted(checker, call, callee, name)
        {
            report_float(checker, keyword, name, count);
        } else if name == "size"
            && matches!(
                callee,
                Callee::Method {
                    name: "conf_int",
                    ..
                }
            )
        {
            check_size(checker, keyword);
        }
    }
    if matches!(callee, Callee::Arch("arch_model")) {
        check_ngarch(checker, call);
    }
}

fn counted<'a>(
    checker: &Checker<'a>,
    call: &ExprCall,
    callee: Callee<'a>,
    keyword: &str,
) -> Option<Count> {
    match callee {
        Callee::Arch(name) => match keyword {
            "p" if matches!(name, "ARCH" | "FIGARCH") => Some(Count::Order),
            "p" | "o" | "q" => (matches!(name, "GARCH" | "EGARCH" | "APARCH")
                || (name == "arch_model" && checks_orders(call)))
            .then_some(Count::Order),
            "lags" => matches!(
                name,
                "ADF"
                    | "DFGLS"
                    | "KPSS"
                    | "PhillipsPerron"
                    | "ZivotAndrews"
                    | "VarianceRatio"
                    | "ARX"
            )
            .then_some(Count::Order),
            "max_lags" => matches!(name, "ADF" | "DFGLS" | "ZivotAndrews").then_some(Count::Order),
            "reps" => COMPARISONS.contains(&name).then_some(Count::Reps),
            _ => None,
        },
        Callee::Method { name, receiver } => match keyword {
            "reps" => matches!(name, "conf_int" | "var" | "cov" | "apply" | "bootstrap")
                .then_some(Count::Reps),
            "horizon" | "simulations" => (matches!(name, "forecast" | "hedgehog_plot")
                && is_arch_model_result(checker, receiver, |_| true))
            .then_some(Count::Steps),
            _ => None,
        },
    }
}

/// `arch_model` checks an order only when its volatility process has that order.
fn checks_orders(call: &ExprCall) -> bool {
    call.arguments.args.len() < 5
        && !has_keyword_unpacking(&call.arguments)
        && keyword_value(call, "vol")
            .is_none_or(|vol| is_option(vol, &["garch", "egarch", "aparch", "fiaparch", "ngarch"]))
}

fn report_float(checker: &mut Checker<'_>, keyword: &Keyword, name: &str, count: Count) {
    if expected_to_raise(checker) {
        return;
    }
    let value = checker.slice(&keyword.value);
    let whole = whole_number(value);
    let advice = if whole.is_some() {
        "Write the number without the decimal point."
    } else {
        "Write a whole number."
    };
    let message = match count {
        Count::Order => format!(
            "{name} counts something, so arch 9.0 takes only an int for it, and {value} is a float. arch 9.0.0 raises TypeError, \"{name} must be an integer\". {advice}"
        ),
        Count::Reps => format!(
            "reps is the number of bootstrap draws, so arch takes only an int for it, and {value} is a float. arch 9.0.0 raises TypeError, \"reps must be an integer >= 1\", and 8.0.0 raised TypeError as well. {advice}"
        ),
        Count::Steps => format!(
            "{name} counts something, so arch takes only an int for it, and {value} is a float. arch 9.0.0 raises TypeError, \"{name} must be an integer >= 1\", and 8.0.0 raised as well. {advice}"
        ),
    };
    let fix = whole.map(|whole| {
        Fix::unsafe_edit(Edit::range_replacement(
            whole.to_string(),
            keyword.value.range(),
        ))
    });
    checker.report_full(
        RULE.bounded(matches!(count, Count::Order).then_some("9.0"), None),
        RULE.severity,
        keyword.range(),
        message,
        fix,
    );
}

/// The integer literal in a float literal such as `5.0` or `5.`.
fn whole_number(literal: &str) -> Option<&str> {
    let digits = literal.trim_end_matches('0').strip_suffix('.')?;
    if !digits.starts_with(|c: char| c.is_ascii_digit())
        || !digits.chars().all(|c| c.is_ascii_digit() || c == '_')
    {
        return None;
    }
    // `05.0` is a float, but `05` is not an integer literal.
    let significant = digits.trim_start_matches(['0', '_']);
    Some(if significant.is_empty() {
        "0"
    } else {
        significant
    })
}

fn check_size(checker: &mut Checker<'_>, keyword: &Keyword) {
    let Expr::NumberLiteral(number) = &keyword.value else {
        return;
    };
    let is_percentage = match &number.value {
        Number::Int(size) if size.as_i64() == Some(0) => return,
        Number::Int(size) => size.as_u8().is_some_and(|size| (10..100).contains(&size)),
        Number::Float(size) if *size >= 1.0 => false,
        _ => return,
    };
    if expected_to_raise(checker) {
        return;
    }
    let value = checker.slice(&keyword.value);
    let is_two_digit_decimal =
        is_percentage && value.len() == 2 && value.bytes().all(|byte| byte.is_ascii_digit());
    let advice = if is_two_digit_decimal {
        format!("Write size=0.{value} for a {value}% interval.")
    } else {
        "Write 0.95 for a 95% interval.".to_string()
    };
    let message = format!(
        "size is the coverage of the interval as a fraction between 0 and 1, and {value} is not. {SIZE_FACT} {advice}"
    );
    let fix = is_two_digit_decimal
        .then(|| Fix::unsafe_edit(Edit::insertion("0.".to_string(), keyword.value.start())));
    checker.report_full(&RULE, RULE.severity, keyword.range(), message, fix);
}

fn check_ngarch(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(vol) = call.arguments.find_keyword("vol") else {
        return;
    };
    // `o` is the seventh parameter of `arch_model`.
    if !is_option(&vol.value, &["ngarch"])
        || call.arguments.args.len() >= 7
        || has_keyword_unpacking(&call.arguments)
    {
        return;
    }
    let (message, fix) = match keyword_value(call, "o") {
        None => (
            NGARCH_DEFAULT_MESSAGE,
            Some(Fix::unsafe_edit(Edit::insertion(
                ", o=1".to_string(),
                vol.end(),
            ))),
        ),
        Some(order) if int_value(order) == Some(0) => (NGARCH_ZERO_MESSAGE, None),
        Some(_) => return,
    };
    if !expected_to_raise(checker) {
        checker.report_full(
            RULE.since("9.0"),
            RULE.severity,
            vol.value.range(),
            message,
            fix,
        );
    }
}
