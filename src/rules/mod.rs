pub mod arch;
pub mod category_encoders;
pub mod coreforecast;
pub mod cvxpy;
pub mod dspy;
pub mod effector;
pub mod feature_engine;
pub mod fippy;
pub mod glum;
pub mod hamilton;
pub mod hierarchicalforecast;
pub mod interpret;
pub mod lightgbm;
pub mod linearmodels;
pub mod mapie;
pub mod mlforecast;
pub mod model_diagnostics;
pub mod numpy;
pub mod optbinning;
pub mod optimize;
pub mod optuna;
pub mod optuna_integration;
pub mod pandas;
pub mod plotly;
pub mod polars;
pub mod pymc;
pub mod pymoo;
pub mod python;
pub mod quantile_forest;
pub mod scipy;
pub mod shap;
pub mod skfolio;
pub mod sklearn;
pub mod sklego;
pub mod skore;
pub mod skrub;
pub mod statsforecast;
pub mod statsmodels;
pub mod tslearn;
pub mod utilsforecast;
pub mod venn_abers;
pub mod xgboost;

use std::path::{Component, Path};

use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::traversal::{self, EnclosingSuite};
use ruff_python_ast::{
    ArgOrKeyword, Arguments, CmpOp, Expr, ExprAttribute, ExprCall, ModModule, Number, Stmt, UnaryOp,
};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::Pack;

macro_rules! define_hook_dispatch {
    ($hook:ident, $node_ty:ty, $g1:ident, $g2:ident, $g3:ident, $g4:ident, $g5:ident) => {
        pub fn $hook<'a>(checker: &mut Checker<'a>, node: &'a $node_ty) {
            $g1(checker, node);
            $g2(checker, node);
            $g3(checker, node);
            $g4(checker, node);
            $g5(checker, node);
        }

        fn $g1<'a>(checker: &mut Checker<'a>, node: &'a $node_ty) {
            if checker.is_pack_active(Pack::Arch) {
                arch::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::CategoryEncoders) {
                category_encoders::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Cvxpy) {
                cvxpy::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Dspy) {
                dspy::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Effector) {
                effector::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::FeatureEngine) {
                feature_engine::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Fippy) {
                fippy::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Glum) {
                glum::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Hamilton) {
                hamilton::$hook(checker, node);
            }
        }

        fn $g2<'a>(checker: &mut Checker<'a>, node: &'a $node_ty) {
            if checker.is_pack_active(Pack::Interpret) {
                interpret::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Lightgbm) {
                lightgbm::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Linearmodels) {
                linearmodels::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Mapie) {
                mapie::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::ModelDiagnostics) {
                model_diagnostics::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Numpy) {
                numpy::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Optbinning) {
                optbinning::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Optuna) {
                optuna::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::OptunaIntegration) {
                optuna_integration::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Pandas) {
                pandas::$hook(checker, node);
            }
        }

        fn $g3<'a>(checker: &mut Checker<'a>, node: &'a $node_ty) {
            if checker.is_pack_active(Pack::Plotly) {
                plotly::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Polars) {
                polars::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Pymc) {
                pymc::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Pymoo) {
                pymoo::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Python) {
                python::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::QuantileForest) {
                quantile_forest::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Scipy) {
                scipy::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Shap) {
                shap::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Skfolio) {
                skfolio::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Sklearn) {
                sklearn::$hook(checker, node);
            }
        }

        fn $g4<'a>(checker: &mut Checker<'a>, node: &'a $node_ty) {
            if checker.is_pack_active(Pack::Sklego) {
                sklego::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Skore) {
                skore::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Skrub) {
                skrub::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Tslearn) {
                tslearn::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::VennAbers) {
                venn_abers::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Xgboost) {
                xgboost::$hook(checker, node);
            }
        }

        fn $g5<'a>(checker: &mut Checker<'a>, node: &'a $node_ty) {
            if checker.is_pack_active(Pack::Coreforecast) {
                coreforecast::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Hierarchicalforecast) {
                hierarchicalforecast::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Mlforecast) {
                mlforecast::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Statsforecast) {
                statsforecast::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Statsmodels) {
                statsmodels::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Utilsforecast) {
                utilsforecast::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Optimize) {
                optimize::$hook(checker, node);
            }
        }
    };
}

