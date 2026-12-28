use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::whitespace::indentation;
use ruff_python_ast::{
    Arguments, CmpOp, ExceptHandler, Expr, ExprCall, ExprFString, ExprName, ExprSubscript,
    Operator, Stmt, StmtFunctionDef, UnaryOp,
};
use ruff_python_semantic::{BindingKind, ScopeId};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::FxHashSet;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::pandas::{
    has_comment, is_module_name, pad_adjacent_identifiers, parenthesized_if_multiline,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "optimize/repeated-mask",
    name: "repeated-mask",
    pack: Pack::Optimize,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Bind a repeated boolean mask once and reuse it across expressions.",
};

const MESSAGE: &str = "This function computes the same boolean mask or masked slice more than once. Bind the mask once and reuse it.";

struct TrackedMask<'a> {
    comparable: ComparableExpr<'a>,
    first_expr: &'a Expr,
    first_stmt: &'a Stmt,
    roots: FxHashSet<&'a str>,
    occurrences: Vec<TextRange>,
    can_hoist: bool,
}

struct RepeatedMaskFinding<'a> {
    first_expr: &'a Expr,
    first_stmt: &'a Stmt,
    occurrences: Vec<TextRange>,
    can_hoist: bool,
}

pub fn check<'a>(checker: &mut Checker<'a>, func: &'a StmtFunctionDef) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let scope_id = checker.scope_id_for_range(func.range());
    let mut findings = Vec::new();
    let mut run = || scan_suite(checker, scope_id, &func.body, &mut findings);
    if let Some(sid) = scope_id {
        checker.with_eval_scope(sid, run);
    } else {
        run();
    }
    if findings.is_empty() {
        return;
    }
    findings.sort_by_key(|f| f.occurrences[0].start());

    let mut used_names = collect_function_names(checker, func);
    for finding in findings {
        let fix = if finding.can_hoist {
            build_fix(checker, &finding, &mut used_names)
        } else {
            None
        };
        checker.report_full(&RULE, RULE.severity, finding.occurrences[0], MESSAGE, fix);
    }
}

#[derive(Default)]
struct BlockState<'a> {
    active: Vec<TrackedMask<'a>>,
    fresh_containers: FxHashSet<&'a str>,
    fresh_scalars: FxHashSet<&'a str>,
}

impl<'a> BlockState<'a> {
    fn reset_all(&mut self, findings: &mut Vec<RepeatedMaskFinding<'a>>) {
        flush_all(&mut self.active, findings);
        self.fresh_containers.clear();
        self.fresh_scalars.clear();
    }
}

fn scan_suite<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    suite: &'a [Stmt],
    findings: &mut Vec<RepeatedMaskFinding<'a>>,
) {
    let mut state = BlockState::default();

    for stmt in suite {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {
                // Nested functions/classes are visited separately by Checker, and their decorators
                // or class bodies may alias or mutate locals.
                state.reset_all(findings);
            }
            Stmt::If(if_stmt) => {
                let mut tracker =
                    BlockTracker::new(checker, func_scope, stmt, &mut state, findings);
                tracker.scan_condition(&if_stmt.test);
                state.reset_all(findings);
                scan_suite(checker, func_scope, &if_stmt.body, findings);
                for clause in &if_stmt.elif_else_clauses {
                    scan_suite(checker, func_scope, &clause.body, findings);
                }
            }
            Stmt::For(for_stmt) => {
                let mut tracker =
                    BlockTracker::new(checker, func_scope, stmt, &mut state, findings);
                tracker.scan_expr(&for_stmt.iter);
                state.reset_all(findings);
                scan_suite(checker, func_scope, &for_stmt.body, findings);
                scan_suite(checker, func_scope, &for_stmt.orelse, findings);
            }
            Stmt::While(while_stmt) => {
                state.reset_all(findings);
                scan_suite(checker, func_scope, &while_stmt.body, findings);
                scan_suite(checker, func_scope, &while_stmt.orelse, findings);
            }
            Stmt::With(with_stmt) => {
                state.reset_all(findings);
                scan_suite(checker, func_scope, &with_stmt.body, findings);
            }
            Stmt::Try(try_stmt) => {
                state.reset_all(findings);
                scan_suite(checker, func_scope, &try_stmt.body, findings);
                for handler in &try_stmt.handlers {
                    let ExceptHandler::ExceptHandler(h) = handler;
                    scan_suite(checker, func_scope, &h.body, findings);
                }
                scan_suite(checker, func_scope, &try_stmt.orelse, findings);
                scan_suite(checker, func_scope, &try_stmt.finalbody, findings);
            }
            Stmt::Match(match_stmt) => {
                state.reset_all(findings);
                for case in &match_stmt.cases {
                    scan_suite(checker, func_scope, &case.body, findings);
                }
            }
            _ => {
                let mut tracker =
                    BlockTracker::new(checker, func_scope, stmt, &mut state, findings);
                tracker.scan_simple_stmt(stmt);
            }
        }
    }

    flush_all(&mut state.active, findings);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MaskUse {
    /// Consumed immediately as a subscript mask, vectorized reduction receiver, or `NumPy` mask arg;
    /// the mask object's identity cannot escape.
    Consumed,
    /// Standalone mask value whose identity may escape into variables, containers, or returns.
    Escaping,
}

