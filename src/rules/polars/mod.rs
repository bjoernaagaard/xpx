pub mod deprecated_in_polars;
pub mod polars_builtin_on_expr_or_series;
pub mod polars_categorical_vs_enum;
pub mod polars_collect_in_loop;
pub mod polars_dataframe_orient;
pub mod polars_expr_boolean_op;
pub mod polars_expr_mask_precedence;
pub mod polars_list_get_oob;
pub mod polars_map_elements_native;
pub mod polars_map_without_return_dtype;
pub mod polars_mixed_dtype_arithmetic;
pub mod polars_null_comparison;
pub mod polars_removed_cast;
pub mod polars_removed_parameter;
pub mod polars_row_lag_on_time_series;
pub mod polars_selector_coercion;
pub mod polars_sequential_with_columns;
pub mod polars_silent_dtype_coercion;
pub mod polars_sql_frame_globals;
pub mod polars_when_without_otherwise;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

#[cfg(feature = "typed")]
pub(super) fn check_typed_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.in_loop()
        && let Expr::Attribute(attr) = &*call.func
        && attr.attr.as_str() == "collect"
        && checker.is_rule_enabled(&polars_collect_in_loop::RULE)
    {
        polars_collect_in_loop::check(checker, call, &attr.value);
    }
    if checker.is_rule_enabled(&deprecated_in_polars::RULE) {
        deprecated_in_polars::check_call(checker, call);
    }
    if !call.arguments.is_empty() && checker.is_rule_enabled(&polars_removed_parameter::RULE) {
        polars_removed_parameter::check(checker, call);
    }
    if let Expr::Name(name) = &*call.func
        && matches!(name.id.as_str(), "len" | "sum" | "max" | "min" | "sorted")
        && checker.is_rule_enabled(&polars_builtin_on_expr_or_series::RULE)
    {
        polars_builtin_on_expr_or_series::check(checker, call, name);
    }
    let Expr::Attribute(attr) = &*call.func else {
        return;
    };
    match attr.attr.as_str() {
        "cast" if checker.is_rule_enabled(&polars_removed_cast::RULE) => {
            polars_removed_cast::check(checker, call, &attr.value);
        }
        "get" if checker.is_rule_enabled(&polars_list_get_oob::RULE) => {
            polars_list_get_oob::check(checker, call, &attr.value);
        }
        "with_columns" if checker.is_rule_enabled(&polars_sequential_with_columns::RULE) => {
            polars_sequential_with_columns::check(checker, call, &attr.value);
        }
        "map_elements" | "map_batches" => {
            if attr.attr.as_str() == "map_elements"
                && checker.is_rule_enabled(&polars_map_elements_native::RULE)
            {
                polars_map_elements_native::check(checker, call, &attr.value);
            }
            if checker.is_rule_enabled(&polars_map_without_return_dtype::RULE) {
                polars_map_without_return_dtype::check(checker, call, &attr.value);
            }
        }
        _ => {}
    }
}

#[cfg(feature = "typed")]
pub(super) fn check_typed_expr(checker: &mut Checker<'_>, expr: &Expr) {
    use ruff_python_ast::Operator;
    match expr {
        Expr::Attribute(attr) if checker.is_rule_enabled(&deprecated_in_polars::RULE) => {
            deprecated_in_polars::check(checker, expr, attr);
        }
        Expr::BoolOp(_) | Expr::UnaryOp(_)
            if checker.is_rule_enabled(&polars_expr_boolean_op::RULE) =>
        {
            polars_expr_boolean_op::check(checker, expr);
        }
        Expr::Compare(cmp)
            if cmp.ops.len() == 1 && checker.is_rule_enabled(&polars_null_comparison::RULE) =>
        {
            polars_null_comparison::check(checker, cmp);
        }
        Expr::Compare(cmp)
            if cmp.ops.len() > 1 && checker.is_rule_enabled(&polars_expr_mask_precedence::RULE) =>
        {
            polars_expr_mask_precedence::check(checker, cmp);
        }
        Expr::BinOp(bin) => match bin.op {
            Operator::BitOr | Operator::BitAnd | Operator::BitXor
                if checker.is_rule_enabled(&polars_selector_coercion::RULE) =>
            {
                polars_selector_coercion::check(checker, bin);
            }
            Operator::Add
            | Operator::Sub
            | Operator::Mult
            | Operator::Div
            | Operator::Mod
            | Operator::Pow
            | Operator::FloorDiv
                if checker.is_rule_enabled(&polars_mixed_dtype_arithmetic::RULE) =>
            {
                polars_mixed_dtype_arithmetic::check(checker, bin);
            }
            _ => {}
        },
        _ => {}
    }
}