define_hook_dispatch!(
    check_module,
    ModModule,
    check_module_g1,
    check_module_g2,
    check_module_g3,
    check_module_g4,
    check_module_g5
);
define_hook_dispatch!(
    check_stmt,
    Stmt,
    check_stmt_g1,
    check_stmt_g2,
    check_stmt_g3,
    check_stmt_g4,
    check_stmt_g5
);
define_hook_dispatch!(
    check_expr,
    Expr,
    check_expr_g1,
    check_expr_g2,
    check_expr_g3,
    check_expr_g4,
    check_expr_g5
);
define_hook_dispatch!(
    check_call,
    ExprCall,
    check_call_g1,
    check_call_g2,
    check_call_g3,
    check_call_g4,
    check_call_g5
);
define_hook_dispatch!(
    check_attribute,
    ExprAttribute,
    check_attribute_g1,
    check_attribute_g2,
    check_attribute_g3,
    check_attribute_g4,
    check_attribute_g5
);

/// Returns `true` inside a `with` block that expects an error or a warning.
fn in_raises_context(checker: &Checker<'_>) -> bool {
    let is_expectation = |expr: &Expr| {
        matches!(
            last_identifier(expr),
            Some(
                "raises"
                    | "warns"
                    | "assertRaises"
                    | "assertRaisesRegex"
                    | "assertWarns"
                    | "assertWarnsRegex"
            )
        )
    };
    checker.semantic().current_statements().any(|stmt| {
        matches!(stmt, Stmt::With(with)
            if with.items.iter().any(|item| any_over_expr(&item.context_expr, is_expectation)))
    })
}

/// `name` for the expressions `name` and `<object>.name`.
fn last_identifier(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(name) => Some(name.id.as_str()),
        Expr::Attribute(attr) => Some(attr.attr.as_str()),
        _ => None,
    }
}

/// Returns `true` if a call passes `**mapping`, which can hold any argument.
fn has_keyword_unpacking(arguments: &Arguments) -> bool {
    arguments.keywords.iter().any(|kw| kw.arg.is_none())
}

fn keyword_value<'a>(call: &'a ExprCall, name: &str) -> Option<&'a Expr> {
    call.arguments.find_keyword(name).map(|kw| &kw.value)
}

/// Returns `true` for a string literal that is one of `options` ignoring case.
fn is_option(expr: &Expr, options: &[&str]) -> bool {
    matches!(expr, Expr::StringLiteral(string)
        if options.iter().any(|option| string.value.to_str().eq_ignore_ascii_case(option)))
}

/// The value of an integer literal, capped at `i64::MAX`.
fn int_value(expr: &Expr) -> Option<i64> {
    match expr {
        Expr::NumberLiteral(number) => match &number.value {
            Number::Int(value) => Some(value.as_i64().unwrap_or(i64::MAX)),
            _ => None,
        },
        _ => None,
    }
}

fn is_nonpositive_int_literal(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(num) => matches!(&num.value, Number::Int(v) if v.as_i64() == Some(0)),
        Expr::UnaryOp(unary) if unary.op == UnaryOp::USub => is_integer_literal(&unary.operand),
        _ => false,
    }
}

fn is_name(expr: &Expr, name: &str) -> bool {
    matches!(expr, Expr::Name(found) if found.id.as_str() == name)
}

/// Returns `true` for a whole number without a sign.
fn is_integer_literal(expr: &Expr) -> bool {
    matches!(expr, Expr::NumberLiteral(number) if matches!(number.value, Number::Int(_)))
}

/// Returns `true` if evaluating `expr` twice is free of call/mutation side effects (e.g.
/// `df["pair"]`, `self.df["pair"]`, not `next(frames)["pair"]`).
fn is_repeatable_receiver(expr: &Expr) -> bool {
    match expr {
        Expr::Name(_)
        | Expr::StringLiteral(_)
        | Expr::NumberLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_) => true,
        Expr::Attribute(attr) => is_repeatable_receiver(&attr.value),
        Expr::Subscript(sub) => {
            is_repeatable_receiver(&sub.value) && is_repeatable_receiver(&sub.slice)
        }
        Expr::Tuple(tuple) => tuple.elts.iter().all(is_repeatable_receiver),
        _ => false,
    }
}