struct BlockTracker<'a, 'b> {
    checker: &'b Checker<'a>,
    func_scope: Option<ScopeId>,
    current_stmt: &'a Stmt,
    state: &'b mut BlockState<'a>,
    findings: &'b mut Vec<RepeatedMaskFinding<'a>>,
    stmt_had_effect: bool,
    in_debug_fstring: bool,
}

impl<'a, 'b> BlockTracker<'a, 'b> {
    fn new(
        checker: &'b Checker<'a>,
        func_scope: Option<ScopeId>,
        current_stmt: &'a Stmt,
        state: &'b mut BlockState<'a>,
        findings: &'b mut Vec<RepeatedMaskFinding<'a>>,
    ) -> Self {
        Self {
            checker,
            func_scope,
            current_stmt,
            state,
            findings,
            stmt_had_effect: false,
            in_debug_fstring: false,
        }
    }

    fn flush_all(&mut self) {
        self.stmt_had_effect = true;
        flush_all(&mut self.state.active, self.findings);
    }

    fn reset_all(&mut self) {
        self.stmt_had_effect = true;
        self.state.reset_all(self.findings);
    }

    fn invalidate_name(&mut self, name: &str) {
        let mut idx = 0;
        while idx < self.state.active.len() {
            if self.state.active[idx].roots.contains(name) {
                let entry = self.state.active.remove(idx);
                push_if_repeated(entry, self.findings);
            } else {
                idx += 1;
            }
        }
    }

    fn record_mask(&mut self, expr: &'a Expr, mask_use: MaskUse) {
        if !is_pure_repeatable_mask(self.checker, self.func_scope, expr) {
            return;
        }
        let roots = collect_expr_names(expr);
        if roots.is_empty() {
            return;
        }
        let hoistable_use = mask_use == MaskUse::Consumed && !self.in_debug_fstring;
        let comparable = ComparableExpr::from(expr);
        if let Some(existing) = self
            .state
            .active
            .iter_mut()
            .find(|m| m.comparable == comparable)
        {
            existing.occurrences.push(expr.range());
            if !hoistable_use {
                existing.can_hoist = false;
            }
        } else {
            self.state.active.push(TrackedMask {
                comparable,
                first_expr: expr,
                first_stmt: self.current_stmt,
                roots,
                occurrences: vec![expr.range()],
                can_hoist: !self.stmt_had_effect && hoistable_use,
            });
        }
    }

