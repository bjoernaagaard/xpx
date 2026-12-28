use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Expr, ExprCall, Number, Stmt};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::FxHashSet;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lightgbm::{
    enclosing_block, find_prior_assignment, is_lgbm_estimator_call, is_lightgbm_symbol,
    stmt_binds_name,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "lightgbm/early-stop-on-test",
    name: "early-stop-on-test",
    pack: Pack::Lightgbm,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Avoid using the final test holdout for LightGBM early stopping.",
};

const MESSAGE: &str = "Early stopping uses the same holdout later scored as the final test. Stop on a separate development validation pair and score the test pair once.";

pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some((model_name, fit_call, ctor_call_inline)) = extract_fit_stmt(stmt) else {
        return;
    };

    let eval_pairs = extract_eval_pairs(fit_call);
    if eval_pairs.is_empty() {
        return;
    }

    let Some(block) = enclosing_block(checker, stmt) else {
        return;
    };
    let Some(stmt_idx) = block.iter().position(|s| s.range() == stmt.range()) else {
        return;
    };

    let ctor_call = ctor_call_inline.or_else(|| {
        let rhs = find_prior_assignment(block, stmt_idx, model_name)?;
        let Expr::Call(call) = rhs else {
            return None;
        };
        Some(call)
    });
    let Some(ctor_call) = ctor_call else {
        return;
    };
    if !is_lgbm_estimator_call(checker, ctor_call) {
        return;
    }

    if !has_early_stopping(checker, block, stmt_idx, ctor_call, fit_call) {
        return;
    }

    if holdout_is_scored_later(checker, &block[stmt_idx + 1..], model_name, &eval_pairs) {
        checker.report(&RULE, fit_call.range(), MESSAGE);
    }
}

fn extract_fit_stmt(stmt: &Stmt) -> Option<(&str, &ExprCall, Option<&ExprCall>)> {
    match stmt {
        Stmt::Expr(expr_stmt) => {
            let Expr::Call(call) = expr_stmt.value.as_ref() else {
                return None;
            };
            let Expr::Attribute(attr) = call.func.as_ref() else {
                return None;
            };
            if attr.attr.as_str() != "fit" {
                return None;
            }
            let Expr::Name(model) = attr.value.as_ref() else {
                return None;
            };
            Some((model.id.as_str(), call, None))
        }
        Stmt::Assign(assign) if assign.targets.len() == 1 => {
            let Expr::Name(model) = &assign.targets[0] else {
                return None;
            };
            let Expr::Call(call) = assign.value.as_ref() else {
                return None;
            };
            let Expr::Attribute(attr) = call.func.as_ref() else {
                return None;
            };
            if attr.attr.as_str() != "fit" {
                return None;
            }
            match attr.value.as_ref() {
                Expr::Call(ctor) => Some((model.id.as_str(), call, Some(ctor))),
                Expr::Name(recv) if recv.id == model.id => Some((model.id.as_str(), call, None)),
                _ => None,
            }
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Copy)]
struct EvalPair<'a> {
    x: &'a str,
    y: Option<&'a str>,
}

fn extract_eval_pairs(fit_call: &ExprCall) -> Vec<EvalPair<'_>> {
    let mut pairs = Vec::new();

    if let Some(eval_x_kw) = fit_call.arguments.find_keyword("eval_X") {
        let xs = collect_name_items(&eval_x_kw.value);
        let ys = fit_call
            .arguments
            .find_keyword("eval_y")
            .map_or_default(|kw| collect_name_items(&kw.value));
        for (idx, x) in xs.into_iter().enumerate() {
            pairs.push(EvalPair {
                x,
                y: ys.get(idx).copied(),
            });
        }
    }

    if let Some(eval_set_kw) = fit_call.arguments.find_keyword("eval_set") {
        let elts: &[Expr] = match &eval_set_kw.value {
            Expr::List(l) => &l.elts,
            Expr::Tuple(t) => &t.elts,
            _ => &[],
        };
        for item in elts {
            let inner: &[Expr] = match item {
                Expr::Tuple(t) => &t.elts,
                Expr::List(l) => &l.elts,
                _ => continue,
            };
            if let Some(Expr::Name(x)) = inner.first() {
                let y = match inner.get(1) {
                    Some(Expr::Name(y_name)) => Some(y_name.id.as_str()),
                    _ => None,
                };
                pairs.push(EvalPair {
                    x: x.id.as_str(),
                    y,
                });
            }
        }
    }

    pairs
}