/// Split `receiver.method(arguments)`.
fn method_call(expr: &Expr) -> Option<(&ExprAttribute, &Arguments)> {
    let Expr::Call(call) = expr else {
        return None;
    };
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return None;
    };
    Some((attr, &call.arguments))
}

/// `argument` in `name(argument)`, where `name` is a builtin.
fn builtin_argument<'a>(checker: &Checker<'_>, expr: &'a Expr, name: &str) -> Option<&'a Expr> {
    let call = expr.as_call_expr()?;
    let ([argument], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return None;
    };
    checker
        .semantic()
        .match_builtin_expr(&call.func, name)
        .then_some(argument)
}

/// Test files, `conftest.py` and everything below a `tests` folder.
fn is_test_path(path: &Path) -> bool {
    let in_tests = path
        .components()
        .any(|component| matches!(component, Component::Normal(name) if name == "tests"));
    in_tests
        || path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".py"))
            .is_some_and(|stem| {
                stem == "conftest" || stem.starts_with("test_") || stem.ends_with("_test")
            })
}

/// Seed checks also recognize test_ files with a mixed-case Python extension.
fn is_ignored_test_path(path: &Path) -> bool {
    is_test_path(path)
        || (path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("py"))
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("test_")))
}

/// Returns `true` if each argument is a literal, without `*args` or `**kwargs`.
fn has_only_literals(arguments: &Arguments) -> bool {
    arguments.args.iter().all(Expr::is_literal_expr)
        && arguments
            .keywords
            .iter()
            .all(|keyword| keyword.arg.is_some() && keyword.value.is_literal_expr())
}

/// Returns `false` for a call with `*args` or `**kwargs`, which can hold any argument.
fn lists_every_argument(arguments: &Arguments) -> bool {
    !arguments.iter_source_order().any(ArgOrKeyword::is_variadic)
}

/// Returns `true` for `<`, `<=`, `>`, `>=`, `==` and `!=`.
fn is_value_comparison(op: CmpOp) -> bool {
    !matches!(op, CmpOp::In | CmpOp::NotIn | CmpOp::Is | CmpOp::IsNot)
}

/// The suite containing a statement, including at module level.
fn enclosing_suite<'a, 'ast: 'a>(
    checker: &Checker<'ast>,
    statement: &'a Stmt,
    parent: Option<&'a Stmt>,
) -> Option<EnclosingSuite<'a>> {
    match parent {
        Some(parent) => traversal::suite(statement, parent),
        None => EnclosingSuite::new(checker.module_body(), statement.into()),
    }
}

fn current_suite<'a>(checker: &Checker<'a>) -> Option<EnclosingSuite<'a>> {
    let semantic = checker.semantic();
    enclosing_suite(
        checker,
        semantic.current_statement(),
        semantic.current_statement_parent(),
    )
}

fn previous_siblings<'a>(suite: &'a EnclosingSuite<'_>) -> &'a [Stmt] {
    &suite[..suite.len() - suite.next_siblings().len() - 1]
}

/// Enclosing suites from the outermost in this function, class or module to the current one.
fn suites_in_scope<'a>(checker: &Checker<'a>) -> Vec<EnclosingSuite<'a>> {
    let semantic = checker.semantic();
    let mut suites = Vec::new();
    for id in semantic.current_statement_ids() {
        let stmt = semantic.statement(id);
        let parent = semantic.parent_statement(id);
        if let Some(suite) = enclosing_suite(checker, stmt, parent) {
            suites.push(suite);
        }
        if matches!(parent, Some(Stmt::FunctionDef(_) | Stmt::ClassDef(_))) {
            break;
        }
    }
    suites.reverse();
    suites
}