    fn scan_simple_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Assign(assign) => {
                self.scan_expr(&assign.value);
                if assign.targets.len() == 1 {
                    self.apply_write_target(&assign.targets[0], Some(&assign.value));
                } else {
                    // Multi-target assignment (`xs = ys = []`) aliases targets; never treat them as
                    // exclusive fresh containers.
                    self.escape_containers_in(&assign.value);
                    for target in &assign.targets {
                        self.apply_write_target(target, None);
                    }
                }
            }
            Stmt::AnnAssign(ann) => {
                if let Some(value) = ann.value.as_deref() {
                    self.scan_expr(value);
                    self.apply_write_target(&ann.target, Some(value));
                }
            }
            Stmt::AugAssign(aug) => {
                // Python evaluates the target (receiver + subscript index) before the RHS value.
                self.scan_aug_assign_target_exprs(&aug.target);
                self.scan_expr(&aug.value);
                self.apply_aug_assign_invalidation(&aug.target, &aug.value);
            }
            Stmt::Expr(expr_stmt) => self.scan_expr(&expr_stmt.value),
            Stmt::Return(ret) => {
                if let Some(value) = ret.value.as_deref() {
                    self.scan_expr(value);
                }
                self.flush_all();
            }
            Stmt::Assert(assert_stmt) => {
                self.scan_condition(&assert_stmt.test);
                if let Some(msg) = assert_stmt.msg.as_deref()
                    && expr_may_mutate(self.checker, self.func_scope, msg)
                {
                    self.reset_all();
                }
            }
            Stmt::Delete(del) => {
                for target in &del.targets {
                    self.apply_mutating_target(target);
                }
            }
            Stmt::Raise(raise) => {
                if let Some(exc) = raise.exc.as_deref() {
                    self.scan_expr(exc);
                }
                if let Some(cause) = raise.cause.as_deref() {
                    self.scan_expr(cause);
                }
                self.flush_all();
            }
            _ => {
                self.reset_all();
            }
        }
    }

    fn apply_write_target(&mut self, target: &'a Expr, value: Option<&'a Expr>) {
        match target {
            Expr::Name(name) => {
                let id = name.id.as_str();
                self.invalidate_name(id);
                if value.is_some_and(is_fresh_container_literal) {
                    self.state.fresh_containers.insert(id);
                    self.state.fresh_scalars.remove(id);
                } else if value.is_some_and(is_scalar_literal) {
                    self.state.fresh_scalars.insert(id);
                    self.state.fresh_containers.remove(id);
                } else {
                    self.state.fresh_containers.remove(id);
                    self.state.fresh_scalars.remove(id);
                    if let Some(val) = value {
                        self.escape_containers_in(val);
                    }
                }
            }
            Expr::Tuple(t) => {
                if let Some(val) = value {
                    self.escape_containers_in(val);
                }
                for elt in &t.elts {
                    self.apply_write_target(elt, None);
                }
            }
            Expr::List(l) => {
                if let Some(val) = value {
                    self.escape_containers_in(val);
                }
                for elt in &l.elts {
                    self.apply_write_target(elt, None);
                }
            }
            Expr::Starred(s) => {
                if let Some(val) = value {
                    self.escape_containers_in(val);
                }
                self.apply_write_target(&s.value, None);
            }
            _ => {
                if let Some(val) = value {
                    self.escape_containers_in(val);
                }
                self.apply_mutating_target(target);
            }
        }
    }

    fn scan_aug_assign_target_exprs(&mut self, target: &'a Expr) {
        match target {
            Expr::Subscript(sub) => {
                self.scan_expr(&sub.value);
                self.scan_subscript_indices(sub);
            }
            Expr::Attribute(attr) => {
                self.scan_expr(&attr.value);
            }
            _ => {}
        }
    }

    fn apply_aug_assign_invalidation(&mut self, target: &'a Expr, value: &'a Expr) {
        if let Expr::Name(name) = target
            && self.state.fresh_scalars.contains(name.id.as_str())
        {
            self.invalidate_name(name.id.as_str());
            if !is_scalar_literal(value) {
                self.state.fresh_scalars.remove(name.id.as_str());
            }
            return;
        }
        // `view += 1` and `cols["a"] += 10` call `__iadd__`, which can mutate aliased arrays in
        // place even when `cols` itself is a fresh container.
        self.reset_all();
    }

    fn apply_mutating_target(&mut self, target: &'a Expr) {
        match target {
            Expr::Name(name) => {
                let id = name.id.as_str();
                self.invalidate_name(id);
                self.state.fresh_containers.remove(id);
                self.state.fresh_scalars.remove(id);
            }
            Expr::Subscript(sub) => {
                // Evaluate the receiver before the subscript index so `mutate(x)[x > 0] = 3`
                // flushes active masks before scanning `x > 0`.
                self.scan_expr(&sub.value);
                self.scan_subscript_indices(sub);
                if let Expr::Name(name) = sub.value.as_ref()
                    && self.state.fresh_containers.contains(name.id.as_str())
                {
                    self.invalidate_name(name.id.as_str());
                } else {
                    self.reset_all();
                }
            }
            Expr::Attribute(attr) => {
                self.scan_expr(&attr.value);
                self.reset_all();
            }
            _ => {
                self.reset_all();
            }
        }
    }

    fn escape_containers_in(&mut self, expr: &Expr) {
        for name in collect_expr_names(expr) {
            self.state.fresh_containers.remove(name);
        }
    }

    fn scan_condition(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Compare(c) => {
                for operand in c.operands.iter().take(2) {
                    self.scan_expr(operand);
                }
                if c.operands
                    .iter()
                    .skip(2)
                    .any(|op| expr_may_mutate(self.checker, self.func_scope, op))
                {
                    self.reset_all();
                }
            }
            Expr::BoolOp(b) => {
                if let Some(first) = b.values.first() {
                    self.scan_condition(first);
                }
                if b.values
                    .iter()
                    .skip(1)
                    .any(|v| expr_may_mutate(self.checker, self.func_scope, v))
                {
                    self.reset_all();
                }
            }
            Expr::UnaryOp(u) if u.op == UnaryOp::Not => self.scan_condition(&u.operand),
            _ => self.scan_expr(expr),
        }
    }

    fn scan_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Subscript(sub) => self.scan_subscript(sub),
            Expr::Call(call) => self.scan_call(expr, call),
            Expr::BinOp(b) if is_bitwise_mask_expr(self.checker, expr) => {
                if expr_may_mutate(self.checker, self.func_scope, expr) {
                    self.scan_expr(&b.left);
                    self.scan_expr(&b.right);
                } else {
                    self.record_mask(expr, MaskUse::Escaping);
                }
            }
            Expr::UnaryOp(u)
                if u.op == UnaryOp::Invert && contains_mask_leaf(self.checker, &u.operand) =>
            {
                if expr_may_mutate(self.checker, self.func_scope, expr) {
                    self.scan_expr(&u.operand);
                } else {
                    self.record_mask(expr, MaskUse::Escaping);
                }
            }
            Expr::BinOp(b) => {
                self.scan_expr(&b.left);
                self.scan_expr(&b.right);
            }
            Expr::UnaryOp(u) => self.scan_expr(&u.operand),
            Expr::Compare(c) => {
                for operand in c.operands.iter().take(2) {
                    self.scan_expr(operand);
                }
                if c.operands
                    .iter()
                    .skip(2)
                    .any(|op| expr_may_mutate(self.checker, self.func_scope, op))
                {
                    self.reset_all();
                }
            }
            Expr::Attribute(a) => self.scan_expr(&a.value),
            Expr::List(l) => self.scan_exprs(&l.elts),
            Expr::Tuple(t) => self.scan_exprs(&t.elts),
            Expr::Set(s) => self.scan_exprs(&s.elts),
            Expr::Dict(d) => {
                for item in &d.items {
                    if let Some(key) = &item.key {
                        self.scan_expr(key);
                    }
                    self.scan_expr(&item.value);
                }
            }
            Expr::Starred(s) => self.scan_expr(&s.value),
            Expr::Slice(s) => {
                for bound in [&s.lower, &s.upper, &s.step].into_iter().flatten() {
                    self.scan_expr(bound);
                }
            }
            Expr::FString(fstr) => self.scan_fstring(fstr),
            Expr::TString(tstr) => {
                for part in &tstr.value {
                    for interp in part.elements.interpolations() {
                        let prev = self.in_debug_fstring;
                        self.in_debug_fstring |= interp.debug_text.is_some();
                        self.scan_expr(&interp.expression);
                        if let Some(spec) = &interp.format_spec {
                            for inner in spec.elements.interpolations() {
                                self.scan_expr(&inner.expression);
                            }
                        }
                        self.in_debug_fstring = prev;
                    }
                }
            }
            Expr::Named(n) => {
                self.stmt_had_effect = true;
                self.scan_expr(&n.value);
                self.apply_write_target(&n.target, Some(&n.value));
            }
            Expr::If(ternary) => {
                self.scan_condition(&ternary.test);
                if expr_may_mutate(self.checker, self.func_scope, &ternary.body)
                    || expr_may_mutate(self.checker, self.func_scope, &ternary.orelse)
                {
                    self.reset_all();
                }
            }
            Expr::BoolOp(bool_op) => {
                if let Some(first) = bool_op.values.first() {
                    self.scan_expr(first);
                }
                if bool_op
                    .values
                    .iter()
                    .skip(1)
                    .any(|v| expr_may_mutate(self.checker, self.func_scope, v))
                {
                    self.reset_all();
                }
            }
            Expr::Lambda(lambda) => {
                // Default arguments of a lambda execute immediately when the lambda is created.
                if let Some(params) = &lambda.parameters {
                    for param in params.iter_non_variadic_params() {
                        if let Some(default) = param.default() {
                            self.scan_expr(default);
                        }
                    }
                }
            }
            Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) | Expr::Generator(_) => {
                if expr_may_mutate(self.checker, self.func_scope, expr) {
                    self.reset_all();
                }
            }
            Expr::Await(_) | Expr::Yield(_) | Expr::YieldFrom(_) => {
                self.reset_all();
            }
            _ => {}
        }
    }

    fn scan_exprs(&mut self, exprs: &'a [Expr]) {
        for elt in exprs {
            self.scan_expr(elt);
        }
    }

    fn scan_fstring(&mut self, fstr: &'a ExprFString) {
        for part in fstr.value.f_strings() {
            for interp in part.elements.interpolations() {
                let prev = self.in_debug_fstring;
                self.in_debug_fstring |= interp.debug_text.is_some();
                self.scan_expr(&interp.expression);
                if let Some(spec) = &interp.format_spec {
                    for inner in spec.elements.interpolations() {
                        self.scan_expr(&inner.expression);
                    }
                }
                self.in_debug_fstring = prev;
            }
        }
    }

    fn scan_subscript(&mut self, sub: &'a ExprSubscript) {
        self.scan_expr(&sub.value);
        self.scan_subscript_indices(sub);
    }

    fn scan_subscript_indices(&mut self, sub: &'a ExprSubscript) {
        let is_loc = matches!(
            sub.value.as_ref(),
            Expr::Attribute(attr) if attr.attr.as_str() == "loc"
        );
        if is_loc
            && let Expr::Tuple(tuple) = sub.slice.as_ref()
            && let [row_sel, col_sel] = tuple.elts.as_slice()
        {
            if is_boolean_mask_expr(self.checker, row_sel)
                && !expr_may_mutate(self.checker, self.func_scope, row_sel)
            {
                self.record_mask(row_sel, MaskUse::Consumed);
            } else {
                self.scan_expr(row_sel);
            }
            self.scan_expr(col_sel);
            return;
        }
        if is_boolean_mask_expr(self.checker, &sub.slice)
            && !expr_may_mutate(self.checker, self.func_scope, &sub.slice)
        {
            self.record_mask(&sub.slice, MaskUse::Consumed);
        } else {
            self.scan_expr(&sub.slice);
        }
    }

    fn scan_call(&mut self, expr: &'a Expr, call: &'a ExprCall) {
        if is_mask_call(self.checker, call)
            && !expr_may_mutate_args(self.checker, self.func_scope, &call.arguments)
        {
            let receiver_mutates = match call.func.as_ref() {
                Expr::Attribute(attr) => {
                    expr_may_mutate(self.checker, self.func_scope, &attr.value)
                }
                _ => false,
            };
            if !receiver_mutates {
                self.record_mask(expr, MaskUse::Escaping);
                return;
            }
        }

        // Vectorized reduction directly on a mask, e.g. `(df["a"] > 1).sum()` or `x.isna().any()`.
        if let Expr::Attribute(attr) = call.func.as_ref()
            && is_readonly_method_shallow(self.checker, attr, &call.arguments)
            && is_boolean_mask_expr(self.checker, &attr.value)
            && !expr_may_mutate(self.checker, self.func_scope, &attr.value)
        {
            self.record_mask(&attr.value, MaskUse::Consumed);
            self.scan_call_args(&call.arguments);
            if call_has_eager_mutating_lambda(self.checker, self.func_scope, call) {
                self.reset_all();
            }
            return;
        }

        // `np.where(mask, ...)` / `np.count_nonzero(mask)` / `np.nonzero(mask)`.
        if is_mask_consuming_numpy_call(self.checker, call)
            && let Some(first_arg) = call.arguments.args.first()
            && is_boolean_mask_expr(self.checker, first_arg)
            && !expr_may_mutate(self.checker, self.func_scope, first_arg)
        {
            self.scan_expr(&call.func);
            self.record_mask(first_arg, MaskUse::Consumed);
            for arg in call.arguments.args.iter().skip(1) {
                self.scan_expr(arg);
            }
            for kw in &call.arguments.keywords {
                self.scan_expr(&kw.value);
            }
            if !is_readonly_call_shallow(self.checker, self.func_scope, call) {
                self.reset_all();
            }
            return;
        }

        self.scan_expr(&call.func);
        self.scan_call_args(&call.arguments);

        if let Some(container_name) =
            fresh_container_append_name(call, &self.state.fresh_containers)
        {
            self.stmt_had_effect = true;
            self.invalidate_name(container_name);
            for arg in &call.arguments.args {
                self.escape_containers_in(arg);
            }
            for kw in &call.arguments.keywords {
                self.escape_containers_in(&kw.value);
            }
            return;
        }
        if !is_readonly_call_shallow(self.checker, self.func_scope, call)
            || call_has_eager_mutating_lambda(self.checker, self.func_scope, call)
        {
            self.reset_all();
        }
    }

    fn scan_call_args(&mut self, arguments: &'a Arguments) {
        for arg in &arguments.args {
            self.scan_expr(arg);
        }
        for kw in &arguments.keywords {
            self.scan_expr(&kw.value);
        }
    }
}

