pub mod almost_equal_assert;
pub mod append_flattens;
pub mod arange_float_step;
pub mod argument_in_wrong_slot;
pub mod array_construction;
pub mod array_default_argument;
pub mod array_truth_value;
pub mod assert_on_arrays;
pub mod axis_reduce_loop;
pub mod builtin_on_array;
pub mod char_module;
pub mod clock_seed;
pub mod compare_reductions;
pub mod compare_to_nan;
pub mod count_nonzero;
pub mod deprecated_in_numpy_2;
pub mod dot_on_matrices;
pub mod eig_on_symmetric;
pub mod einsum_optimize;
pub mod element_loop;
pub mod expm1_log1p;
pub mod file_roundtrip;
pub mod growth_in_loop;
pub mod indexed_sum_loop;
pub mod int_mask_as_index;
pub mod inv_then_multiply;
pub mod iterator_to_array;
pub mod legacy_polynomial;
pub mod legacy_random;
pub mod legacy_testing_helper;
pub mod log_of_det;
pub mod log_of_product;
pub mod logaddexp;
pub mod manual_covariance;
pub mod mask_operator_precedence;
pub mod mask_per_label;
pub mod matmul_diagonal;
pub mod mergesort_kind;
pub mod nan_to_int;
pub mod needless_copy;
pub mod nonuniform_central_difference;
pub mod norm_by_hand;
pub mod numpy_import_alias;
pub mod per_value_comprehension;
pub mod percentile_of_fraction;
pub mod positional_tolerance;
pub mod power_half;
pub mod printoptions_restore;
pub mod randint_single_value;
pub mod random_draw_loop;
pub mod read_uninitialized;
pub mod recurrence_loop;
pub mod reduce_last;
pub mod removed_in_numpy_2;
pub mod result_discarded;
pub mod result_is_none;
pub mod rng_in_loop;
pub mod running_sum_loop;
pub mod same_kind_real_check;
pub mod slice_fill_loop;
pub mod sliding_window_loop;
pub mod sort_then_select;
pub mod stick_breaking_loop;
pub mod sum_of_products;
pub mod unpackbits_popcount;
pub mod vecdot;
pub mod weighted_quantile_method;
pub mod where_shortcut;
pub mod where_tuple_length;
pub mod write_to_copy;

use std::borrow::Cow;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_python_semantic::Imported;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::{
    ImportEdit, ImportTarget, has_only_dead_star_imports, has_valid_import_binding, resolve_import,
};
use crate::registry::{FixSafety, RuleMeta};

#[cfg(feature = "typed")]
pub(super) fn check_typed_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(attr) = &*call.func else {
        if matches!(&*call.func, Expr::Name(name) if name.id == "sum")
            && checker.is_rule_enabled(&indexed_sum_loop::RULE)
        {
            indexed_sum_loop::check(checker, call);
        }
        return;
    };
    match attr.attr.as_str() {
        "diag" | "diagonal" | "trace" if checker.is_rule_enabled(&matmul_diagonal::RULE) => {
            matmul_diagonal::check(checker, call, attr);
        }
        "einsum" if checker.is_rule_enabled(&einsum_optimize::RULE) => {
            einsum_optimize::check(checker, call);
        }
        "sqrt" if checker.is_rule_enabled(&norm_by_hand::RULE) => {
            norm_by_hand::check(checker, call);
        }
        "sum" | "mean" if checker.is_rule_enabled(&sum_of_products::RULE) => {
            sum_of_products::check(checker, call);
        }
        "argsort" if checker.is_rule_enabled(&sort_then_select::RULE) => {
            sort_then_select::check_ranks(checker, call);
        }
        "where" if checker.is_rule_enabled(&where_shortcut::RULE) => {
            where_shortcut::check(checker, call);
        }
        _ => {}
    }
}

pub const TYPED_RULES: &[&RuleMeta] = &[
    &einsum_optimize::RULE,
    &indexed_sum_loop::RULE,
    &matmul_diagonal::RULE,
    &norm_by_hand::RULE,
    &sort_then_select::RULE,
    &sum_of_products::RULE,
    &where_shortcut::RULE,
];