pub const TYPED_RULES: &[&RuleMeta] = &[
    &polars_collect_in_loop::RULE,
    &deprecated_in_polars::RULE,
    &polars_builtin_on_expr_or_series::RULE,
    &polars_expr_boolean_op::RULE,
    &polars_expr_mask_precedence::RULE,
    &polars_list_get_oob::RULE,
    &polars_map_elements_native::RULE,
    &polars_map_without_return_dtype::RULE,
    &polars_mixed_dtype_arithmetic::RULE,
    &polars_null_comparison::RULE,
    &polars_removed_cast::RULE,
    &polars_removed_parameter::RULE,
    &polars_selector_coercion::RULE,
    &polars_sequential_with_columns::RULE,
];

pub const RULES: &[&RuleMeta] = &[
    &polars_when_without_otherwise::RULE,
    &polars_sql_frame_globals::RULE,
    &polars_dataframe_orient::RULE,
    &polars_categorical_vs_enum::RULE,
    &polars_row_lag_on_time_series::RULE,
    &polars_silent_dtype_coercion::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_rule_enabled(&polars_sql_frame_globals::RULE)
        && is_polars(checker, &call.func, "sql")
    {
        polars_sql_frame_globals::check(checker, call);
    }
    if checker.is_rule_enabled(&polars_dataframe_orient::RULE)
        && is_polars(checker, &call.func, "DataFrame")
    {
        polars_dataframe_orient::check(checker, call);
    }
    if checker.is_rule_enabled(&polars_categorical_vs_enum::RULE)
        && is_polars(checker, &call.func, "Series")
    {
        polars_categorical_vs_enum::check(checker, call);
    }
    if let Expr::Attribute(attr) = call.func.as_ref() {
        let name = attr.attr.as_str();
        if name == "then" && checker.is_rule_enabled(&polars_when_without_otherwise::RULE) {
            polars_when_without_otherwise::check(checker, call, &attr.value);
        }
        if name == "cast" {
            polars_silent_dtype_coercion::check(checker, call);
        } else if polars_row_lag_on_time_series::is_lag_method(name)
            || polars_row_lag_on_time_series::is_rolling_method(name)
        {
            polars_row_lag_on_time_series::check(checker, call);
        }
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

#[cfg(feature = "typed")]
mod typed {
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Arguments, CmpOp, Expr, ExprBinOp, ExprCompare, Number, Operator};
    use ruff_text_size::Ranged;

    use ty_python_semantic::types::Type;

    use super::{Checker, is_polars};
    use crate::diagnostic::{Evidence, Fact};
    use crate::edits::{expression_edit, has_continuation_on_range_lines, in_debug_field};
    use crate::types::{TypeEvidence, TypeProvider, TypeUncertainty};

    pub const ELEMENT: &[&str] = &["Expr", "Series"];
    pub const FRAME: &[&str] = &["DataFrame", "LazyFrame"];

    /// Every union arm must be a concrete Polars instance. A subclass may
    /// override the method (and still be assignable to the nominal probe).
    pub fn instances(
        checker: &Checker<'_>,
        receiver: &Expr,
        allowed: &[&str],
    ) -> Option<Vec<Evidence>> {
        let provider = checker.facts()?.provider();
        let (classes, uncertainty) = provider.nominal_fqns(receiver);
        if uncertainty != TypeUncertainty::None
            || classes.is_empty()
            || classes.iter().any(|class| {
                class.module.split('.').next() != Some("polars")
                    || !allowed.contains(&class.name.as_str())
            })
            || provider.is_shadowed("polars")
        {
            return None;
        }
        let ty = TypeEvidence::matched_with(classes, provider.display_type(receiver), None);
        let mut evidence = vec![Evidence::new(receiver.range(), Fact::Type(ty))];
        if let Expr::Attribute(attr) = receiver
            && let Some(origin) = provider.workspace_symbol(attr)
        {
            evidence.push(origin);
        }
        Some(evidence)
    }

    pub fn member_name<'a, 'src: 'a>(checker: &Checker<'src>, expr: &'a Expr) -> Option<&'a str> {
        let name = checker.semantic().resolve_qualified_name(expr)?;
        let ["polars", member] = name.segments() else {
            return None;
        };
        checker
            .resolves_unambiguously_to_module(expr, "polars")
            .then_some(*member)
    }

    /// Cite the actual module for qualified uses, or the callable for a
    /// from-import. A removed member need not exist in current type stubs.
    pub fn member_evidence(
        checker: &Checker<'_>,
        expr: &Expr,
        member: &str,
    ) -> Option<Vec<Evidence>> {
        let facts = checker.facts()?;
        let provider = facts.provider();
        let subject = match expr {
            Expr::Attribute(attr)
                if provider.library_member(expr, "polars").as_deref() == Some(member) =>
            {
                &*attr.value
            }
            Expr::Name(_)
                if !provider.is_shadowed("polars")
                    && matches!(
                        provider.inferred_type(expr),
                        Some(Type::FunctionLiteral(_) | Type::Callable(_) | Type::ClassLiteral(_))
                    ) =>
            {
                expr
            }
            _ => return None,
        };
        let ty = TypeEvidence::matched_with(vec![], Some(provider.display_type(subject)?), None);
        Some(vec![Evidence::new(subject.range(), Fact::Type(ty))])
    }

    pub fn has_trivia(checker: &Checker<'_>, args: &Arguments) -> bool {
        checker.indexer().comment_ranges().intersects(args.range())
            || has_continuation_on_range_lines(checker, args.range())
    }

    pub fn targets_since(checker: &Checker<'_>, release: &[u64]) -> bool {
        checker.config().targets.get("polars").map_or_else(
            || checker.targets_since("polars", release),
            |target| target >= &pep440_rs::Version::new(release),
        )
    }

    /// The variant's replacement floor may downgrade a safe candidate.
    /// No target can promote an edit that changes the exposed source text.
    pub fn migration_fix(checker: &Checker<'_>, edit: Edit) -> Fix {
        let semantic = checker.semantic();
        if (semantic.in_annotation() && semantic.future_annotations_or_stub())
            || in_debug_field(checker, edit.range())
            || checker
                .facts()
                .is_none_or(crate::types::FileFacts::has_polars_api_write)
        {
            return Fix::unsafe_edit(edit);
        }
        Fix::safe_edit(edit)
    }

    pub fn method_fix(
        checker: &Checker<'_>,
        expr: impl Ranged,
        receiver: &Expr,
        method: &str,
    ) -> Option<Fix> {
        if checker.indexer().comment_ranges().intersects(expr.range()) {
            return None;
        }
        let value = checker.slice(receiver);
        let replacement = match receiver {
            Expr::Name(_) | Expr::Call(_) | Expr::Attribute(_) | Expr::Subscript(_) => {
                format!("{value}.{method}()")
            }
            _ => format!("({value}).{method}()"),
        };
        Some(Fix::unsafe_edit(expression_edit(
            checker,
            expr.range(),
            replacement,
        )))
    }

    pub fn mask_operator(expr: &Expr) -> Option<&ExprBinOp> {
        expr.as_bin_op_expr().filter(|bin| {
            matches!(
                bin.op,
                Operator::BitAnd | Operator::BitOr | Operator::BitXor
            )
        })
    }

    pub fn comparison_evidence(checker: &Checker<'_>, cmp: &ExprCompare) -> Option<Vec<Evidence>> {
        if !cmp.ops.iter().all(|op| {
            matches!(
                op,
                CmpOp::Eq | CmpOp::NotEq | CmpOp::Gt | CmpOp::GtE | CmpOp::Lt | CmpOp::LtE
            )
        }) {
            return None;
        }
        let element = |expr: &Expr| match expr {
            Expr::Name(_) | Expr::Call(_) => instances(checker, expr, ELEMENT),
            _ => None,
        };
        cmp.operands.iter().find_map(|operand| {
            if let Some(bin) = mask_operator(operand) {
                element(&bin.left).or_else(|| element(&bin.right))
            } else {
                element(operand)
            }
        })
    }

    #[derive(PartialEq, Eq, Clone, Copy)]
    pub enum LiteralKind {
        Text,
        Integer,
        Float,
    }

    pub fn scalar(expr: &Expr) -> Option<LiteralKind> {
        match expr {
            Expr::StringLiteral(_) => Some(LiteralKind::Text),
            Expr::NumberLiteral(n) => match n.value {
                Number::Int(_) => Some(LiteralKind::Integer),
                Number::Float(_) => Some(LiteralKind::Float),
                Number::Complex { .. } => None,
            },
            _ => None,
        }
    }

    /// Only a nonempty first-argument list with no dtype or values
    /// override tells us the Series dtype from the literal itself.
    pub fn literal_series(checker: &Checker<'_>, expr: &Expr) -> Option<LiteralKind> {
        let call = expr.as_call_expr()?;
        let Expr::List(list) = call.arguments.args.first()? else {
            return None;
        };
        if !is_polars(checker, &call.func, "Series")
            || call
                .arguments
                .keywords
                .iter()
                .any(|k| matches!(k.arg.as_deref(), None | Some("dtype" | "values")))
        {
            return None;
        }
        let mut kind = scalar(list.elts.first()?)?;
        for item in &list.elts[1..] {
            let other = scalar(item)?;
            if other != kind {
                if kind == LiteralKind::Text || other == LiteralKind::Text {
                    return None;
                }
                kind = LiteralKind::Float;
            }
        }
        Some(kind)
    }
}

fn is_polars(checker: &Checker<'_>, expr: &Expr, member: &str) -> bool {
    checker
        .semantic()
        .matches_qualified_name(expr, &["polars", member])
        && checker.resolves_unambiguously_to_module(expr, "polars")
}