fn collect_name_items(expr: &Expr) -> Vec<&str> {
    match expr {
        Expr::Name(n) => vec![n.id.as_str()],
        Expr::List(l) => l
            .elts
            .iter()
            .filter_map(|e| match e {
                Expr::Name(n) => Some(n.id.as_str()),
                _ => None,
            })
            .collect(),
        Expr::Tuple(t) => t
            .elts
            .iter()
            .filter_map(|e| match e {
                Expr::Name(n) => Some(n.id.as_str()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn has_early_stopping<'a>(
    checker: &Checker<'a>,
    block: &'a [Stmt],
    stmt_idx: usize,
    ctor_call: &'a ExprCall,
    fit_call: &'a ExprCall,
) -> bool {
    if has_positive_early_stopping_rounds(fit_call) || has_positive_early_stopping_rounds(ctor_call)
    {
        return true;
    }
    if let Some(cb_kw) = fit_call.arguments.find_keyword("callbacks")
        && callbacks_contain_early_stopping(checker, block, stmt_idx, &cb_kw.value, 0)
    {
        return true;
    }
    false
}

fn has_positive_early_stopping_rounds(call: &ExprCall) -> bool {
    for name in ["early_stopping_rounds", "early_stopping_round"] {
        if let Some(kw) = call.arguments.find_keyword(name)
            && matches!(
                &kw.value,
                Expr::NumberLiteral(num) if matches!(&num.value, Number::Int(i) if i.as_i64().is_none_or(|v| v > 0))
            )
        {
            return true;
        }
    }
    false
}

fn callbacks_contain_early_stopping<'a>(
    checker: &Checker<'a>,
    block: &'a [Stmt],
    stmt_idx: usize,
    expr: &'a Expr,
    depth: u8,
) -> bool {
    if depth >= 4 {
        return false;
    }
    match expr {
        Expr::Call(call) => is_lightgbm_symbol(checker, &call.func, "early_stopping"),
        Expr::List(list) => list
            .elts
            .iter()
            .any(|e| callbacks_contain_early_stopping(checker, block, stmt_idx, e, depth + 1)),
        Expr::Tuple(tuple) => tuple
            .elts
            .iter()
            .any(|e| callbacks_contain_early_stopping(checker, block, stmt_idx, e, depth + 1)),
        Expr::Name(name) => {
            find_prior_assignment(block, stmt_idx, name.id.as_str()).is_some_and(|rhs| {
                callbacks_contain_early_stopping(checker, block, stmt_idx, rhs, depth + 1)
            })
        }
        _ => false,
    }
}

fn holdout_is_scored_later<'a>(
    checker: &Checker<'a>,
    following: &'a [Stmt],
    model_name: &str,
    eval_pairs: &[EvalPair<'a>],
) -> bool {
    let mut pred_vars: FxHashSet<&'a str> = FxHashSet::default();
    let eval_xs: FxHashSet<&str> = eval_pairs.iter().map(|p| p.x).collect();
    let eval_ys: FxHashSet<&str> = eval_pairs.iter().filter_map(|p| p.y).collect();

    for stmt in following {
        if stmt_refits_model(stmt, model_name) {
            return false;
        }

        // Track `preds = model.predict(X_test)` / `model.predict_proba(X_test)`.
        if let Stmt::Assign(assign) = stmt
            && assign.targets.len() == 1
            && let Expr::Name(lhs) = &assign.targets[0]
            && call_predicts_on_holdout(&assign.value, model_name, &eval_xs)
        {
            pred_vars.insert(lhs.id.as_str());
        }

        let mut finder = ScoreFinder {
            checker,
            model_name,
            eval_pairs,
            eval_xs: &eval_xs,
            eval_ys: &eval_ys,
            pred_vars: &pred_vars,
            found: false,
        };
        finder.visit_stmt(stmt);
        if finder.found {
            return true;
        }

        if stmt_binds_name(stmt, model_name) {
            return false;
        }
    }
    false
}

fn stmt_refits_model(stmt: &Stmt, model_name: &str) -> bool {
    let mut range_check: Option<TextRange> = None;
    if let Stmt::Expr(e) = stmt
        && let Expr::Call(c) = e.value.as_ref()
        && let Expr::Attribute(a) = c.func.as_ref()
        && a.attr.as_str() == "fit"
        && matches!(a.value.as_ref(), Expr::Name(n) if n.id.as_str() == model_name)
    {
        range_check = Some(c.range());
    }
    range_check.is_some()
}

fn call_predicts_on_holdout(expr: &Expr, model_name: &str, eval_xs: &FxHashSet<&str>) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    if !matches!(attr.attr.as_str(), "predict" | "predict_proba") {
        return false;
    }
    if !matches!(attr.value.as_ref(), Expr::Name(n) if n.id.as_str() == model_name) {
        return false;
    }
    call.arguments
        .find_argument_value("X", 0)
        .is_some_and(|arg| matches!(arg, Expr::Name(n) if eval_xs.contains(n.id.as_str())))
}

struct ScoreFinder<'a, 'b> {
    checker: &'b Checker<'a>,
    model_name: &'b str,
    eval_pairs: &'b [EvalPair<'a>],
    eval_xs: &'b FxHashSet<&'a str>,
    eval_ys: &'b FxHashSet<&'a str>,
    pred_vars: &'b FxHashSet<&'a str>,
    found: bool,
}

impl<'a> Visitor<'a> for ScoreFinder<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.found || matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            return;
        }
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.found || matches!(expr, Expr::Lambda(_)) {
            return;
        }
        if let Expr::Call(call) = expr
            && self.is_holdout_score_call(call)
        {
            self.found = true;
            return;
        }
        visitor::walk_expr(self, expr);
    }
}