pub const RULES: &[&RuleMeta] = &[
    &almost_equal_assert::RULE,
    &append_flattens::RULE,
    &arange_float_step::RULE,
    &argument_in_wrong_slot::RULE,
    &array_construction::RULE,
    &array_default_argument::RULE,
    &array_truth_value::RULE,
    &assert_on_arrays::RULE,
    &axis_reduce_loop::RULE,
    &builtin_on_array::RULE,
    &char_module::RULE,
    &clock_seed::RULE,
    &compare_reductions::RULE,
    &compare_to_nan::RULE,
    &count_nonzero::RULE,
    &deprecated_in_numpy_2::RULE,
    &dot_on_matrices::RULE,
    &eig_on_symmetric::RULE,
    &element_loop::RULE,
    &expm1_log1p::RULE,
    &file_roundtrip::RULE,
    &growth_in_loop::RULE,
    &int_mask_as_index::RULE,
    &inv_then_multiply::RULE,
    &iterator_to_array::RULE,
    &legacy_polynomial::RULE,
    &legacy_random::RULE,
    &legacy_testing_helper::RULE,
    &log_of_det::RULE,
    &log_of_product::RULE,
    &logaddexp::RULE,
    &manual_covariance::RULE,
    &mask_operator_precedence::RULE,
    &mask_per_label::RULE,
    &mergesort_kind::RULE,
    &nan_to_int::RULE,
    &needless_copy::RULE,
    &nonuniform_central_difference::RULE,
    &numpy_import_alias::RULE,
    &per_value_comprehension::RULE,
    &percentile_of_fraction::RULE,
    &positional_tolerance::RULE,
    &power_half::RULE,
    &printoptions_restore::RULE,
    &randint_single_value::RULE,
    &random_draw_loop::RULE,
    &read_uninitialized::RULE,
    &recurrence_loop::RULE,
    &reduce_last::RULE,
    &removed_in_numpy_2::RULE,
    &result_discarded::RULE,
    &result_is_none::RULE,
    &rng_in_loop::RULE,
    &running_sum_loop::RULE,
    &same_kind_real_check::RULE,
    &slice_fill_loop::RULE,
    &sliding_window_loop::RULE,
    &stick_breaking_loop::RULE,
    &unpackbits_popcount::RULE,
    &vecdot::RULE,
    &weighted_quantile_method::RULE,
    &where_tuple_length::RULE,
    &write_to_copy::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[
    (
        "numpy/slice-fill-loop",
        "The sample loop header contains a comment that replacing the loop would discard.",
    ),
    (
        "numpy/recurrence-loop",
        "The cumulative loop has a header comment and the other sample has a different filter input.",
    ),
    (
        "numpy/random-draw-loop",
        "The sample loop headers contain comments that a batch replacement would remove.",
    ),
    (
        "numpy/numpy-import-alias",
        "The sample already binds np, and wildcard imports require identifying which names came from NumPy.",
    ),
];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[
    (
        "numpy/indexed-sum-loop",
        FixSafety::Unsafe,
        "Advanced indexing and NumPy reduction can change bounds errors, accumulation order, and the result type of an empty sum.",
    ),
    (
        "numpy/char-module",
        FixSafety::Unsafe,
        "numpy.strings was added in NumPy 2.0. Rewriting numpy.char breaks older installations.",
    ),
    (
        "numpy/numpy-import-alias",
        FixSafety::Mixed,
        "Module-level import aliases may be imported by other modules, so renaming them at module \
         scope is unsafe; function-local renames remain safe.",
    ),
    (
        "numpy/removed-in-numpy-2",
        FixSafety::Mixed,
        "`np.exceptions.*` (NumPy 1.25), `np.trapezoid` and `np.lib.array_utils.byte_bounds` \
         (NumPy 2.0), and `method=` on quantile/percentile (NumPy 1.22) raise on older NumPy \
         releases, so those edits are unsafe alongside version-independent safe edits.",
    ),
];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if let Stmt::For(f) = stmt
        && checker.is_rule_enabled(&random_draw_loop::RULE)
    {
        random_draw_loop::check(checker, f);
    }
    if let Stmt::For(f) = stmt
        && checker.is_rule_enabled(&recurrence_loop::RULE)
    {
        recurrence_loop::check(checker, f);
    }
    if let Stmt::For(f) = stmt
        && checker.is_rule_enabled(&running_sum_loop::RULE)
    {
        running_sum_loop::check(checker, f);
    }
    if let Stmt::For(f) = stmt
        && checker.is_rule_enabled(&slice_fill_loop::RULE)
    {
        slice_fill_loop::check(checker, f);
    }
    if let Stmt::For(f) = stmt
        && checker.is_rule_enabled(&sliding_window_loop::RULE)
    {
        sliding_window_loop::check(checker, f);
    }
    if let Stmt::For(f) = stmt
        && checker.is_rule_enabled(&stick_breaking_loop::RULE)
    {
        stick_breaking_loop::check(checker, f);
    }
    if let Stmt::FunctionDef(func) = stmt
        && checker.is_rule_enabled(&array_default_argument::RULE)
    {
        array_default_argument::check(checker, func);
    }
    if let Stmt::Assert(assertion) = stmt
        && checker.is_rule_enabled(&assert_on_arrays::RULE)
    {
        assert_on_arrays::check(checker, assertion);
    }
    let in_compat = checker
        .semantic()
        .current_statements()
        .any(deprecated_in_numpy_2::compat_statement);
    let deprecated = checker.is_rule_enabled(&deprecated_in_numpy_2::RULE) && !in_compat;
    let removed = checker.is_rule_enabled(&removed_in_numpy_2::RULE) && !in_compat;
    let random = checker.is_rule_enabled(&legacy_random::RULE);
    if deprecated {
        deprecated_in_numpy_2::check(checker, stmt);
    }
    if removed {
        removed_in_numpy_2::check(checker, stmt);
    }
    if matches!(stmt, Stmt::For(_) | Stmt::While(_)) && checker.is_rule_enabled(&element_loop::RULE)
    {
        element_loop::check(checker, stmt);
    }
    if checker.in_loop()
        && let Stmt::Assign(assign) = stmt
        && checker.is_rule_enabled(&growth_in_loop::RULE)
    {
        growth_in_loop::check(checker, assign);
    }
    if random {
        legacy_random::check(checker, stmt);
    }
    if matches!(stmt, Stmt::Import(_) | Stmt::ImportFrom(_))
        && checker.is_rule_enabled(&numpy_import_alias::RULE)
    {
        numpy_import_alias::check(checker, stmt);
    }
}