fn flush_all<'a>(active: &mut Vec<TrackedMask<'a>>, findings: &mut Vec<RepeatedMaskFinding<'a>>) {
    for entry in active.drain(..) {
        push_if_repeated(entry, findings);
    }
}

fn push_if_repeated<'a>(mut entry: TrackedMask<'a>, findings: &mut Vec<RepeatedMaskFinding<'a>>) {
    if entry.occurrences.len() >= 2 {
        entry.occurrences.sort_by_key(Ranged::start);
        findings.push(RepeatedMaskFinding {
            first_expr: entry.first_expr,
            first_stmt: entry.first_stmt,
            occurrences: entry.occurrences,
            can_hoist: entry.can_hoist,
        });
    }
}

fn is_comparison_mask(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Compare(c)
            if c.ops.len() == 1
                && matches!(
                    c.ops[0],
                    CmpOp::Eq | CmpOp::NotEq | CmpOp::Lt | CmpOp::LtE | CmpOp::Gt | CmpOp::GtE
                )
    )
}

fn is_bitwise_mask_expr(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::BinOp(b) = expr else {
        return false;
    };
    matches!(b.op, Operator::BitAnd | Operator::BitOr | Operator::BitXor)
        && contains_mask_leaf(checker, &b.left)
        && contains_mask_leaf(checker, &b.right)
}

