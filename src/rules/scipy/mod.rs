mod bracket_doubling_loop;
mod callable_metric;
mod cdf_complement;
mod ckdtree;
mod comb_by_factorials;
mod default_that_warns;
mod dense_constraint_rows;
mod deprecated_argument;
mod deprecated_in_scipy;
mod distance_per_pair;
mod empty_csr_write;
mod exact_symmetry_check;
mod expm1_over_rate;
mod hand_rolled_expectile;
mod hand_rolled_permutation_test;
mod hand_written_normal_pdf;
mod legacy_api;
mod legacy_fftpack;
mod legacy_interpolate;
mod legacy_odeint;
mod legacy_optimize;
mod legacy_signal;
mod log_of_dist_method;
mod log_of_scipy_det;
mod log_of_special;
mod minimize_unknown_option;
mod minimize_unused_argument;
mod normal_consistent_mad;
mod numpy_reexports;
mod per_value_scipy_call;
mod ppf_of_complement;
mod private_modules;
mod query_per_point;
mod removed_in_scipy;
mod removed_keyword;
mod removed_members;
mod rng_keyword;
mod row_wise_spearman;
mod solve_in_loop;
mod sparse_inv_then_multiply;
mod sparse_matrix_api;
mod special_complement;
mod stats_in_column_loop;
mod ttest_constant_sample;

use ruff_diagnostics::Edit;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{ExceptHandler, Expr, ExprAttribute, ExprBinOp, ExprCall, ModModule, Stmt};
use ruff_python_semantic::Imported;
use ruff_text_size::{Ranged, TextSize};

use crate::checker::Checker;
use crate::edits::ensure_import;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &bracket_doubling_loop::RULE,
    &callable_metric::RULE,
    &cdf_complement::RULE,
    &ckdtree::RULE,
    &comb_by_factorials::RULE,
    &default_that_warns::RULE,
    &dense_constraint_rows::RULE,
    &deprecated_argument::RULE,
    &deprecated_in_scipy::RULE,
    &distance_per_pair::RULE,
    &empty_csr_write::RULE,
    &exact_symmetry_check::RULE,
    &expm1_over_rate::RULE,
    &hand_rolled_expectile::RULE,
    &hand_rolled_permutation_test::RULE,
    &hand_written_normal_pdf::RULE,
    &legacy_api::RULE,
    &legacy_fftpack::RULE,
    &legacy_interpolate::RULE,
    &legacy_odeint::RULE,
    &legacy_optimize::RULE,
    &legacy_signal::RULE,
    &log_of_dist_method::RULE,
    &log_of_scipy_det::RULE,
    &log_of_special::RULE,
    &minimize_unknown_option::RULE,
    &minimize_unused_argument::RULE,
    &normal_consistent_mad::RULE,
    &per_value_scipy_call::RULE,
    &ppf_of_complement::RULE,
    &query_per_point::RULE,
    &removed_in_scipy::RULE,
    &removed_keyword::RULE,
    &rng_keyword::RULE,
    &row_wise_spearman::RULE,
    &solve_in_loop::RULE,
    &sparse_inv_then_multiply::RULE,
    &sparse_matrix_api::RULE,
    &special_complement::RULE,
    &stats_in_column_loop::RULE,
    &ttest_constant_sample::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[
    (
        "scipy/default-that-warns",
        FixSafety::Mixed,
        "`hb_read`/`mmread` `spmatrix=` requires SciPy 1.18+ and raises TypeError on older releases, so those edits are unsafe while `gmres(..., callback_type='legacy')` remains safe.",
    ),
    (
        "scipy/legacy-signal",
        FixSafety::Unsafe,
        "freqz_sos requires SciPy 1.15 and xpx does not check the installed version.",
    ),
];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if let Stmt::Expr(expr) = stmt
        && let Expr::Call(call) = &*expr.value
        && matches!(&*call.func, Expr::Attribute(attr) if attr.attr.as_str() == "append")
        && checker.is_rule_enabled(&dense_constraint_rows::RULE)
    {
        dense_constraint_rows::check(checker, stmt, call);
    }
    if let Stmt::While(stmt) = stmt
        && checker.is_rule_enabled(&bracket_doubling_loop::RULE)
    {
        bracket_doubling_loop::check(checker, stmt);
    }
    if let Stmt::AugAssign(assign) = stmt
        && checker.is_rule_enabled(&row_wise_spearman::RULE)
    {
        row_wise_spearman::check(checker, assign);
    }
    if checker.is_rule_enabled(&legacy_fftpack::RULE) {
        legacy_fftpack::check(checker, stmt);
    }
    if checker.is_rule_enabled(&empty_csr_write::RULE) {
        empty_csr_write::check(checker, stmt);
    }
    if checker.is_rule_enabled(&deprecated_in_scipy::RULE) {
        deprecated_in_scipy::check_import(checker, stmt);
    }
    if checker.is_rule_enabled(&removed_in_scipy::RULE) {
        removed_in_scipy::check_import(checker, stmt);
    }
}