fn in_numpy_compat_context(checker: &Checker<'_>) -> bool {
    checker
        .semantic()
        .current_statements()
        .any(deprecated_in_numpy_2::compat_statement)
        || checker
            .semantic()
            .current_expressions()
            .any(|e| matches!(e, Expr::If(i) if deprecated_in_numpy_2::compat_expr(&i.test)))
}

#[inline]
pub fn check_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    #[cfg(feature = "typed")]
    if let Expr::Subscript(sub) = expr
        && checker.is_typed_pack_active(crate::registry::Pack::Numpy)
        && checker.facts().is_some()
    {
        if checker.is_rule_enabled(&sort_then_select::RULE) {
            sort_then_select::check(checker, sub);
        }
        if checker.is_rule_enabled(&where_shortcut::RULE) {
            where_shortcut::check_positions(checker, sub);
        }
    }
    if let Expr::Subscript(sub) = expr
        && checker.is_rule_enabled(&reduce_last::RULE)
    {
        reduce_last::check(checker, sub);
    }
    if matches!(expr, Expr::Call(_) | Expr::BinOp(_))
        && checker.is_rule_enabled(&array_construction::RULE)
    {
        array_construction::check(checker, expr);
    }
    if let Expr::Subscript(sub) = expr
        && checker.is_rule_enabled(&array_truth_value::RULE)
    {
        array_truth_value::check(checker, sub);
    }
    if let Expr::Compare(comparison) = expr
        && checker.is_rule_enabled(&compare_reductions::RULE)
    {
        compare_reductions::check(checker, comparison);
    }
    if let Expr::Compare(comparison) = expr
        && checker.is_rule_enabled(&compare_to_nan::RULE)
    {
        compare_to_nan::check(checker, comparison);
    }
    if matches!(expr, Expr::Call(_) | Expr::BinOp(_)) && checker.is_rule_enabled(&expm1_log1p::RULE)
    {
        expm1_log1p::check(checker, expr);
    }
    if matches!(expr, Expr::UnaryOp(_) | Expr::Subscript(_))
        && checker.is_rule_enabled(&int_mask_as_index::RULE)
    {
        int_mask_as_index::check(checker, expr);
    }
    if matches!(expr, Expr::Call(_) | Expr::BinOp(_))
        && checker.is_rule_enabled(&inv_then_multiply::RULE)
    {
        inv_then_multiply::check(checker, expr);
    }
    if matches!(expr, Expr::Call(_) | Expr::BinOp(_)) && checker.is_rule_enabled(&logaddexp::RULE) {
        logaddexp::check(checker, expr);
    }
    if let Expr::BinOp(div) = expr
        && div.op == ruff_python_ast::Operator::Div
        && checker.is_rule_enabled(&manual_covariance::RULE)
    {
        manual_covariance::check(checker, div);
    }
    if let Expr::Compare(c) = expr
        && checker.is_rule_enabled(&mask_operator_precedence::RULE)
    {
        mask_operator_precedence::check(checker, c);
    }
    if matches!(expr, Expr::ListComp(_) | Expr::Name(_))
        && checker.is_rule_enabled(&mask_per_label::RULE)
    {
        mask_per_label::check(checker, expr);
    }
    if let Expr::BinOp(div) = expr
        && div.op == ruff_python_ast::Operator::Div
        && checker.is_rule_enabled(&nonuniform_central_difference::RULE)
    {
        nonuniform_central_difference::check(checker, div);
    }
    if let Expr::Subscript(sub) = expr
        && checker.is_rule_enabled(&write_to_copy::RULE)
    {
        write_to_copy::check(checker, sub);
    }
}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !in_numpy_compat_context(checker) {
        if checker.is_rule_enabled(&deprecated_in_numpy_2::RULE) {
            deprecated_in_numpy_2::call(checker, call);
        }
        if checker.is_rule_enabled(&removed_in_numpy_2::RULE) {
            removed_in_numpy_2::call(checker, call);
        }
    }
    if checker.is_rule_enabled(&legacy_random::RULE) {
        legacy_random::call(checker, call);
    }
    let name = match call.func.as_ref() {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(a) => a.attr.as_str(),
        _ => return,
    };
    if matches!(
        name,
        "assert_almost_equal" | "assert_array_almost_equal" | "assert_approx_equal"
    ) && checker.is_rule_enabled(&almost_equal_assert::RULE)
    {
        almost_equal_assert::check(checker, call, name);
    }
    if matches!(name, "append" | "insert") && checker.is_rule_enabled(&append_flattens::RULE) {
        append_flattens::check(checker, call);
    }
    if name == "arange" && checker.is_rule_enabled(&arange_float_step::RULE) {
        arange_float_step::check(checker, call);
    }
    if matches!(
        name,
        "zeros"
            | "ones"
            | "empty"
            | "full"
            | "reshape"
            | "vstack"
            | "hstack"
            | "dstack"
            | "column_stack"
            | "concatenate"
            | "stack"
            | "random"
            | "random_sample"
            | "rand"
            | "randn"
            | "linspace"
            | "quantile"
            | "nanquantile"
    ) && checker.is_rule_enabled(&argument_in_wrong_slot::RULE)
    {
        argument_in_wrong_slot::check(checker, call, name);
    }
    if checker.in_loop()
        && (axis_reduce_loop::reduction(name) || matches!(name, "norm" | "corrcoef"))
        && checker.is_rule_enabled(&axis_reduce_loop::RULE)
    {
        axis_reduce_loop::check(checker, call, name);
    }
    if matches!(name, "min" | "max" | "sum" | "sorted" | "list")
        && checker.is_rule_enabled(&builtin_on_array::RULE)
    {
        builtin_on_array::check(checker, call, name);
    }
    if matches!(
        name,
        "seed" | "default_rng" | "RandomState" | "SeedSequence"
    ) && checker.is_rule_enabled(&clock_seed::RULE)
    {
        clock_seed::check(checker, call, name);
    }
    if matches!(name, "sum" | "len") && checker.is_rule_enabled(&count_nonzero::RULE) {
        count_nonzero::check(checker, call, name);
    }
    check_array_calls(checker, call, name);
    check_numeric_calls(checker, call, name);
}