fn contains_mask_leaf(checker: &Checker<'_>, expr: &Expr) -> bool {
    match expr {
        Expr::Compare(_) => is_comparison_mask(expr),
        Expr::UnaryOp(u) if u.op == UnaryOp::Invert => contains_mask_leaf(checker, &u.operand),
        Expr::BinOp(b) if matches!(b.op, Operator::BitAnd | Operator::BitOr | Operator::BitXor) => {
            contains_mask_leaf(checker, &b.left) || contains_mask_leaf(checker, &b.right)
        }
        Expr::Call(call) => is_mask_call(checker, call),
        _ => false,
    }
}

fn is_boolean_mask_expr(checker: &Checker<'_>, expr: &Expr) -> bool {
    is_comparison_mask(expr)
        || is_bitwise_mask_expr(checker, expr)
        || matches!(expr, Expr::UnaryOp(u) if u.op == UnaryOp::Invert && contains_mask_leaf(checker, &u.operand))
        || matches!(expr, Expr::Call(call) if is_mask_call(checker, call))
}

fn is_mask_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if call
        .arguments
        .keywords
        .iter()
        .any(|kw| kw.arg.is_none() || kw.arg.as_deref() == Some("out"))
    {
        return false;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    match attr.attr.as_str() {
        "isin" | "between" | "duplicated" => true,
        "isna" | "isnull" | "notna" | "notnull" => {
            if is_module_name(checker, &attr.value) {
                checker.resolves_unambiguously_to_module(&call.func, "pandas")
            } else {
                true
            }
        }
        // Require `.str.<method>` so plain Python `str.startswith` / `re.Pattern.match` never fire.
        "contains" | "startswith" | "endswith" | "match" | "fullmatch" => {
            matches!(attr.value.as_ref(), Expr::Attribute(inner) if inner.attr.as_str() == "str")
        }
        // Require resolved NumPy functions with unary positional signature (no positional `out`).
        "isnan" | "isfinite" | "isinf" => {
            call.arguments.args.len() == 1
                && checker
                    .semantic()
                    .matches_qualified_name(&call.func, &["numpy", attr.attr.as_str()])
                && checker.resolves_unambiguously_to_module(&call.func, "numpy")
        }
        _ => false,
    }
}