#[inline]
pub fn check_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    if matches!(expr, Expr::BinOp(_) | Expr::Call(_))
        && checker.is_rule_enabled(&sparse_inv_then_multiply::RULE)
    {
        sparse_inv_then_multiply::check(checker, expr);
    }
    if let Expr::BinOp(bin) = expr
        && matches!(
            bin.op,
            ruff_python_ast::Operator::Add | ruff_python_ast::Operator::Sub
        )
        && checker.is_rule_enabled(&special_complement::RULE)
    {
        special_complement::check(checker, bin);
    }
    if let Expr::BinOp(bin) = expr
        && matches!(
            bin.op,
            ruff_python_ast::Operator::Mult | ruff_python_ast::Operator::Div
        )
        && checker.is_rule_enabled(&normal_consistent_mad::RULE)
    {
        normal_consistent_mad::check(checker, bin);
    }
    if let Expr::BinOp(bin) = expr
        && bin.op == ruff_python_ast::Operator::Sub
        && checker.is_rule_enabled(&cdf_complement::RULE)
    {
        cdf_complement::check(checker, bin);
    }
    if let Expr::BinOp(bin) = expr
        && bin.op == ruff_python_ast::Operator::Div
    {
        if checker.is_rule_enabled(&comb_by_factorials::RULE) {
            comb_by_factorials::check(checker, bin);
        }
        if checker.is_rule_enabled(&hand_rolled_expectile::RULE) {
            hand_rolled_expectile::check(checker, bin);
        }
        if checker.is_rule_enabled(&hand_written_normal_pdf::RULE) {
            hand_written_normal_pdf::check(checker, bin);
        }
    }
}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    check_scipy_call(checker, call);
    if checker.in_loop()
        && matches!(&*call.func, Expr::Attribute(attr) if attr.attr.as_str() == "query")
        && checker.is_rule_enabled(&query_per_point::RULE)
    {
        query_per_point::check(checker, call);
    }
    if checker.is_rule_enabled(&ppf_of_complement::RULE)
        && matches!(call.arguments.args.first(), Some(Expr::BinOp(_)))
    {
        ppf_of_complement::check(checker, call);
    }
    if checker.in_loop() && checker.is_rule_enabled(&per_value_scipy_call::RULE) {
        per_value_scipy_call::check(checker, call);
    }
    if let Expr::Attribute(attr) = &*call.func
        && attr.attr.as_str() == "log"
        && matches!(&*attr.value, Expr::Name(n) if matches!(n.id.as_str(), "np" | "numpy"))
        && call.arguments.keywords.is_empty()
        && let [Expr::Call(inner)] = &*call.arguments.args
        && module_member(checker, &call.func, "numpy", "log")
    {
        if checker.is_rule_enabled(&log_of_scipy_det::RULE) {
            log_of_scipy_det::check(checker, call, inner, &attr.value);
        }
        if checker.is_rule_enabled(&log_of_special::RULE) {
            log_of_special::check(checker, call, inner);
        }
        if checker.is_rule_enabled(&log_of_dist_method::RULE) {
            log_of_dist_method::check(checker, call, inner);
        }
    }
    if matches!(&*call.func, Expr::Attribute(attr) if attr.attr.as_str() == "permuted")
        && checker.is_rule_enabled(&hand_rolled_permutation_test::RULE)
    {
        hand_rolled_permutation_test::check(checker, call);
    }
    if checker.is_rule_enabled(&expm1_over_rate::RULE) {
        expm1_over_rate::check(checker, call);
    }
    if checker.is_rule_enabled(&exact_symmetry_check::RULE) {
        exact_symmetry_check::check(checker, call);
    }
    if checker.is_rule_enabled(&distance_per_pair::RULE) {
        distance_per_pair::check(checker, call);
    }
    if checker.is_rule_enabled(&deprecated_in_scipy::RULE) {
        deprecated_in_scipy::check_tsearch(checker, call);
    }
    if checker.is_rule_enabled(&removed_keyword::RULE) {
        removed_keyword::check(checker, call);
    }
}