fn check_numeric_calls(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if matches!(name, "sum" | "count_nonzero")
        && checker.is_rule_enabled(&unpackbits_popcount::RULE)
    {
        unpackbits_popcount::check(checker, call, name);
    }
    if name == "sum" && checker.is_rule_enabled(&vecdot::RULE) {
        vecdot::check(checker, call);
    }
    if name == "log" && checker.is_rule_enabled(&log_of_det::RULE) {
        log_of_det::check(checker, call);
    }
    if name == "log" && checker.is_rule_enabled(&log_of_product::RULE) {
        log_of_product::check(checker, call);
    }
    if matches!(name, "sort" | "argsort") && checker.is_rule_enabled(&mergesort_kind::RULE) {
        mergesort_kind::check(checker, call);
    }
    if name == "astype" && checker.is_rule_enabled(&nan_to_int::RULE) {
        nan_to_int::check(checker, call);
    }
    if matches!(name, "flatten" | "astype" | "copy")
        && checker.is_rule_enabled(&needless_copy::RULE)
    {
        needless_copy::check(checker, call, name);
    }
    if matches!(name, "array" | "asarray" | "map")
        && checker.is_rule_enabled(&per_value_comprehension::RULE)
    {
        per_value_comprehension::check(checker, call, name);
    }
    if matches!(name, "percentile" | "nanpercentile")
        && checker.is_rule_enabled(&percentile_of_fraction::RULE)
    {
        percentile_of_fraction::check(checker, call, name);
    }
    if matches!(name, "isclose" | "allclose")
        && checker.is_rule_enabled(&positional_tolerance::RULE)
    {
        positional_tolerance::check(checker, call);
    }
    if name == "power" && checker.is_rule_enabled(&power_half::RULE) {
        power_half::check(checker, call);
    }
    if name == "set_printoptions" && checker.is_rule_enabled(&printoptions_restore::RULE) {
        printoptions_restore::check(checker, call);
    }
    if matches!(name, "randint" | "integers")
        && checker.is_rule_enabled(&randint_single_value::RULE)
    {
        randint_single_value::check(checker, call, name);
    }
    if matches!(
        name,
        "quantile" | "percentile" | "nanquantile" | "nanpercentile"
    ) && checker.is_rule_enabled(&weighted_quantile_method::RULE)
    {
        weighted_quantile_method::check(checker, call, name);
    }
    if matches!(name, "len" | "where" | "nonzero")
        && checker.is_rule_enabled(&where_tuple_length::RULE)
    {
        where_tuple_length::check(checker, call, name);
    }
}