fn is_mask_consuming_numpy_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if call
        .arguments
        .keywords
        .iter()
        .any(|kw| kw.arg.is_none() || kw.arg.as_deref() == Some("out"))
    {
        return false;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    matches!(
        attr.attr.as_str(),
        "where" | "count_nonzero" | "nonzero" | "argwhere" | "flatnonzero"
    ) && checker
        .semantic()
        .matches_qualified_name(&call.func, &["numpy", attr.attr.as_str()])
        && checker.resolves_unambiguously_to_module(&call.func, "numpy")
}

fn is_fresh_container_literal(expr: &Expr) -> bool {
    match expr {
        Expr::List(l) => l.elts.is_empty(),
        Expr::Dict(d) => d.items.is_empty(),
        Expr::Set(s) => s.elts.is_empty(),
        Expr::Call(call) if call.arguments.is_empty() => matches!(
            call.func.as_ref(),
            Expr::Name(n) if matches!(n.id.as_str(), "list" | "dict" | "set")
        ),
        _ => false,
    }
}

fn is_scalar_literal(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(_)
        | Expr::StringLiteral(_)
        | Expr::BytesLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_) => true,
        Expr::UnaryOp(u) => {
            matches!(u.op, UnaryOp::UAdd | UnaryOp::USub) && u.operand.is_number_literal_expr()
        }
        _ => false,
    }
}

fn fresh_container_append_name<'a>(
    call: &'a ExprCall,
    fresh_containers: &FxHashSet<&'a str>,
) -> Option<&'a str> {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return None;
    };
    let Expr::Name(name) = attr.value.as_ref() else {
        return None;
    };
    (fresh_containers.contains(name.id.as_str())
        && matches!(attr.attr.as_str(), "append" | "extend" | "add"))
    .then_some(name.id.as_str())
}

fn is_eager_callback_method(method: &str) -> bool {
    matches!(method, "assign" | "where" | "mask" | "rename")
}