#[inline]
pub fn check_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    if checker.is_rule_enabled(&deprecated_in_scipy::RULE) {
        deprecated_in_scipy::check(checker, attr);
    }
    if checker.is_rule_enabled(&removed_in_scipy::RULE) {
        removed_in_scipy::check(checker, attr);
    }
}

/// Returns `true` if the current node is in code that exists to support several `SciPy` versions.
fn in_compat_code(checker: &Checker<'_>) -> bool {
    let semantic = checker.semantic();
    semantic.current_statements().any(|stmt| match stmt {
        Stmt::If(branch) => tests_scipy_version(checker.slice(&*branch.test)),
        Stmt::Try(block) => block.handlers.iter().any(|handler| {
            let ExceptHandler::ExceptHandler(handler) = handler;
            handler.type_.as_deref().is_some_and(catches_missing_name)
        }),
        _ => false,
    }) || semantic
        .current_expressions()
        .any(|expr| expr.is_if_expr() && tests_scipy_version(checker.slice(expr)))
}

// The spec matches the text of the test, so a name in a string or a wrapper call counts too.
fn mentions_version(test: &str) -> bool {
    [
        "__version__",
        "SCIPY_",
        "scipy_version",
        "sp_version",
        "SP_VERSION",
        "parse_version",
    ]
    .iter()
    .any(|marker| test.contains(marker))
}

fn tests_scipy_version(test: &str) -> bool {
    mentions_version(test)
        || test.split("hasattr(").skip(1).any(|argument| {
            let end = argument
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(argument.len());
            matches!(
                &argument[..end],
                "scipy"
                    | "sp"
                    | "stats"
                    | "special"
                    | "linalg"
                    | "integrate"
                    | "signal"
                    | "sparse"
                    | "optimize"
                    | "interpolate"
                    | "ndimage"
                    | "spatial"
                    | "misc"
            )
        })
}

fn catches_missing_name(handled: &Expr) -> bool {
    any_over_expr(handled, |expr| {
        let name = match expr {
            Expr::Name(name) => name.id.as_str(),
            Expr::Attribute(attr) => attr.attr.as_str(),
            _ => return false,
        };
        matches!(
            name,
            "ImportError" | "AttributeError" | "ModuleNotFoundError" | "DeprecationWarning"
        )
    })
}

fn has_comment(checker: &Checker<'_>, node: impl Ranged) -> bool {
    checker.indexer().comment_ranges().intersects(node.range())
}

/// Name `NumPy` in code at `offset`, with the edit that imports it if the file does not.
///
/// Returns `None` if `np` has another meaning there.
fn numpy_namespace(
    checker: &Checker<'_>,
    offset: TextSize,
) -> Option<(&'static str, Option<Edit>)> {
    module_namespace(checker, offset, "numpy", "np")
}

fn is_unconditional_in_scope(
    checker: &Checker<'_>,
    scope: ruff_python_semantic::ScopeId,
    stmt: &Stmt,
) -> bool {
    match &checker.semantic().scopes[scope].kind {
        ruff_python_semantic::ScopeKind::Module => checker
            .module_body()
            .iter()
            .any(|s| s.range() == stmt.range()),
        ruff_python_semantic::ScopeKind::Function(f) => {
            f.body.iter().any(|s| s.range() == stmt.range())
        }
        ruff_python_semantic::ScopeKind::Class(c) => {
            c.body.iter().any(|s| s.range() == stmt.range())
        }
        _ => false,
    }
}

