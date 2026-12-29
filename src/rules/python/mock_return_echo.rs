use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::is_docstring_stmt;
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{CmpOp, Expr, ExprCall, Stmt, StmtFunctionDef, UnaryOp};
use ruff_python_semantic::ScopeKind;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::test_path;

pub static RULE: RuleMeta = RuleMeta {
    id: "python/mock-return-echo",
    name: "mock-return-echo",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Do not assert only the literal return_value configured on a local mock.",
};

const MESSAGE: &str = "This test only asserts the literal return_value configured on its own local unittest.mock object. Replace it with a real operation and an independent expected result.";

pub fn check<'a>(checker: &mut Checker<'a>, func: &'a StmtFunctionDef) {
    if !checker.is_rule_enabled(&RULE) || !test_path(checker.path()) {
        return;
    }
    let body = strip_docstring_and_mock_imports(&func.body);
    if !(2..=4).contains(&body.len()) {
        return;
    }
    if !is_undecorated_fixture_free_test(checker, func) {
        return;
    }
    let matches = if let Some(scope_id) = checker.scope_id_for_range(func.range) {
        checker.with_eval_scope(scope_id, || matches_mock_return_echo(checker, body))
    } else {
        matches_mock_return_echo(checker, body)
    };
    if !matches {
        return;
    }
    checker.report(&RULE, func.range, MESSAGE);
}

fn is_undecorated_fixture_free_test(checker: &Checker<'_>, func: &StmtFunctionDef) -> bool {
    if !func.decorator_list.is_empty() || !func.name.as_str().starts_with("test_") {
        return false;
    }
    let semantic = checker.semantic();
    match semantic.current_scope().kind {
        ScopeKind::Module => func.parameters.is_empty(),
        ScopeKind::Class(_) => {
            if semantic.scopes.ancestor_ids(semantic.scope_id).any(|id| {
                match semantic.scopes[id].kind {
                    ScopeKind::Class(class_def) => !class_def.decorator_list.is_empty(),
                    ScopeKind::Module => false,
                    _ => true,
                }
            }) {
                return false;
            }
            if func.parameters.is_empty() {
                return true;
            }
            if func.parameters.len() == 1
                && let Some(first) = func
                    .parameters
                    .posonlyargs
                    .first()
                    .or_else(|| func.parameters.args.first())
                && first.default.is_none()
                && first.parameter.name.as_str() == "self"
            {
                return !body_references_self(&func.body);
            }
            false
        }
        _ => false,
    }
}

fn body_references_self(body: &[Stmt]) -> bool {
    struct SelfNameFinder {
        found: bool,
    }
    impl<'a> Visitor<'a> for SelfNameFinder {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.found {
                return;
            }
            if let Expr::BinOp(binop) = expr {
                let mut stack = vec![binop.right.as_ref(), binop.left.as_ref()];
                while let Some(cur) = stack.pop() {
                    if self.found {
                        return;
                    }
                    if let Expr::BinOp(inner) = cur {
                        stack.push(&inner.right);
                        stack.push(&inner.left);
                    } else {
                        self.visit_expr(cur);
                    }
                }
                return;
            }
            if let Expr::Name(n) = expr
                && n.id.as_str() == "self"
            {
                self.found = true;
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut finder = SelfNameFinder { found: false };
    finder.visit_body(body);
    finder.found
}

fn strip_docstring_and_mock_imports(mut body: &[Stmt]) -> &[Stmt] {
    if body.first().is_some_and(is_docstring_stmt) {
        body = &body[1..];
    }
    while let Some(first) = body.first() {
        let is_unittest_import = match first {
            Stmt::Import(import_stmt) => import_stmt.names.iter().all(|alias| {
                let name = alias.name.as_str();
                name == "unittest" || name.starts_with("unittest.")
            }),
            Stmt::ImportFrom(import_from) => {
                import_from.level == 0
                    && import_from
                        .module
                        .as_deref()
                        .is_some_and(|m| m == "unittest" || m.starts_with("unittest."))
            }
            _ => false,
        };
        if is_unittest_import {
            body = &body[1..];
        } else {
            break;
        }
    }
    body
}

fn matches_mock_return_echo<'a>(checker: &Checker<'a>, body: &'a [Stmt]) -> bool {
    let Some((mock_stmt, rest)) = body.split_first() else {
        return false;
    };
    let Some((mock_name, mut return_value)) = parse_mock_binding(checker, mock_stmt) else {
        return false;
    };

    let mut idx = 0;
    if return_value.is_none() {
        let Some(cfg_stmt) = rest.get(idx) else {
            return false;
        };
        let Some(lit) = parse_return_value_attr_assign(cfg_stmt, mock_name) else {
            return false;
        };
        return_value = Some(lit);
        idx += 1;
    }
    let Some(return_value) = return_value else {
        return false;
    };

    let remaining = &rest[idx..];
    match remaining {
        [Stmt::Assert(assert_stmt)] => {
            assert_echoes_mock_call(assert_stmt, mock_name, None, return_value)
        }
        [call_stmt, Stmt::Assert(assert_stmt)] => {
            let Some(result_name) = parse_direct_mock_call_binding(call_stmt, mock_name) else {
                return false;
            };
            result_name != mock_name
                && assert_echoes_mock_call(assert_stmt, mock_name, Some(result_name), return_value)
        }
        _ => false,
    }
}

fn parse_mock_binding<'a>(
    checker: &Checker<'a>,
    stmt: &'a Stmt,
) -> Option<(&'a str, Option<&'a Expr>)> {
    let (target, value) = match stmt {
        Stmt::Assign(a) if a.targets.len() == 1 => (&a.targets[0], a.value.as_ref()),
        Stmt::AnnAssign(a) => (a.target.as_ref(), a.value.as_deref()?),
        _ => return None,
    };
    let name = target.as_name_expr()?.id.as_str();
    let Expr::Call(call) = value else {
        return None;
    };
    if !is_unittest_mock_constructor(checker, call) {
        return None;
    }
    if !call.arguments.args.is_empty() {
        return None;
    }
    let mut return_value = None;
    for kw in &call.arguments.keywords {
        let arg_name = kw.arg.as_deref()?;
        match arg_name {
            "return_value" => {
                if !is_pure_literal(&kw.value) {
                    return None;
                }
                return_value = Some(&kw.value);
            }
            "name" if is_pure_literal(&kw.value) => {}
            _ => return None,
        }
    }
    Some((name, return_value))
}