/// Shallow read-only check on a method call (does not recursively walk argument subtrees, keeping
/// mutation analysis strictly O(N) on deeply nested lambdas).
fn is_readonly_method_shallow(
    checker: &Checker<'_>,
    attr: &ruff_python_ast::ExprAttribute,
    arguments: &Arguments,
) -> bool {
    if arguments.args.iter().any(Expr::is_starred_expr)
        || arguments.keywords.iter().any(|kw| {
            kw.arg.is_none()
                || kw.arg.as_deref() == Some("out")
                || (kw.arg.as_deref() == Some("inplace")
                    && !matches!(kw.value, Expr::BooleanLiteral(ref b) if !b.value))
        })
    {
        return false;
    }
    let method = attr.attr.as_str();
    let on_module = is_module_name(checker, &attr.value);
    let nargs = arguments.args.len();
    match method {
        // Unary NumPy ufuncs & reductions whose 2nd positional arg can be `out` (e.g. `np.abs(x, x)`,
        // `y.max(0, x)`, `y.round(0, x)`).
        "abs" | "round" | "min" | "max" | "any" | "all" | "argmin" | "argmax" | "isnan"
        | "isfinite" | "isinf" | "logical_not" | "sqrt" | "log" | "exp" | "sin" | "cos" => {
            nargs <= 1
        }
        // Reductions whose positional `out` sits at index 2 on ndarray or index 2/3 on `np.*`.
        "sum" | "mean" | "std" | "var" | "prod" | "cumsum" | "cumprod" | "cummin" | "cummax"
        | "median" | "quantile" => {
            if on_module {
                nargs <= 2
            } else {
                nargs <= 1
            }
        }
        "logical_and" | "logical_or" => nargs <= 2,
        "clip" => {
            if on_module {
                nargs <= 3
            } else {
                nargs <= 2
            }
        }
        "count" | "nunique" | "unique" | "describe" | "value_counts" | "head" | "tail" | "copy"
        | "astype" | "to_numpy" | "to_list" | "tolist" | "item" | "idxmin" | "idxmax" | "isna"
        | "isnull" | "notna" | "notnull" | "isin" | "between" | "duplicated" | "diff" | "shift"
        | "pct_change" | "fillna" | "dropna" | "sort_values" | "sort_index" | "reset_index"
        | "groupby" | "rolling" | "expanding" | "ewm" | "resample" | "where" | "mask"
        | "select" | "filter" | "query" | "assign" | "rename" | "drop" | "merge" | "join"
        | "contains" | "startswith" | "endswith" | "match" | "fullmatch" | "lower" | "upper"
        | "strip" | "replace" | "slice" | "len" | "get" | "keys" | "items" | "values"
        | "count_nonzero" | "nonzero" | "argwhere" | "flatnonzero" | "array" | "asarray"
        | "Series" | "DataFrame" => true,
        _ => false,
    }
}

fn is_unshadowed_builtin(
    checker: &Checker<'_>,
    name: &ExprName,
    func_scope: Option<ScopeId>,
) -> bool {
    let semantic = checker.semantic();
    if let Some(bid) = semantic.resolve_name(name) {
        return matches!(semantic.binding(bid).kind, BindingKind::Builtin);
    }
    let scope_id = func_scope.unwrap_or(semantic.scope_id);
    for sid in semantic.scopes.ancestor_ids(scope_id) {
        let scope = &semantic.scopes[sid];
        if scope.uses_star_imports() || scope.get(name.id.as_str()).is_some() {
            return false;
        }
    }
    true
}

fn is_readonly_call_shallow(
    checker: &Checker<'_>,
    func_scope: Option<ScopeId>,
    call: &ExprCall,
) -> bool {
    match call.func.as_ref() {
        Expr::Attribute(attr) => is_readonly_method_shallow(checker, attr, &call.arguments),
        Expr::Name(name) => {
            !call.arguments.args.iter().any(Expr::is_starred_expr)
                && !call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
                && matches!(
                    name.id.as_str(),
                    "len"
                        | "sum"
                        | "min"
                        | "max"
                        | "abs"
                        | "round"
                        | "all"
                        | "any"
                        | "int"
                        | "float"
                        | "bool"
                        | "str"
                        | "tuple"
                        | "list"
                        | "set"
                        | "dict"
                        | "frozenset"
                        | "sorted"
                        | "reversed"
                        | "enumerate"
                        | "zip"
                        | "range"
                        | "isinstance"
                        | "issubclass"
                        | "type"
                        | "getattr"
                        | "hasattr"
                )
                && is_unshadowed_builtin(checker, name, func_scope)
        }
        _ => false,
    }
}

/// Single-pass O(N) mutation detector. Visits each AST node at most once even on deeply nested
/// `assign(c=lambda x: ...)` chains.
struct MutationCheck<'a, 'b> {
    checker: &'b Checker<'a>,
    func_scope: Option<ScopeId>,
    eager_lambdas: bool,
    reject_impure_constructs: bool,
    found: bool,
}

impl<'a> Visitor<'a> for MutationCheck<'a, '_> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.found {
            return;
        }
        match expr {
            Expr::Named(_) | Expr::Await(_) | Expr::Yield(_) | Expr::YieldFrom(_) => {
                self.found = true;
            }
            Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) | Expr::Generator(_)
                if self.reject_impure_constructs =>
            {
                self.found = true;
            }
            Expr::Lambda(lambda) => {
                if self.reject_impure_constructs {
                    self.found = true;
                    return;
                }
                if let Some(params) = &lambda.parameters {
                    for param in params.iter_non_variadic_params() {
                        if let Some(default) = param.default() {
                            self.visit_expr(default);
                        }
                    }
                }
                if self.eager_lambdas {
                    self.visit_expr(&lambda.body);
                }
            }
            Expr::Call(call) => {
                if !is_readonly_call_shallow(self.checker, self.func_scope, call) {
                    self.found = true;
                    return;
                }
                self.visit_expr(&call.func);
                let prev = self.eager_lambdas;
                if matches!(
                    call.func.as_ref(),
                    Expr::Attribute(attr) if is_eager_callback_method(attr.attr.as_str())
                ) {
                    self.eager_lambdas = true;
                }
                for arg in &call.arguments.args {
                    self.visit_expr(arg);
                }
                for kw in &call.arguments.keywords {
                    self.visit_expr(&kw.value);
                }
                self.eager_lambdas = prev;
            }
            _ => visitor::walk_expr(self, expr),
        }
    }
}