fn module_namespace(
    checker: &Checker<'_>,
    offset: TextSize,
    module: &'static str,
    alias: &'static str,
) -> Option<(&'static str, Option<Edit>)> {
    let semantic = checker.semantic();
    if semantic
        .current_scopes()
        .any(ruff_python_semantic::Scope::uses_star_imports)
    {
        return None;
    }
    let in_class_body = matches!(
        semantic.current_scope().kind,
        ruff_python_semantic::ScopeKind::Class(_)
    );
    let is_module = |name: &str| {
        let Some(id) = semantic.lookup_symbol(name).binding_id() else {
            return false;
        };
        let scope = semantic.binding(id).scope;
        let runs_later =
            |start: TextSize| (scope == semantic.scope_id || in_class_body) && start > offset;
        semantic.scopes[scope].get_all(name).all(|id| {
            let binding = semantic.binding(id);
            semantic.rebinding_scopes(id).is_none()
                && !runs_later(binding.start())
                && binding
                    .statement(semantic)
                    .is_some_and(|stmt| is_unconditional_in_scope(checker, scope, stmt))
                && binding
                    .as_any_import()
                    .is_some_and(|import| import.qualified_name().segments() == [module])
        })
    };
    if let Some(name) = [alias, module].into_iter().find(|name| is_module(name)) {
        return Some((name, None));
    }
    semantic
        .is_available(alias)
        .then(|| (alias, ensure_import(checker, module, Some(alias))))
}

// The spec matches only plain, single-token strings without prefixes or escapes.
fn plain_string(expr: &Expr, expected: &str) -> bool {
    matches!(expr, Expr::StringLiteral(s) if s.range().len().to_usize() == expected.len() + 2
        && s.value.to_str() == expected)
}

fn module_member(checker: &Checker<'_>, expr: &Expr, module: &str, member: &str) -> bool {
    checker
        .semantic()
        .matches_qualified_name(expr, &[module, member])
        && checker.resolves_unambiguously_to_module(expr, module)
}

fn same(a: &Expr, b: &Expr) -> bool {
    use ruff_python_ast::comparable::ComparableExpr;
    ComparableExpr::from(a) == ComparableExpr::from(b)
}

fn member_import<'m>(
    checker: &Checker<'_>,
    module: &str,
    member: &'m str,
    at: TextSize,
) -> Option<(&'m str, Option<Edit>)> {
    let semantic = checker.semantic();
    if semantic
        .current_scopes()
        .any(ruff_python_semantic::Scope::uses_star_imports)
    {
        return None;
    }
    let in_eager_scope = matches!(
        semantic.current_scope().kind,
        ruff_python_semantic::ScopeKind::Module | ruff_python_semantic::ScopeKind::Class(_)
    );
    if semantic.is_available(member) {
        let edit = crate::edits::ensure_from_import(checker, module, member)?;
        if in_eager_scope && edit.start() > at {
            return None;
        }
        return Some((member, Some(edit)));
    }
    let binding = semantic.lookup_symbol(member).binding_id()?;
    let scope = semantic.binding(binding).scope;
    let in_class_body = matches!(
        semantic.current_scope().kind,
        ruff_python_semantic::ScopeKind::Class(_)
    );
    let runs_later = |start: TextSize| (scope == semantic.scope_id || in_class_body) && start > at;
    semantic.scopes[scope]
        .get_all(member)
        .all(|id| {
            let binding = semantic.binding(id);
            semantic.rebinding_scopes(id).is_none()
                && !runs_later(binding.start())
                && binding
                    .statement(semantic)
                    .is_some_and(|stmt| is_unconditional_in_scope(checker, scope, stmt))
                && binding.as_any_import().is_some_and(|import| {
                    import
                        .qualified_name()
                        .segments()
                        .iter()
                        .copied()
                        .eq(module.split('.').chain([member]))
                })
        })
        .then_some((member, None))
}

fn replace_with_member(
    checker: &Checker<'_>,
    node: impl Ranged,
    module: &str,
    member: &str,
    replacement: String,
) -> Option<ruff_diagnostics::Fix> {
    if has_comment(checker, &node) {
        return None;
    }
    let (_, import) = member_import(checker, module, member, node.start())?;
    Some(ruff_diagnostics::Fix::unsafe_edits(
        call_edit(checker, node.range(), replacement),
        import,
    ))
}

// The metrics of scipy.spatial.distance that cdist and pdist also accept by name.
fn is_named_metric(name: &str) -> bool {
    matches!(
        name,
        "braycurtis"
            | "canberra"
            | "chebyshev"
            | "cityblock"
            | "correlation"
            | "cosine"
            | "dice"
            | "euclidean"
            | "hamming"
            | "jaccard"
            | "jensenshannon"
            | "mahalanobis"
            | "minkowski"
            | "rogerstanimoto"
            | "russellrao"
            | "seuclidean"
            | "sokalsneath"
            | "sqeuclidean"
            | "yule"
    )
}

fn binary(expr: &Expr, op: ruff_python_ast::Operator) -> Option<(&Expr, &Expr)> {
    let Expr::BinOp(bin) = expr else {
        return None;
    };
    (bin.op == op).then_some((&bin.left, &bin.right))
}