impl ScoreFinder<'_, '_> {
    fn is_holdout_score_call(&self, call: &ExprCall) -> bool {
        // 1. `model.score(X_test, y_test)`
        if let Expr::Attribute(attr) = call.func.as_ref()
            && attr.attr.as_str() == "score"
            && matches!(attr.value.as_ref(), Expr::Name(n) if n.id.as_str() == self.model_name)
        {
            let x_arg = call.arguments.find_argument_value("X", 0);
            let y_arg = call.arguments.find_argument_value("y", 1);
            if let Some(Expr::Name(x_name)) = x_arg {
                return self.eval_pairs.iter().any(|pair| {
                    pair.x == x_name.id.as_str()
                        && match (pair.y, y_arg) {
                            (Some(ey), Some(Expr::Name(yn))) => ey == yn.id.as_str(),
                            (None, _) => true,
                            _ => false,
                        }
                });
            }
        }

        // 2. Metric call such as `sklearn.metrics.roc_auc_score(y_test, model.predict(X_test))`
        if self.is_metric_function(&call.func) {
            let mut has_y = false;
            let mut has_pred = false;
            for arg in call
                .arguments
                .args
                .iter()
                .chain(call.arguments.keywords.iter().map(|k| &k.value))
            {
                if let Expr::Name(n) = arg {
                    if self.eval_ys.contains(n.id.as_str()) {
                        has_y = true;
                    }
                    if self.pred_vars.contains(n.id.as_str()) {
                        has_pred = true;
                    }
                } else if call_predicts_on_holdout(arg, self.model_name, self.eval_xs) {
                    has_pred = true;
                }
            }
            return has_y && has_pred;
        }

        false
    }

    fn is_metric_function(&self, func: &Expr) -> bool {
        if self
            .checker
            .resolves_unambiguously_to_module(func, "sklearn")
            && let Some(qname) = self.checker.semantic().resolve_qualified_name(func)
            && qname.segments().get(1) == Some(&"metrics")
        {
            return true;
        }
        let name = match func {
            Expr::Name(n) => n.id.as_str(),
            Expr::Attribute(a) => a.attr.as_str(),
            _ => return false,
        };
        name.ends_with("_score") || name.ends_with("_loss") || name.ends_with("_error")
    }
}
