use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Expr, ExprCall, Stmt, StmtFunctionDef};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{has_keyword_unpacking, keyword_value};

use super::{
    extract_http_route_decorator, is_fastapi_or_router_binding, is_json_response_expr,
    resolves_to_fastapi,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "fastapi/json-response-jsonable-encoder",
    name: "json-response-jsonable-encoder",
    pack: Pack::Fastapi,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Let FastAPI serialize route values instead of returning JSONResponse(jsonable_encoder(...)).",
};

const WITH_MODEL: &str = "Returning `JSONResponse(content=jsonable_encoder(...))` bypasses `response_model` validation and filtering. If the filtered payload and return type are intended, return the value directly. FastAPI's default response class enables Pydantic's Rust JSON serializer.";
const WITHOUT_MODEL: &str = "FastAPI serializes route returns automatically. If the payload and return type allow it, return the value directly. Use a return annotation or `response_model` with the default response class for Pydantic's Rust JSON fast path.";

pub fn check(checker: &mut Checker<'_>, func: &StmtFunctionDef) {
    let Some(message) = route_message(checker, func) else {
        return;
    };
    let Some(scope) = checker.scope_id_for_range(func.range()) else {
        return;
    };
    let mut returns = RouteReturns::default();
    returns.visit_body(&func.body);
    // FastAPI streams yielded items, not the generator's StopIteration.value.
    if returns.is_generator {
        return;
    }
    for response in returns.calls {
        if checker.with_eval_scope(scope, || wraps_jsonable_encoder(checker, response)) {
            checker.report(&RULE, response.range(), message);
        }
    }
}

#[derive(Default)]
struct RouteReturns<'a> {
    calls: Vec<&'a ExprCall>,
    is_generator: bool,
}

impl<'a> Visitor<'a> for RouteReturns<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.is_generator || matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            return;
        }
        if let Stmt::Return(ret) = stmt
            && let Some(Expr::Call(call)) = ret.value.as_deref()
        {
            self.calls.push(call);
        }
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.is_generator || matches!(expr, Expr::Lambda(_)) {
            return;
        }
        if matches!(expr, Expr::Yield(_) | Expr::YieldFrom(_)) {
            self.is_generator = true;
        } else {
            visitor::walk_expr(self, expr);
        }
    }
}

fn route_message(checker: &Checker<'_>, func: &StmtFunctionDef) -> Option<&'static str> {
    let mut message = None;
    for (route, receiver) in func
        .decorator_list
        .iter()
        .filter_map(extract_http_route_decorator)
    {
        // Changing a shared handler changes the response for every route.
        if !is_fastapi_or_router_binding(checker, receiver, |ctor| {
            uses_json_response(checker, ctor, "default_response_class")
        }) || !uses_json_response(checker, route, "response_class")
        {
            return None;
        }
        if keyword_value(route, "response_model").is_some_and(|model| !model.is_none_literal_expr())
        {
            message = Some(WITH_MODEL);
        } else {
            message.get_or_insert(WITHOUT_MODEL);
        }
    }
    message
}

fn uses_json_response(checker: &Checker<'_>, call: &ExprCall, keyword: &str) -> bool {
    if has_keyword_unpacking(&call.arguments) {
        return false;
    }
    let Some(class) = keyword_value(call, keyword) else {
        return true;
    };
    let Expr::Call(default) = class else {
        return is_json_response_expr(checker, class);
    };
    default.arguments.len() == 1
        && checker
            .semantic()
            .matches_qualified_name(&default.func, &["fastapi", "datastructures", "Default"])
        && resolves_to_fastapi(checker, &default.func)
        && default
            .arguments
            .find_argument_value("value", 0)
            .is_some_and(|value| is_json_response_expr(checker, value))
}

fn wraps_jsonable_encoder(checker: &Checker<'_>, response: &ExprCall) -> bool {
    if response.arguments.len() != 1 {
        return false;
    }
    let Some(Expr::Call(encoder)) = response.arguments.find_argument_value("content", 0) else {
        return false;
    };
    encoder.arguments.len() == 1
        && encoder.arguments.find_argument_value("obj", 0).is_some()
        && is_json_response_expr(checker, &response.func)
        && checker
            .semantic()
            .matches_qualified_name(&encoder.func, &["fastapi", "encoders", "jsonable_encoder"])
        && resolves_to_fastapi(checker, &encoder.func)
}