fn check_array_calls(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if matches!(name, "empty" | "empty_like") && checker.is_rule_enabled(&read_uninitialized::RULE)
    {
        read_uninitialized::check(checker, call, name);
    }
    if call.func.is_attribute_expr() && checker.is_rule_enabled(&result_discarded::RULE) {
        result_discarded::check(checker, call, name);
    }
    if matches!(
        name,
        "sort"
            | "fill"
            | "fill_diagonal"
            | "copyto"
            | "put"
            | "place"
            | "putmask"
            | "put_along_axis"
            | "shuffle"
            | "at"
    ) && checker.is_rule_enabled(&result_is_none::RULE)
    {
        result_is_none::check(checker, call, name);
    }
    if name == "default_rng" && checker.in_loop() && checker.is_rule_enabled(&rng_in_loop::RULE) {
        rng_in_loop::check(checker, call);
    }
    if name == "astype" && checker.is_rule_enabled(&same_kind_real_check::RULE) {
        same_kind_real_check::check(checker, call);
    }

    if name == "dot" && checker.is_rule_enabled(&dot_on_matrices::RULE) {
        dot_on_matrices::check(checker, call);
    }
    if matches!(name, "eig" | "eigvals") && checker.is_rule_enabled(&eig_on_symmetric::RULE) {
        eig_on_symmetric::check(checker, call, name);
    }
    if matches!(name, "loadtxt" | "genfromtxt" | "fromfile")
        && checker.is_rule_enabled(&file_roundtrip::RULE)
    {
        file_roundtrip::check(checker, call, name);
    }
    if iterator_to_array::accepts(name) && checker.is_rule_enabled(&iterator_to_array::RULE) {
        iterator_to_array::check(checker, call, name);
    }
    if matches!(
        name,
        "polyfit"
            | "poly1d"
            | "polyval"
            | "roots"
            | "poly"
            | "polyder"
            | "polyint"
            | "polyadd"
            | "polysub"
            | "polymul"
            | "polydiv"
    ) && checker.is_rule_enabled(&legacy_polynomial::RULE)
    {
        legacy_polynomial::check(checker, call, name);
    }
    if matches!(name, "assert_" | "assert_raises" | "assert_raises_regex")
        && checker.is_rule_enabled(&legacy_testing_helper::RULE)
    {
        legacy_testing_helper::check(checker, call, name);
    }
}

#[inline]
pub fn check_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    if !in_numpy_compat_context(checker) {
        let parent = checker.semantic().current_expression_parent();
        if checker.is_rule_enabled(&deprecated_in_numpy_2::RULE) {
            deprecated_in_numpy_2::attribute(checker, attr, parent);
        }
        if checker.is_rule_enabled(&removed_in_numpy_2::RULE) {
            removed_in_numpy_2::attribute(checker, attr, parent);
        }
    }
    if matches!(&*attr.value,Expr::Attribute(a) if a.attr.as_str()=="char")
        && checker.is_rule_enabled(&char_module::RULE)
    {
        char_module::check(checker, attr);
    }
}