fn call_has_eager_mutating_lambda<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    call: &'a ExprCall,
) -> bool {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    if !is_eager_callback_method(attr.attr.as_str()) {
        return false;
    }
    let mut check = MutationCheck {
        checker,
        func_scope,
        eager_lambdas: true,
        reject_impure_constructs: false,
        found: false,
    };
    for arg in &call.arguments.args {
        if matches!(arg, Expr::Lambda(_)) {
            check.visit_expr(arg);
        }
    }
    for kw in &call.arguments.keywords {
        if matches!(kw.value, Expr::Lambda(_)) {
            check.visit_expr(&kw.value);
        }
    }
    check.found
}

fn expr_may_mutate<'a>(checker: &Checker<'a>, func_scope: Option<ScopeId>, expr: &'a Expr) -> bool {
    let mut check = MutationCheck {
        checker,
        func_scope,
        eager_lambdas: false,
        reject_impure_constructs: false,
        found: false,
    };
    check.visit_expr(expr);
    check.found
}

fn expr_may_mutate_args<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    arguments: &'a Arguments,
) -> bool {
    arguments
        .args
        .iter()
        .any(|a| expr_may_mutate(checker, func_scope, a))
        || arguments
            .keywords
            .iter()
            .any(|kw| expr_may_mutate(checker, func_scope, &kw.value))
}

fn is_pure_repeatable_mask<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    expr: &'a Expr,
) -> bool {
    let mut check = MutationCheck {
        checker,
        func_scope,
        eager_lambdas: false,
        reject_impure_constructs: true,
        found: false,
    };
    check.visit_expr(expr);
    !check.found
}

fn collect_expr_names(expr: &Expr) -> FxHashSet<&str> {
    struct NameCollector<'a> {
        names: FxHashSet<&'a str>,
    }
    impl<'a> Visitor<'a> for NameCollector<'a> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if let Expr::Name(n) = expr {
                self.names.insert(n.id.as_str());
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut collector = NameCollector {
        names: FxHashSet::default(),
    };
    collector.visit_expr(expr);
    collector.names
}

fn collect_function_names(checker: &Checker<'_>, func: &StmtFunctionDef) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    for param in &func.parameters {
        names.insert(param.name().to_string());
    }
    if let Some(scope_id) = checker.scope_id_for_range(func.range()) {
        for (bound_name, _) in checker.semantic().scopes[scope_id].bindings() {
            names.insert(bound_name.to_string());
        }
    }
    let _ = any_over_body(&func.body, |expr| {
        if let Expr::Name(n) = expr {
            names.insert(n.id.to_string());
        }
        false
    });
    names
}

fn allocate_mask_name(checker: &Checker<'_>, used: &mut FxHashSet<String>) -> String {
    let available = |candidate: &str, used: &FxHashSet<String>| {
        !used.contains(candidate) && !checker.semantic().has_builtin_binding(candidate)
    };
    if available("mask", used) {
        used.insert("mask".to_string());
        return "mask".to_string();
    }
    let mut index = 2usize;
    loop {
        let candidate = format!("mask_{index}");
        if available(&candidate, used) {
            used.insert(candidate.clone());
            return candidate;
        }
        index += 1;
    }
}

fn build_fix<'a>(
    checker: &Checker<'a>,
    finding: &RepeatedMaskFinding<'a>,
    used_names: &mut FxHashSet<String>,
) -> Option<Fix> {
    if finding
        .occurrences
        .iter()
        .any(|&range| has_comment(checker, range))
    {
        return None;
    }
    let indent = indentation(checker.source(), finding.first_stmt)?;
    let var_name = allocate_mask_name(checker, used_names);
    let mask_source =
        parenthesized_if_multiline(checker, finding.first_expr, finding.first_expr.range());
    let nl = checker.stylist().line_ending().as_str();
    let binding_stmt = format!("{var_name} = {mask_source}{nl}{indent}");

    let insert = Edit::insertion(binding_stmt, finding.first_stmt.start());
    let source = checker.source();
    let replacements = finding.occurrences.iter().map(|&range| {
        Edit::range_replacement(
            pad_adjacent_identifiers(source, range, var_name.clone()),
            range,
        )
    });
    Some(Fix::unsafe_edits(insert, replacements))
}