/// Both Nixtla contracts require a direct call in the same suite as its predecessor.
fn previous_statement<'a>(checker: &Checker<'a>) -> Option<&'a Stmt> {
    let semantic = checker.semantic();
    let stmt = semantic.current_statement();
    if semantic.current_expression_parent().is_some()
        || !matches!(
            stmt,
            Stmt::Expr(_) | Stmt::Assign(_) | Stmt::AnnAssign(_) | Stmt::Return(_)
        )
    {
        return None;
    }
    current_suite(checker)?.previous_sibling()
}

fn find_prior_assignment<'a>(block: &'a [Stmt], name: &str) -> Option<&'a Expr> {
    for stmt in block.iter().rev() {
        match stmt {
            Stmt::Assign(assign)
                if assign.targets.len() == 1 && is_name(&assign.targets[0], name) =>
            {
                return Some(assign.value.as_ref());
            }
            Stmt::AnnAssign(ann) if is_name(&ann.target, name) => {
                return ann.value.as_deref();
            }
            _ if stmt_binds_name(stmt, name) => return None,
            _ => {}
        }
    }
    None
}

fn stmt_binds_name(stmt: &Stmt, name: &str) -> bool {
    match stmt {
        Stmt::Assign(a) => a.targets.iter().any(|t| expr_assigns_name(t, name)),
        Stmt::AnnAssign(a) => a.value.is_some() && expr_assigns_name(&a.target, name),
        Stmt::AugAssign(a) => expr_assigns_name(&a.target, name),
        Stmt::Delete(d) => d.targets.iter().any(|t| expr_assigns_name(t, name)),
        _ => false,
    }
}

fn expr_assigns_name(expr: &Expr, name: &str) -> bool {
    match expr {
        Expr::Name(n) => n.id.as_str() == name,
        Expr::Tuple(t) => t.elts.iter().any(|e| expr_assigns_name(e, name)),
        Expr::List(l) => l.elts.iter().any(|e| expr_assigns_name(e, name)),
        Expr::Starred(s) => expr_assigns_name(&s.value, name),
        _ => false,
    }
}

/// Recognize model.fit(...), model = model.fit(...), and model = Constructor(...).fit(...).
fn extract_fit_stmt(stmt: &Stmt) -> Option<(&str, &ExprCall, Option<&ExprCall>)> {
    let (target, call) = match stmt {
        Stmt::Expr(stmt) => (None, stmt.value.as_call_expr()?),
        Stmt::Assign(assign) => {
            let [Expr::Name(target)] = assign.targets.as_slice() else {
                return None;
            };
            (Some(target.id.as_str()), assign.value.as_call_expr()?)
        }
        _ => return None,
    };
    let attr = call.func.as_attribute_expr()?;
    if attr.attr.as_str() != "fit" {
        return None;
    }
    match attr.value.as_ref() {
        Expr::Name(model) if target.is_none_or(|name| model.id == name) => {
            Some((model.id.as_str(), call, None))
        }
        Expr::Call(ctor) => Some((target?, call, Some(ctor))),
        _ => None,
    }
}

/// A class-local name without a value yet falls back to globals, skipping
/// enclosing functions. Trust only direct assignments and imports that
/// completed before the use, including when the use is on an assignment RHS.
fn ambiguous_class_binding(checker: &Checker<'_>, expr: &Expr) -> bool {
    use ruff_python_ast::name::UnqualifiedName;
    use ruff_python_semantic::BindingKind;
    let semantic = checker.semantic();
    let scope = semantic.current_scope();
    let ruff_python_semantic::ScopeKind::Class(class) = scope.kind else {
        return false;
    };
    let Some(path) = UnqualifiedName::from_expr(expr) else {
        return false;
    };
    let Some(head) = path.segments().first() else {
        return false;
    };
    scope.get_all(head).any(|id| {
        let binding = semantic.binding(id);
        if !matches!(binding.kind, BindingKind::Assignment) && binding.as_any_import().is_none() {
            return true;
        }
        binding.statement(semantic).is_none_or(|stmt| {
            stmt.end() > expr.start() || EnclosingSuite::new(&class.body, stmt.into()).is_none()
        })
    })
}
