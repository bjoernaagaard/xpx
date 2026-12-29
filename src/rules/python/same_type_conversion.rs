use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/same-type-conversion",
    name: "same-type-conversion",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Avoid converting an expression to its existing type.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;

    use crate::registry::FixSafety;
    use crate::rules::python::report_conversion;
    use crate::types::{
        ArrayDtype, FileFacts, ProbeId, TypeProvider, ValueKind, array_facts,
        provenance::has_star_or_kw_spread,
    };
    use ruff_python_ast::{CmpOp, Expr, ExprCall, UnaryOp};

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str, value: &'a Expr) {
        let Some(facts) = checker.facts() else {
            return;
        };
        let (source, reason, safety) = match (name, value) {
            ("float", Expr::BinOp(_)) => {
                let result = array_facts(facts, value);
                if result.kind != ValueKind::Scalar || !result.float64 {
                    return;
                }
                (
                    value,
                    "This division produces a floating-point scalar",
                    FixSafety::None,
                )
            }
            ("float", Expr::Call(inner)) if checker.numeric_file => {
                let Some((source, reason)) = float_input(checker, inner) else {
                    return;
                };
                (source, reason, FixSafety::Unsafe)
            }
            ("int", _) if integer_result(facts, value) => (
                value,
                "This array or frame property has type int",
                FixSafety::Unsafe,
            ),
            ("str", Expr::FString(f))
                if f.value
                    .f_strings()
                    .any(|part| part.elements.interpolations().next().is_some()) =>
            {
                (value, "This f-string produces a string", FixSafety::Unsafe)
            }
            ("str", Expr::Call(inner))
                if string_method(inner) && facts.nominal_instance(value, "builtins", "str") =>
            {
                (value, "This method returns str", FixSafety::Unsafe)
            }
            ("bool", _) if boolean_expression(checker, value) => (
                value,
                "This expression already returns bool",
                FixSafety::Safe,
            ),
            ("bool", _) if boolean_member(facts, value) => {
                (value, "This member has type bool", FixSafety::Unsafe)
            }
            _ => return,
        };
        report_conversion(checker, &RULE, call, value, (source, reason), safety);
    }

    fn float_input<'a>(
        checker: &Checker<'a>,
        call: &'a ExprCall,
    ) -> Option<(&'a Expr, &'static str)> {
        let facts = checker.facts()?;
        let attr = call.func.as_attribute_expr()?;
        let args = &call.arguments;
        if has_star_or_kw_spread(args)
            || args.keywords.iter().any(|kw| {
                matches!(
                    kw.arg.as_deref(),
                    Some("axis" | "level" | "dtype" | "out" | "keepdims" | "weights")
                )
            })
        {
            return None;
        }
        let member = facts.provider().library_member(&call.func, "numpy");
        let (input, statistic) = if let Some(ref member) = member {
            if !checker.resolves_unambiguously_to_module(&call.func, "numpy") {
                return None;
            }
            let statistic = match member.as_str() {
                "mean" | "median" | "std" | "var" | "nanmean" | "nanmedian" | "nanstd"
                | "nanvar"
                    if args.args.len() == 1 =>
                {
                    true
                }
                "percentile" | "quantile" | "nanpercentile" | "nanquantile"
                    if args.args.len() <= 2 =>
                {
                    let q = args.find_argument_value("q", 1)?;
                    if array_facts(facts, q).kind != ValueKind::Scalar {
                        return None;
                    }
                    true
                }
                "linalg.norm" | "sqrt" | "exp" | "expm1" | "log" | "log1p" | "log2" | "log10"
                    if args.args.len() == 1 =>
                {
                    false
                }
                _ => return None,
            };
            (args.find_positional(0)?, statistic)
        } else if args.args.is_empty()
            && matches!(attr.attr.as_str(), "mean" | "median" | "std" | "var")
        {
            (&*attr.value, true)
        } else {
            return None;
        };
        let array = array_facts(facts, input);
        if member.is_none() && array.kind != ValueKind::Array {
            return None;
        }
        if statistic && (array.float64 || matches!(array.dtype, ArrayDtype::Bool | ArrayDtype::Int))
        {
            return Some((
                input,
                "This statistic has a float64, integer or boolean input",
            ));
        }
        if !statistic
            && array.float64
            && (array.kind == ValueKind::Scalar || attr.attr.as_str() == "norm")
        {
            return Some((input, "This NumPy function has a float64 input"));
        }
        None
    }

    fn integer_result<'a>(facts: &FileFacts<'_, '_, 'a>, value: &'a Expr) -> bool {
        let base = match value {
            Expr::Call(call)
                if call
                    .func
                    .as_attribute_expr()
                    .is_some_and(|a| a.attr.as_str() == "nunique") =>
            {
                return facts.nominal_instance(value, "builtins", "int")
                    && call.func.as_attribute_expr().is_some_and(|a| {
                        facts
                            .provider()
                            .matches_probe(&a.value, ProbeId::PandasSeries)
                            .matched
                    });
            }
            Expr::Attribute(a) if matches!(a.attr.as_str(), "size" | "ndim") => &*a.value,
            Expr::Subscript(s) if array_facts(facts, &s.slice).dtype == ArrayDtype::Int => {
                let Some(a) = s
                    .value
                    .as_attribute_expr()
                    .filter(|a| a.attr.as_str() == "shape")
                else {
                    return false;
                };
                &*a.value
            }
            _ => return false,
        };
        (facts.nominal_instance(base, "numpy", "ndarray") && !facts.provider().is_shadowed("numpy"))
            || array_facts(facts, base).kind == ValueKind::Array
            || [ProbeId::PandasDataFrame, ProbeId::PandasSeries]
                .into_iter()
                .any(|probe| facts.provider().matches_probe(base, probe).matched)
    }

    fn string_method(call: &ExprCall) -> bool {
        call.func.as_attribute_expr().is_some_and(|a| {
            matches!(
                a.attr.as_str(),
                "isoformat"
                    | "strftime"
                    | "format"
                    | "join"
                    | "strip"
                    | "lstrip"
                    | "rstrip"
                    | "lower"
                    | "upper"
                    | "title"
                    | "casefold"
                    | "removeprefix"
                    | "removesuffix"
                    | "read_text"
                    | "decode"
                    | "hexdigest"
                    | "as_posix"
            )
        })
    }

    fn boolean_expression(checker: &Checker<'_>, value: &Expr) -> bool {
        match value {
            Expr::UnaryOp(op) => op.op == UnaryOp::Not,
            Expr::Compare(c) => c
                .ops
                .iter()
                .all(|op| matches!(op, CmpOp::In | CmpOp::NotIn | CmpOp::Is | CmpOp::IsNot)),
            Expr::Call(inner) => inner.func.as_name_expr().is_some_and(|name| {
                matches!(
                    name.id.as_str(),
                    "isinstance" | "issubclass" | "callable" | "any" | "all" | "hasattr"
                ) && checker.semantic().match_builtin_expr(&inner.func, &name.id)
            }),
            _ => false,
        }
    }

    fn boolean_member(facts: &FileFacts<'_, '_, '_>, value: &Expr) -> bool {
        match value {
            Expr::Call(inner)
                if inner.func.as_attribute_expr().is_some_and(|a| {
                    matches!(
                        a.attr.as_str(),
                        "startswith"
                            | "endswith"
                            | "exists"
                            | "is_file"
                            | "is_dir"
                            | "is_absolute"
                            | "isdigit"
                            | "isnumeric"
                            | "isalpha"
                            | "isidentifier"
                    )
                }) =>
            {
                facts.nominal_instance(value, "builtins", "bool")
            }
            Expr::Attribute(a)
                if matches!(
                    a.attr.as_str(),
                    "empty" | "is_unique" | "is_monotonic_increasing" | "is_monotonic_decreasing"
                ) =>
            {
                facts
                    .provider()
                    .matches_probe(&a.value, ProbeId::PandasSeries)
                    .matched
                    || (a.attr.as_str() == "empty"
                        && facts
                            .provider()
                            .matches_probe(&a.value, ProbeId::PandasDataFrame)
                            .matched)
            }
            _ => false,
        }
    }
}