fn resolves_to(checker: &Checker<'_>, expr: &Expr, module: &str) -> bool {
    if checker.resolves_unambiguously_to_module(expr, module) {
        return true;
    }
    let semantic = checker.semantic();
    let mut head = expr;
    while let Expr::Attribute(a) = head {
        head = &a.value;
    }
    let Expr::Name(name) = head else {
        return false;
    };
    for sid in semantic.scopes.ancestor_ids(semantic.scope_id) {
        let ancestor = &semantic.scopes[sid];
        match ancestor.kind {
            ruff_python_semantic::ScopeKind::Generator { .. } => {
                if ancestor.get(name.id.as_str()).is_some() {
                    return false;
                }
            }
            ruff_python_semantic::ScopeKind::Function(_)
            | ruff_python_semantic::ScopeKind::Lambda(_) => {
                if ancestor.get(name.id.as_str()).is_some() {
                    return false;
                }
                break;
            }
            _ => break,
        }
    }
    let Some(id) = semantic.resolve_name(name) else {
        return false;
    };
    let scope = semantic.global_scope();
    scope.get(name.id.as_str()) == Some(id)
        && scope.get_all(name.id.as_str()).all(|bid| {
            semantic.rebinding_scopes(bid).is_none()
                && semantic.binding(bid).as_any_import().is_some_and(|import| {
                    import.qualified_name().segments().first() == Some(&module)
                })
        })
        && has_only_dead_star_imports(checker)
}

fn imported_as(checker: &Checker<'_>, name: &str, path: &[&str]) -> bool {
    let semantic = checker.semantic();
    let at = semantic
        .current_expression()
        .map_or_else(|| semantic.current_statement().start(), Ranged::start);
    has_valid_import_binding(checker, name, path, at)
}

fn has_comment(checker: &Checker<'_>, node: impl Ranged) -> bool {
    checker.indexer().comment_ranges().intersects(node.range())
}

fn numpy_attr<'a>(checker: &Checker<'_>, expr: &'a Expr) -> Option<&'a ExprAttribute> {
    let Expr::Attribute(attr) = expr else {
        return None;
    };
    (resolves_to(checker, &attr.value, "numpy")
        && checker
            .semantic()
            .matches_qualified_name(&attr.value, &["numpy"]))
    .then_some(attr)
}

#[cfg(feature = "typed")]
fn verified_numpy_attr<'a>(checker: &Checker<'_>, call: &'a ExprCall) -> Option<&'a ExprAttribute> {
    let attr = numpy_attr(checker, &call.func)?;
    (checker
        .facts()?
        .provider()
        .library_member(&call.func, "numpy")?
        == attr.attr.as_str())
    .then_some(attr)
}

#[cfg(feature = "typed")]
fn numpy_evidence(node: impl Ranged, summary: impl Into<String>) -> crate::diagnostic::Evidence {
    use crate::diagnostic::{Evidence, Fact};
    use crate::types::TypeEvidence;
    Evidence::new(
        node.range(),
        Fact::Type(TypeEvidence::matched_with(
            vec![],
            Some(summary.into()),
            None,
        )),
    )
}

#[cfg(feature = "typed")]
fn numpy_edit(
    checker: &Checker<'_>,
    range: ruff_text_size::TextRange,
    text: String,
    exact: bool,
) -> Option<ruff_diagnostics::Fix> {
    use crate::edits::{expression_edit, in_f_string};
    use ruff_diagnostics::Fix;
    if has_comment(checker, range)
        || in_f_string(checker)
        || (checker.semantic().in_annotation() && checker.semantic().future_annotations_or_stub())
        || checker.facts()?.has_numpy_member_assignment()
    {
        return None;
    }
    let edit = expression_edit(checker, range, text);
    Some(if exact {
        Fix::safe_edit(edit)
    } else {
        Fix::unsafe_edit(edit)
    })
}

#[cfg(feature = "typed")]
fn square_operand<'a>(checker: &Checker<'_>, expr: &'a Expr) -> Option<&'a Expr> {
    match expr {
        Expr::BinOp(op)
            if op.op == ruff_python_ast::Operator::Pow && checker.slice(&*op.right) == "2" =>
        {
            Some(&op.left)
        }
        Expr::Call(call) if verified_numpy_attr(checker, call)?.attr.as_str() == "square" => {
            one_arg(call)
        }
        _ => None,
    }
}