fn two(checker: &Checker<'_>, expr: &Expr) -> bool {
    expr.is_number_literal_expr() && matches!(checker.slice(expr), "2" | "2.0")
}

fn check_scipy_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(name) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    let ["scipy", path @ ..] = name.segments() else {
        return;
    };
    if !checker.resolves_unambiguously_to_module(&call.func, "scipy") {
        return;
    }
    if checker.is_rule_enabled(&default_that_warns::RULE) {
        default_that_warns::check(checker, call, path);
    }
    if checker.is_rule_enabled(&rng_keyword::RULE) {
        rng_keyword::check(checker, call, path);
    }
    if checker.in_loop() && checker.is_rule_enabled(&solve_in_loop::RULE) {
        solve_in_loop::check(checker, call, path);
    }
    if let ["spatial", "distance", function] = path
        && checker.is_rule_enabled(&callable_metric::RULE)
    {
        callable_metric::check(checker, call, function);
    }
    let [module, member] = path else { return };
    if *module == "stats" && checker.is_rule_enabled(&ttest_constant_sample::RULE) {
        ttest_constant_sample::check(checker, call, member);
    }
    if *module == "stats"
        && checker.in_loop()
        && checker.is_rule_enabled(&stats_in_column_loop::RULE)
    {
        stats_in_column_loop::check(checker, call, member);
    }
    if checker.is_rule_enabled(&deprecated_argument::RULE) {
        deprecated_argument::check(checker, call, module, member);
    }
    match *module {
        "sparse" if checker.is_rule_enabled(&sparse_matrix_api::RULE) => {
            sparse_matrix_api::check(checker, call, member);
        }
        "signal" if checker.is_rule_enabled(&legacy_signal::RULE) => {
            legacy_signal::check(checker, call, member);
        }
        "optimize" if *member == "minimize" => {
            if let Some(method) = call.arguments.find_keyword("method")
                && let Expr::StringLiteral(s) = &method.value
                && plain_string(&method.value, s.value.to_str())
            {
                let method = s.value.to_str().to_ascii_lowercase();
                if checker.is_rule_enabled(&minimize_unknown_option::RULE) {
                    minimize_unknown_option::check(checker, call, &method);
                }
                if checker.is_rule_enabled(&minimize_unused_argument::RULE) {
                    minimize_unused_argument::check(checker, call, &method);
                }
            }
        }
        "optimize" if checker.is_rule_enabled(&legacy_optimize::RULE) => {
            legacy_optimize::check(checker, call, member);
        }
        "integrate" if checker.is_rule_enabled(&legacy_odeint::RULE) => {
            legacy_odeint::check(checker, call, member);
        }
        "interpolate" if checker.is_rule_enabled(&legacy_interpolate::RULE) => {
            legacy_interpolate::check(checker, call, member);
        }
        "spatial" if *member == "cKDTree" && checker.is_rule_enabled(&ckdtree::RULE) => {
            ckdtree::check(checker, call);
        }
        "ndimage" | "stats" if checker.is_rule_enabled(&legacy_api::RULE) => {
            legacy_api::check(checker, call, module, member);
        }
        _ => {}
    }
}

fn replacement_name(
    checker: &Checker<'_>,
    call: &ExprCall,
    module: &str,
    member: &str,
) -> Option<(String, Option<Edit>)> {
    if let Expr::Attribute(attr) = &*call.func {
        let range = ruff_python_ast::token::parenthesized_range(
            (&*attr.value).into(),
            attr.into(),
            checker.tokens(),
        )
        .unwrap_or_else(|| attr.value.range());
        return Some((format!("{}.{member}", checker.slice(range)), None));
    }
    let (name, import) = member_import(checker, module, member, call.start())?;
    Some((name.into(), import))
}

fn call_arg_slice(checker: &Checker<'_>, expr: &Expr) -> String {
    let src = checker.slice(expr);
    let needs_parens = matches!(expr, Expr::Yield(_) | Expr::YieldFrom(_) | Expr::Named(_))
        || (matches!(expr, Expr::Tuple(t) if !t.is_empty()) && !src.starts_with('('));
    if needs_parens {
        format!("({src})")
    } else {
        src.to_owned()
    }
}