fn is_unittest_mock_constructor(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let semantic = checker.semantic();
    let is_mock = semantic.matches_qualified_name(&call.func, &["unittest", "mock", "Mock"])
        || semantic.matches_qualified_name(&call.func, &["unittest", "mock", "MagicMock"]);
    is_mock && checker.resolves_unambiguously_to_module(&call.func, "unittest")
}

fn parse_return_value_attr_assign<'a>(stmt: &'a Stmt, mock_name: &str) -> Option<&'a Expr> {
    let Stmt::Assign(assign) = stmt else {
        return None;
    };
    let [Expr::Attribute(attr)] = assign.targets.as_slice() else {
        return None;
    };
    let Expr::Name(base) = attr.value.as_ref() else {
        return None;
    };
    (base.id.as_str() == mock_name
        && attr.attr.as_str() == "return_value"
        && is_pure_literal(&assign.value))
    .then_some(assign.value.as_ref())
}

fn parse_direct_mock_call_binding<'a>(stmt: &'a Stmt, mock_name: &str) -> Option<&'a str> {
    let (target, value) = match stmt {
        Stmt::Assign(a) if a.targets.len() == 1 => (&a.targets[0], a.value.as_ref()),
        Stmt::AnnAssign(a) => (a.target.as_ref(), a.value.as_deref()?),
        _ => return None,
    };
    let name = target.as_name_expr()?.id.as_str();
    is_literal_args_mock_call(value, mock_name).then_some(name)
}

fn assert_echoes_mock_call(
    assert_stmt: &ruff_python_ast::StmtAssert,
    mock_name: &str,
    result_name: Option<&str>,
    return_value: &Expr,
) -> bool {
    let Expr::Compare(cmp) = assert_stmt.test.as_ref() else {
        return false;
    };
    if cmp.ops.as_ref() != [CmpOp::Eq] {
        return false;
    }
    let [left, right] = cmp.operands.as_ref() else {
        return false;
    };
    let matches_call_side = |expr: &Expr| match result_name {
        Some(res) => matches!(expr, Expr::Name(n) if n.id.as_str() == res),
        None => is_literal_args_mock_call(expr, mock_name),
    };
    let matches_literal_side = |expr: &Expr| {
        is_pure_literal(expr) && ComparableExpr::from(expr) == ComparableExpr::from(return_value)
    };

    (matches_call_side(left) && matches_literal_side(right))
        || (matches_call_side(right) && matches_literal_side(left))
}

fn is_literal_args_mock_call(expr: &Expr, mock_name: &str) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    let Expr::Name(callee) = call.func.as_ref() else {
        return false;
    };
    if callee.id.as_str() != mock_name {
        return false;
    }
    call.arguments
        .args
        .iter()
        .all(|arg| !arg.is_starred_expr() && is_pure_literal(arg))
        && call
            .arguments
            .keywords
            .iter()
            .all(|kw| kw.arg.is_some() && is_pure_literal(&kw.value))
}

fn is_pure_literal(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(_)
        | Expr::StringLiteral(_)
        | Expr::BytesLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_) => true,
        Expr::UnaryOp(u) => {
            matches!(u.op, UnaryOp::UAdd | UnaryOp::USub) && u.operand.is_number_literal_expr()
        }
        Expr::List(l) => l
            .elts
            .iter()
            .all(|e| !e.is_starred_expr() && is_pure_literal(e)),
        Expr::Tuple(t) => t
            .elts
            .iter()
            .all(|e| !e.is_starred_expr() && is_pure_literal(e)),
        Expr::Set(s) => s
            .elts
            .iter()
            .all(|e| !e.is_starred_expr() && is_pure_literal(e)),
        Expr::Dict(d) => d.items.iter().all(|item| {
            item.key.as_ref().is_some_and(is_pure_literal) && is_pure_literal(&item.value)
        }),
        _ => false,
    }
}
