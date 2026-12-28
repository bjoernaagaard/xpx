use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::{any_over_expr, is_const_true};
use ruff_python_ast::{Arguments, Expr, ExprCall, ExprListComp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{has_comment, mentions_name, qualified_in, range_in_parent};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/multiindex-from-tuples",
    name: "multiindex-from-tuples",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Build a MultiIndex from whole columns with `from_arrays` or `from_product`.",
};

/// How to build the index without one tuple per row.
struct Levels {
    method: &'static str,
    /// The first argument of `method`, or `None` if the arguments cannot move into a list.
    source: Option<String>,
    advice: String,
}

/// Check a call to `from_tuples`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (Expr::Attribute(attr), Some(tuples)) = (call.func.as_ref(), call.arguments.args.first())
    else {
        return;
    };
    if !qualified_in(checker, &call.func, "pandas")
        .is_some_and(|name| matches!(name.segments(), ["pandas", "MultiIndex", "from_tuples"]))
    {
        return;
    }
    let Some(levels) = Levels::from_tuples(checker, tuples) else {
        return;
    };
    let message = format!(
        "from_tuples builds one Python tuple per row. Pass the {} to {}.{}({}).",
        if levels.method == "from_arrays" {
            "columns"
        } else if tuples.is_list_comp_expr() {
            "two iterables"
        } else {
            "iterables"
        },
        checker.slice(attr.value.as_ref()),
        levels.method,
        levels.advice
    );
    let fix = levels
        .source
        .filter(|_| !has_comment(checker, tuples.range()))
        .map(|source| {
            Fix::unsafe_edits(
                Edit::range_replacement(levels.method.to_string(), attr.attr.range()),
                [Edit::range_replacement(source, tuples.range())],
            )
        });
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

impl Levels {
    fn from_tuples<'a>(checker: &Checker<'a>, tuples: &'a Expr) -> Option<Self> {
        match tuples {
            Expr::ListComp(comprehension) => Self::from_comprehension(checker, comprehension),
            Expr::Call(call) => {
                if checker.semantic().match_builtin_expr(&call.func, "list")
                    && let ([Expr::Call(inner)], []) = (
                        call.arguments.args.as_ref(),
                        call.arguments.keywords.as_ref(),
                    )
                {
                    return Self::from_iterator(checker, inner);
                }
                Self::from_iterator(checker, call)
            }
            _ => None,
        }
    }

    /// `zip(a, b)` or `itertools.product(a, b)`.
    fn from_iterator<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Option<Self> {
        let arguments = &call.arguments;
        if checker.semantic().match_builtin_expr(&call.func, "zip") {
            // `from_arrays` raises for columns of different lengths, as `strict=True` does.
            let is_strict = arguments.keywords.iter().all(|keyword| {
                keyword.arg.as_deref() == Some("strict") && is_const_true(&keyword.value)
            });
            return Some(Self {
                method: "from_arrays",
                source: is_strict.then(|| listed(checker, arguments)).flatten(),
                advice: "[...]".to_string(),
            });
        }
        let is_product = qualified_in(checker, &call.func, "itertools")
            .is_some_and(|name| matches!(name.segments(), ["itertools", "product"]));
        (is_product && arguments.find_keyword("repeat").is_none()).then(|| Self {
            method: "from_product",
            source: arguments
                .keywords
                .is_empty()
                .then(|| listed(checker, arguments))
                .flatten(),
            advice: "[...]".to_string(),
        })
    }

    /// `[(a, b) for a in x for b in y]`.
    fn from_comprehension(checker: &Checker<'_>, comprehension: &ExprListComp) -> Option<Self> {
        let ([outer, inner], Expr::Tuple(pair)) = (
            comprehension.generators.as_slice(),
            comprehension.elt.as_ref(),
        ) else {
            return None;
        };
        let [first, second] = pair.elts.as_slice() else {
            return None;
        };
        let is_product = [(outer, first), (inner, second)]
            .iter()
            .all(|(clause, element)| {
                !clause.is_async
                    && clause.ifs.is_empty()
                    && ComparableExpr::from(&clause.target) == ComparableExpr::from(*element)
            });
        // `for k in keys for n in table[k]` pairs each key with its own values.
        let depends_on_outer = any_over_expr(
            &outer.target,
            |target| matches!(target, Expr::Name(name) if mentions_name(&inner.iter, name.id.as_str())),
        );
        if !is_product || depends_on_outer {
            return None;
        }
        let source = format!(
            "[{}, {}]",
            checker.slice(range_in_parent(checker, &outer.iter, outer.into())),
            checker.slice(range_in_parent(checker, &inner.iter, inner.into()))
        );
        Some(Self {
            method: "from_product",
            advice: source.clone(),
            source: (!is_text(&outer.iter) && !is_text(&inner.iter)).then_some(source),
        })
    }
}

/// `[a, b]` for the arguments `(a, b)`.
fn listed(checker: &Checker<'_>, arguments: &Arguments) -> Option<String> {
    let is_listable = !arguments.args.is_empty()
        && !arguments.args.iter().any(|argument| {
            // Without its own parentheses a generator would become a list comprehension.
            is_text(argument) || matches!(argument, Expr::Generator(inner) if !inner.parenthesized)
        });
    is_listable.then(|| {
        let sources: Vec<&str> = arguments
            .args
            .iter()
            .map(|argument| checker.slice(range_in_parent(checker, argument, arguments.into())))
            .collect();
        format!("[{}]", sources.join(", "))
    })
}

/// `zip("ab", ...)` reads the characters of a text, and `from_arrays` and `from_product` refuse it.
fn is_text(expr: &Expr) -> bool {
    matches!(expr, Expr::StringLiteral(_) | Expr::FString(_))
}