// Some rewrites only apply when the replacement is already in scope.
fn existing_replacement(
    checker: &Checker<'_>,
    call: &ExprCall,
    module: &str,
    member: &str,
) -> Option<String> {
    if call.func.is_name_expr() && checker.semantic().is_available(member) {
        return None;
    }
    let (name, import) = replacement_name(checker, call, module, member)?;
    import.is_none().then_some(name)
}

fn rewriteable_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    !has_comment(checker, call)
        && !call
            .arguments
            .args
            .iter()
            .any(|arg| matches!(arg, Expr::Starred(_) | Expr::Generator(_)))
        && call.arguments.keywords.iter().all(|kw| kw.arg.is_some())
}

fn argument_text<'a>(checker: &Checker<'a>, call: &ExprCall, arg: &Expr) -> &'a str {
    let range = ruff_python_ast::token::parenthesized_range(
        arg.into(),
        (&call.arguments).into(),
        checker.tokens(),
    )
    .unwrap_or_else(|| arg.range());
    checker.slice(range)
}

fn keyword_value<'a>(checker: &Checker<'a>, kw: &ruff_python_ast::Keyword) -> &'a str {
    let range = ruff_python_ast::token::parenthesized_range(
        (&kw.value).into(),
        kw.into(),
        checker.tokens(),
    )
    .unwrap_or_else(|| kw.value.range());
    checker.slice(range)
}

fn distribution_matches(
    checker: &Checker<'_>,
    receiver: &Expr,
    measured: impl FnOnce(&str) -> bool,
) -> bool {
    let dist = match receiver {
        Expr::Call(frozen) => &*frozen.func,
        _ => receiver,
    };
    checker.semantic().resolve_qualified_name(dist).is_some_and(
        |name| matches!(name.segments(), ["scipy", "stats", member] if measured(member)),
    ) && checker.resolves_unambiguously_to_module(dist, "scipy")
}

// Match np.array([element for target in iterable]) only when the call consumes the loop variable directly.
fn array_comprehension<'a>(
    checker: &Checker<'_>,
    wrapper: Option<&'a Expr>,
    element: ruff_text_size::TextRange,
    arg: &Expr,
) -> Option<(&'a ExprCall, &'a Expr, &'a Expr)> {
    let Expr::Call(array) = wrapper? else {
        return None;
    };
    let Expr::Attribute(attr) = &*array.func else {
        return None;
    };
    let [Expr::ListComp(comp)] = &*array.arguments.args else {
        return None;
    };
    let [generator] = comp.generators.as_slice() else {
        return None;
    };
    let (Expr::Name(target), Expr::Name(value)) = (&generator.target, arg) else {
        return None;
    };
    (target.id == value.id
        && generator.ifs.is_empty()
        && !generator.is_async
        && comp.elt.range() == element
        && array.arguments.keywords.is_empty()
        && matches!(&*attr.value, Expr::Name(n) if matches!(n.id.as_str(),"np"|"numpy"))
        && module_member(checker, &array.func, "numpy", "array"))
    .then_some((array, &attr.value, &generator.iter))
}

// A keyword can touch an opening delimiter, as in return[...] or return(x).
// A new identifier-prefixed expression in its place needs a token boundary.
fn call_edit(
    checker: &Checker<'_>,
    range: ruff_text_size::TextRange,
    mut replacement: String,
) -> Edit {
    if replacement.contains(['\n', '\r']) {
        replacement.insert(0, '(');
        replacement.push(')');
    }
    if !replacement.starts_with('(')
        && checker
            .tokens()
            .before(range.start())
            .last()
            .is_some_and(|t| t.end() == range.start() && t.kind().is_keyword())
    {
        replacement.insert(0, ' ');
    }
    Edit::range_replacement(replacement, range)
}

// A call that replaces an operand does not need the parentheses that grouped the operand.
fn operand_range(checker: &Checker<'_>, bin: &ExprBinOp) -> ruff_text_size::TextRange {
    if let Some(Expr::BinOp(parent)) = checker.semantic().current_expression_parent()
        && let Some(group) =
            ruff_python_ast::token::parenthesized_range(bin.into(), parent.into(), checker.tokens())
        && !has_comment(checker, group)
    {
        return group;
    }
    bin.range()
}

fn replace_expression(
    checker: &Checker<'_>,
    range: ruff_text_size::TextRange,
    replacement: String,
) -> ruff_diagnostics::Fix {
    ruff_diagnostics::Fix::unsafe_edit(call_edit(checker, range, replacement))
}