// A chained assignment can expose the same storage under another name.
#[cfg(feature = "typed")]
fn exact_shape<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<Vec<u64>> {
    let name = expr.as_name_expr()?;
    let semantic = checker.semantic();
    let binding = semantic.binding(semantic.only_binding(name)?);
    let stmt = binding.statement(semantic)?.as_assign_stmt()?;
    if stmt.targets.len() != 1 || !stmt.targets[0].is_name_expr() {
        return None;
    }
    let use_site = semantic.current_expression()?.range();
    // Even an otherwise read-only operation can hand an array to a user
    // implementation of __array_function__. Allow only metadata reads before use.
    if binding.references().any(|id| {
        let reference = semantic.reference(id);
        reference.start() < use_site.start()
            && !matches!(
                reference.expression_id()
                    .and_then(|expr| semantic.parent_expression_id(expr))
                    .and_then(|parent| semantic.expression(parent)),
                Some(Expr::Attribute(attr)) if matches!(attr.attr.as_str(), "ndim" | "size")
            )
    }) {
        return None;
    }
    crate::types::numpy_facts::small_binary_array(checker.facts()?, name, &stmt.value, use_site)
}

fn argument_range(
    checker: &Checker<'_>,
    expr: &Expr,
    args: &ruff_python_ast::Arguments,
) -> ruff_text_size::TextRange {
    ruff_python_ast::token::parenthesized_range(expr.into(), args.into(), checker.tokens())
        .unwrap_or_else(|| expr.range())
}

fn elementwise_comparison(c: &ruff_python_ast::ExprCompare) -> bool {
    use ruff_python_ast::CmpOp;
    !c.ops
        .iter()
        .any(|op| matches!(op, CmpOp::In | CmpOp::NotIn | CmpOp::Is | CmpOp::IsNot))
}

// A method form such as (a == b).all() supplies no NumPy qualifier.
fn numpy_fix(
    checker: &Checker<'_>,
    range: ruff_text_size::TextRange,
    namespace: Option<&str>,
    prefix: &str,
    suffix: &str,
) -> Option<ruff_diagnostics::Fix> {
    numpy_replacement(checker, range, namespace, |np| {
        format!("{prefix}{np}.{suffix}")
    })
}

fn numpy_replacement(
    checker: &Checker<'_>,
    range: ruff_text_size::TextRange,
    namespace: Option<&str>,
    replacement: impl FnOnce(&str) -> String,
) -> Option<ruff_diagnostics::Fix> {
    use ruff_diagnostics::{Edit, Fix};
    if has_comment(checker, range) {
        return None;
    }
    let (np, import) = if let Some(np) = namespace {
        (Cow::Borrowed(np), ImportEdit::default())
    } else if let Some(resolved) = resolve_import(
        checker,
        ImportTarget::Module {
            module: "numpy",
            alias: "np",
        },
        range.start(),
    ) {
        resolved
    } else if has_only_dead_star_imports(checker) {
        // Under a dead `if False: from ... import *`, allow reusing an existing NumPy import
        // (matching `samples/numpy/newer-api.py`) without inserting new imports.
        if has_valid_import_binding(checker, "np", &["numpy"], range.start()) {
            (Cow::Borrowed("np"), ImportEdit::default())
        } else if has_valid_import_binding(checker, "numpy", &["numpy"], range.start()) {
            (Cow::Borrowed("numpy"), ImportEdit::default())
        } else {
            return None;
        }
    } else {
        return None;
    };
    Some(
        Fix::unsafe_edits(
            Edit::range_replacement(replacement(&np), range),
            import.edit,
        )
        .isolate(import.isolation),
    )
}

fn unsafe_replacement(
    checker: &Checker<'_>,
    node: impl Ranged,
    text: String,
) -> Option<ruff_diagnostics::Fix> {
    let range = node.range();
    (!has_comment(checker, range)).then(|| {
        ruff_diagnostics::Fix::unsafe_edit(ruff_diagnostics::Edit::range_replacement(text, range))
    })
}

fn grouped_operand(checker: &Checker<'_>, e: &Expr, range: ruff_text_size::TextRange) -> String {
    let text = checker.slice(range);
    if range != e.range()
        || matches!(
            e,
            Expr::Name(_) | Expr::Attribute(_) | Expr::Call(_) | Expr::Subscript(_)
        )
    {
        text.to_owned()
    } else {
        format!("({text})")
    }
}

fn one_arg(call: &ExprCall) -> Option<&Expr> {
    if call.arguments.len() != 1 {
        return None;
    }
    call.arguments
        .find_positional(0)
        .filter(|e| !e.is_starred_expr())
}

fn linalg<'a>(checker: &Checker<'_>, call: &'a ExprCall) -> Option<&'a ExprAttribute> {
    let attr = call.func.as_attribute_expr()?;
    (numpy_attr(checker, &attr.value)?.attr.as_str() == "linalg").then_some(attr)
}

fn same(a: &Expr, b: &Expr) -> bool {
    use ruff_python_ast::comparable::ComparableExpr;
    ComparableExpr::from(a) == ComparableExpr::from(b)
}

fn suite<'a>(
    checker: &Checker<'a>,
    stmt: &'a Stmt,
    parent: Option<&'a Stmt>,
) -> Option<ruff_python_ast::traversal::EnclosingSuite<'a>> {
    use ruff_python_ast::traversal::{self, EnclosingSuite};
    match parent {
        Some(p) => traversal::suite(stmt, p),
        None => EnclosingSuite::new(checker.module_body(), stmt.into()),
    }
}

fn simple_operand(checker: &Checker<'_>, expr: &Expr) -> bool {
    use ruff_python_ast::{Number, helpers::is_dotted_name};
    match expr {
        Expr::NumberLiteral(n) => match n.value {
            Number::Int(_) => true,
            Number::Float(_) => !checker.slice(expr).contains(['-', '+', '_']),
            Number::Complex { .. } => false,
        },
        _ => is_dotted_name(expr),
    }
}

fn numpy_nan<'a>(checker: &Checker<'_>, expr: &'a Expr) -> Option<&'a str> {
    let Expr::Attribute(a) = expr else {
        return None;
    };
    if a.attr.as_str() != "nan" {
        return None;
    }
    numpy_attr(checker, expr)?
        .value
        .as_name_expr()
        .map(|n| n.id.as_str())
}

fn elementwise(checker: &Checker<'_>, func: &Expr) -> bool {
    let Expr::Attribute(a) = func else {
        return matches!(
            checker.semantic().resolve_builtin_symbol(func),
            Some("abs" | "min" | "max")
        );
    };
    let name = a.attr.as_str();
    let common = matches!(
        name,
        "sqrt"
            | "cbrt"
            | "exp"
            | "exp2"
            | "expm1"
            | "log"
            | "log2"
            | "log10"
            | "log1p"
            | "sin"
            | "cos"
            | "tan"
            | "hypot"
            | "sinh"
            | "cosh"
            | "tanh"
            | "floor"
            | "ceil"
            | "trunc"
            | "fabs"
            | "degrees"
            | "radians"
            | "fmod"
    );
    if numpy_attr(checker, func).is_some() {
        common
            || matches!(
                name,
                "square"
                    | "arcsin"
                    | "arccos"
                    | "arctan"
                    | "arctan2"
                    | "arcsinh"
                    | "arccosh"
                    | "arctanh"
                    | "rint"
                    | "round"
                    | "sign"
                    | "abs"
                    | "absolute"
                    | "power"
                    | "maximum"
                    | "minimum"
                    | "fmax"
                    | "fmin"
                    | "where"
                    | "clip"
                    | "isnan"
                    | "isfinite"
                    | "isinf"
                    | "deg2rad"
                    | "rad2deg"
                    | "logaddexp"
                    | "mod"
                    | "remainder"
            )
    } else {
        (common
            || matches!(
                name,
                "asin"
                    | "acos"
                    | "atan"
                    | "atan2"
                    | "asinh"
                    | "acosh"
                    | "atanh"
                    | "pow"
                    | "copysign"
            ))
            && resolves_to(checker, &a.value, "math")
            && checker
                .semantic()
                .matches_qualified_name(&a.value, &["math"])
    }
}

fn range_call<'a>(checker: &Checker<'_>, f: &'a ruff_python_ast::StmtFor) -> Option<&'a ExprCall> {
    let iter = f.iter.as_call_expr()?;
    checker
        .semantic()
        .match_builtin_expr(&iter.func, "range")
        .then_some(iter)
}

fn previous_index(checker: &Checker<'_>, expr: &Expr, index: &Expr) -> bool {
    matches!(expr,Expr::BinOp(op) if op.op==ruff_python_ast::Operator::Sub && same(&op.left,index) && checker.slice(&*op.right)=="1")
}
fn minus_one(checker: &Checker<'_>, expr: &Expr) -> bool {
    matches!(expr,Expr::UnaryOp(u) if u.op==ruff_python_ast::UnaryOp::USub && checker.slice(&*u.operand)=="1")
}

fn any_loop_statement(body: &[Stmt], predicate: impl Fn(&Stmt) -> bool) -> bool {
    use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
    struct Search<'p> {
        predicate: &'p dyn Fn(&Stmt) -> bool,
        found: bool,
    }
    impl<'a> StatementVisitor<'a> for Search<'_> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            if self.found || matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
                return;
            }
            self.found = (self.predicate)(stmt);
            if !self.found {
                walk_stmt(self, stmt);
            }
        }
    }
    let mut search = Search {
        predicate: &predicate,
        found: false,
    };
    search.visit_body(body);
    search.found
}
