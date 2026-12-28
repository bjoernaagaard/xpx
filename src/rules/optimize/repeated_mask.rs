use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::{any_over_body, any_over_expr};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::whitespace::indentation;
use ruff_python_ast::{
    Arguments, CmpOp, ExceptHandler, Expr, ExprCall, ExprSubscript, Operator, Stmt,
    StmtFunctionDef, UnaryOp,
};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::FxHashSet;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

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
}

struct RepeatedMaskFinding<'a> {
    first_expr: &'a Expr,
    first_stmt: &'a Stmt,
    occurrences: Vec<TextRange>,
}

pub fn check<'a>(checker: &mut Checker<'a>, func: &'a StmtFunctionDef) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let mut findings = Vec::new();
    scan_suite(&func.body, &mut findings);
    if findings.is_empty() {
        return;
    }
    findings.sort_by_key(|f| f.occurrences[0].start());

    let mut used_names = collect_function_names(func);
    for finding in findings {
        let fix = build_fix(checker, &finding, &mut used_names);
        checker.report_full(&RULE, RULE.severity, finding.occurrences[0], MESSAGE, fix);
    }
}

fn scan_suite<'a>(suite: &'a [Stmt], findings: &mut Vec<RepeatedMaskFinding<'a>>) {
    let mut active: Vec<TrackedMask<'a>> = Vec::new();
    let mut fresh_containers: FxHashSet<&'a str> = FxHashSet::default();

    for stmt in suite {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {
                // Nested functions/classes are visited separately by Checker.
                flush_all(&mut active, findings);
            }
            Stmt::If(if_stmt) => {
                let mut tracker =
                    BlockTracker::new(stmt, &mut active, &mut fresh_containers, findings);
                tracker.scan_condition(&if_stmt.test);
                flush_all(&mut active, findings);
                fresh_containers.clear();
                scan_suite(&if_stmt.body, findings);
                for clause in &if_stmt.elif_else_clauses {
                    scan_suite(&clause.body, findings);
                }
            }
            Stmt::For(for_stmt) => {
                let mut tracker =
                    BlockTracker::new(stmt, &mut active, &mut fresh_containers, findings);
                tracker.scan_expr(&for_stmt.iter);
                flush_all(&mut active, findings);
                fresh_containers.clear();
                scan_suite(&for_stmt.body, findings);
                scan_suite(&for_stmt.orelse, findings);
            }
            Stmt::While(while_stmt) => {
                flush_all(&mut active, findings);
                fresh_containers.clear();
                scan_suite(&while_stmt.body, findings);
                scan_suite(&while_stmt.orelse, findings);
            }
            Stmt::With(with_stmt) => {
                flush_all(&mut active, findings);
                fresh_containers.clear();
                scan_suite(&with_stmt.body, findings);
            }
            Stmt::Try(try_stmt) => {
                flush_all(&mut active, findings);
                fresh_containers.clear();
                scan_suite(&try_stmt.body, findings);
                for handler in &try_stmt.handlers {
                    let ExceptHandler::ExceptHandler(h) = handler;
                    scan_suite(&h.body, findings);
                }
                scan_suite(&try_stmt.orelse, findings);
                scan_suite(&try_stmt.finalbody, findings);
            }
            Stmt::Match(match_stmt) => {
                flush_all(&mut active, findings);
                fresh_containers.clear();
                for case in &match_stmt.cases {
                    scan_suite(&case.body, findings);
                }
            }
            _ => {
                let mut tracker =
                    BlockTracker::new(stmt, &mut active, &mut fresh_containers, findings);
                tracker.scan_simple_stmt(stmt);
            }
        }
    }

    flush_all(&mut active, findings);
}

struct BlockTracker<'a, 'b> {
    current_stmt: &'a Stmt,
    active: &'b mut Vec<TrackedMask<'a>>,
    fresh_containers: &'b mut FxHashSet<&'a str>,
    findings: &'b mut Vec<RepeatedMaskFinding<'a>>,
}

impl<'a, 'b> BlockTracker<'a, 'b> {
    fn new(
        current_stmt: &'a Stmt,
        active: &'b mut Vec<TrackedMask<'a>>,
        fresh_containers: &'b mut FxHashSet<&'a str>,
        findings: &'b mut Vec<RepeatedMaskFinding<'a>>,
    ) -> Self {
        Self {
            current_stmt,
            active,
            fresh_containers,
            findings,
        }
    }

    fn flush_all(&mut self) {
        flush_all(self.active, self.findings);
    }

    fn invalidate_name(&mut self, name: &str) {
        let mut idx = 0;
        while idx < self.active.len() {
            if self.active[idx].roots.contains(name) {
                let entry = self.active.remove(idx);
                push_if_repeated(entry, self.findings);
            } else {
                idx += 1;
            }
        }
    }

    fn record_mask(&mut self, expr: &'a Expr) {
        if !is_pure_repeatable_mask(expr) {
            return;
        }
        let roots = collect_expr_names(expr);
        if roots.is_empty() {
            return;
        }
        let comparable = ComparableExpr::from(expr);
        if let Some(existing) = self.active.iter_mut().find(|m| m.comparable == comparable) {
            existing.occurrences.push(expr.range());
        } else {
            self.active.push(TrackedMask {
                comparable,
                first_expr: expr,
                first_stmt: self.current_stmt,
                roots,
                occurrences: vec![expr.range()],
            });
        }
    }

    fn scan_simple_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Assign(assign) => {
                self.scan_expr(&assign.value);
                for target in &assign.targets {
                    self.apply_write_target(target, Some(&assign.value));
                }
            }
            Stmt::AnnAssign(ann) => {
                if let Some(value) = ann.value.as_deref() {
                    self.scan_expr(value);
                    self.apply_write_target(&ann.target, Some(value));
                }
            }
            Stmt::AugAssign(aug) => {
                self.scan_expr(&aug.value);
                self.apply_mutating_target(&aug.target);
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
                if let Some(msg) = assert_stmt.msg.as_deref() {
                    self.scan_expr(msg);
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
                self.flush_all();
            }
        }
    }

    fn apply_write_target(&mut self, target: &'a Expr, value: Option<&'a Expr>) {
        match target {
            Expr::Name(name) => {
                let id = name.id.as_str();
                self.invalidate_name(id);
                if value.is_some_and(is_fresh_container_literal) {
                    self.fresh_containers.insert(id);
                } else {
                    self.fresh_containers.remove(id);
                    // Aliasing a fresh container to another name means it is no longer exclusive.
                    if let Some(Expr::Name(src)) = value {
                        self.fresh_containers.remove(src.id.as_str());
                    }
                }
            }
            Expr::Tuple(t) => {
                for elt in &t.elts {
                    self.apply_write_target(elt, None);
                }
            }
            Expr::List(l) => {
                for elt in &l.elts {
                    self.apply_write_target(elt, None);
                }
            }
            Expr::Starred(s) => self.apply_write_target(&s.value, None),
            _ => self.apply_mutating_target(target),
        }
    }

    fn apply_mutating_target(&mut self, target: &'a Expr) {
        match target {
            Expr::Name(name) => {
                let id = name.id.as_str();
                self.invalidate_name(id);
                self.fresh_containers.remove(id);
            }
            Expr::Subscript(sub) => {
                self.scan_expr(&sub.slice);
                if let Expr::Name(name) = sub.value.as_ref()
                    && self.fresh_containers.contains(name.id.as_str())
                {
                    self.invalidate_name(name.id.as_str());
                } else {
                    // Subscript write through any non-fresh object can mutate an aliased array/frame.
                    self.flush_all();
                    self.fresh_containers.clear();
                }
            }
            _ => {
                // Attribute write or complex mutation target can mutate aliased objects.
                self.flush_all();
                self.fresh_containers.clear();
            }
        }
    }

    fn scan_condition(&mut self, expr: &'a Expr) {
        // Bare scalar conditions (`if x > 0:`) are not boolean array masks, so descend into their
        // subexpressions to catch nested masks like `if df[df["a"] > 1].empty:`.
        match expr {
            Expr::Compare(c) => {
                for operand in &c.operands {
                    self.scan_expr(operand);
                }
            }
            Expr::BoolOp(b) => {
                if let Some(first) = b.values.first() {
                    self.scan_condition(first);
                }
                if b.values.iter().skip(1).any(expr_may_mutate) {
                    self.flush_all();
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
            Expr::BinOp(b) if is_bitwise_mask_expr(expr) => {
                if expr_may_mutate(expr) {
                    self.scan_expr(&b.left);
                    self.scan_expr(&b.right);
                } else {
                    self.record_mask(expr);
                }
            }
            Expr::UnaryOp(u) if u.op == UnaryOp::Invert && contains_mask_leaf(&u.operand) => {
                if expr_may_mutate(expr) {
                    self.scan_expr(&u.operand);
                } else {
                    self.record_mask(expr);
                }
            }
            Expr::BinOp(b) => {
                self.scan_expr(&b.left);
                self.scan_expr(&b.right);
            }
            Expr::UnaryOp(u) => self.scan_expr(&u.operand),
            Expr::Compare(c) => {
                for operand in &c.operands {
                    self.scan_expr(operand);
                }
            }
            Expr::Attribute(a) => self.scan_expr(&a.value),
            Expr::List(l) => {
                for elt in &l.elts {
                    self.scan_expr(elt);
                }
            }
            Expr::Tuple(t) => {
                for elt in &t.elts {
                    self.scan_expr(elt);
                }
            }
            Expr::Set(s) => {
                for elt in &s.elts {
                    self.scan_expr(elt);
                }
            }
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
            Expr::Named(n) => {
                self.scan_expr(&n.value);
                self.apply_write_target(&n.target, Some(&n.value));
            }
            Expr::If(ternary) => {
                self.scan_condition(&ternary.test);
                if expr_may_mutate(&ternary.body) || expr_may_mutate(&ternary.orelse) {
                    self.flush_all();
                }
            }
            Expr::BoolOp(bool_op) => {
                if let Some(first) = bool_op.values.first() {
                    self.scan_expr(first);
                }
                if bool_op.values.iter().skip(1).any(expr_may_mutate) {
                    self.flush_all();
                }
            }
            Expr::Lambda(_) => {}
            Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) | Expr::Generator(_) => {
                if expr_may_mutate(expr) {
                    self.flush_all();
                }
            }
            Expr::Await(_) | Expr::Yield(_) | Expr::YieldFrom(_) => {
                self.flush_all();
                self.fresh_containers.clear();
            }
            _ => {}
        }
    }

    fn scan_subscript(&mut self, sub: &'a ExprSubscript) {
        self.scan_expr(&sub.value);
        let is_loc = matches!(
            sub.value.as_ref(),
            Expr::Attribute(attr) if attr.attr.as_str() == "loc"
        );
        if is_loc
            && let Expr::Tuple(tuple) = sub.slice.as_ref()
            && let [row_sel, col_sel] = tuple.elts.as_slice()
        {
            if is_boolean_mask_expr(row_sel) && !expr_may_mutate(row_sel) {
                self.record_mask(row_sel);
            } else {
                self.scan_expr(row_sel);
            }
            self.scan_expr(col_sel);
            return;
        }
        if is_boolean_mask_expr(&sub.slice) && !expr_may_mutate(&sub.slice) {
            self.record_mask(&sub.slice);
        } else {
            self.scan_expr(&sub.slice);
        }
    }

    fn scan_call(&mut self, expr: &'a Expr, call: &'a ExprCall) {
        if is_mask_call(call) && !expr_may_mutate_args(&call.arguments) {
            let receiver_mutates = match call.func.as_ref() {
                Expr::Attribute(attr) => expr_may_mutate(&attr.value),
                _ => false,
            };
            if !receiver_mutates {
                self.record_mask(expr);
                return;
            }
        }

        // Vectorized reduction directly on a comparison mask, e.g. `(df["a"] > 1).sum()`.
        if let Expr::Attribute(attr) = call.func.as_ref()
            && is_readonly_method(attr.attr.as_str(), &call.arguments)
            && is_comparison_mask(&attr.value)
            && !expr_may_mutate(&attr.value)
        {
            self.record_mask(&attr.value);
            for arg in &call.arguments.args {
                self.scan_expr(arg);
            }
            for kw in &call.arguments.keywords {
                self.scan_expr(&kw.value);
            }
            return;
        }

        // `np.where(mask, ...)` / `np.count_nonzero(mask)` / `np.nonzero(mask)`.
        if is_mask_consuming_numpy_call(call)
            && let Some(first_arg) = call.arguments.args.first()
            && is_boolean_mask_expr(first_arg)
            && !expr_may_mutate(first_arg)
        {
            self.record_mask(first_arg);
            for arg in call.arguments.args.iter().skip(1) {
                self.scan_expr(arg);
            }
            for kw in &call.arguments.keywords {
                self.scan_expr(&kw.value);
            }
            return;
        }

        self.scan_expr(&call.func);
        for arg in &call.arguments.args {
            self.scan_expr(arg);
        }
        for kw in &call.arguments.keywords {
            self.scan_expr(&kw.value);
        }

        if is_fresh_container_append(call, self.fresh_containers) {
            return;
        }
        if !is_readonly_call(call) {
            self.flush_all();
            self.fresh_containers.clear();
        }
    }
}

fn flush_all<'a>(active: &mut Vec<TrackedMask<'a>>, findings: &mut Vec<RepeatedMaskFinding<'a>>) {
    for entry in active.drain(..) {
        push_if_repeated(entry, findings);
    }
}

fn push_if_repeated<'a>(entry: TrackedMask<'a>, findings: &mut Vec<RepeatedMaskFinding<'a>>) {
    if entry.occurrences.len() >= 2 {
        findings.push(RepeatedMaskFinding {
            first_expr: entry.first_expr,
            first_stmt: entry.first_stmt,
            occurrences: entry.occurrences,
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

fn is_bitwise_mask_expr(expr: &Expr) -> bool {
    let Expr::BinOp(b) = expr else {
        return false;
    };
    matches!(b.op, Operator::BitAnd | Operator::BitOr | Operator::BitXor)
        && contains_mask_leaf(&b.left)
        && contains_mask_leaf(&b.right)
}

fn contains_mask_leaf(expr: &Expr) -> bool {
    match expr {
        Expr::Compare(_) => is_comparison_mask(expr),
        Expr::UnaryOp(u) if u.op == UnaryOp::Invert => contains_mask_leaf(&u.operand),
        Expr::BinOp(b) if matches!(b.op, Operator::BitAnd | Operator::BitOr | Operator::BitXor) => {
            contains_mask_leaf(&b.left) || contains_mask_leaf(&b.right)
        }
        Expr::Call(call) => is_mask_call(call),
        _ => false,
    }
}

fn is_boolean_mask_expr(expr: &Expr) -> bool {
    is_comparison_mask(expr)
        || is_bitwise_mask_expr(expr)
        || matches!(expr, Expr::UnaryOp(u) if u.op == UnaryOp::Invert && contains_mask_leaf(&u.operand))
        || matches!(expr, Expr::Call(call) if is_mask_call(call))
}

fn is_mask_call(call: &ExprCall) -> bool {
    if call
        .arguments
        .keywords
        .iter()
        .any(|kw| kw.arg.is_none() || kw.arg.as_deref() == Some("out"))
    {
        return false;
    }
    match call.func.as_ref() {
        Expr::Attribute(attr) => matches!(
            attr.attr.as_str(),
            "isin"
                | "isna"
                | "isnull"
                | "notna"
                | "notnull"
                | "between"
                | "duplicated"
                | "contains"
                | "startswith"
                | "endswith"
                | "match"
                | "fullmatch"
                | "isnan"
                | "isfinite"
                | "isinf"
        ),
        _ => false,
    }
}

fn is_mask_consuming_numpy_call(call: &ExprCall) -> bool {
    if call
        .arguments
        .keywords
        .iter()
        .any(|kw| kw.arg.is_none() || kw.arg.as_deref() == Some("out"))
    {
        return false;
    }
    matches!(
        call.func.as_ref(),
        Expr::Attribute(attr)
            if matches!(
                attr.attr.as_str(),
                "where" | "count_nonzero" | "nonzero" | "argwhere" | "flatnonzero"
            )
    )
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

fn is_fresh_container_append(call: &ExprCall, fresh_containers: &FxHashSet<&str>) -> bool {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    let Expr::Name(name) = attr.value.as_ref() else {
        return false;
    };
    fresh_containers.contains(name.id.as_str())
        && matches!(attr.attr.as_str(), "append" | "extend" | "add")
}

fn is_readonly_method(method: &str, arguments: &Arguments) -> bool {
    if arguments.keywords.iter().any(|kw| {
        kw.arg.is_none()
            || kw.arg.as_deref() == Some("out")
            || (kw.arg.as_deref() == Some("inplace")
                && !matches!(kw.value, Expr::BooleanLiteral(ref b) if !b.value))
    }) {
        return false;
    }
    matches!(
        method,
        "sum"
            | "mean"
            | "std"
            | "var"
            | "min"
            | "max"
            | "median"
            | "prod"
            | "count"
            | "nunique"
            | "unique"
            | "any"
            | "all"
            | "abs"
            | "round"
            | "clip"
            | "cumsum"
            | "cumprod"
            | "cummin"
            | "cummax"
            | "quantile"
            | "describe"
            | "value_counts"
            | "head"
            | "tail"
            | "copy"
            | "astype"
            | "to_numpy"
            | "to_list"
            | "tolist"
            | "item"
            | "idxmin"
            | "idxmax"
            | "argmin"
            | "argmax"
            | "isna"
            | "isnull"
            | "notna"
            | "notnull"
            | "isin"
            | "between"
            | "duplicated"
            | "diff"
            | "shift"
            | "pct_change"
            | "fillna"
            | "dropna"
            | "sort_values"
            | "sort_index"
            | "reset_index"
            | "groupby"
            | "rolling"
            | "expanding"
            | "ewm"
            | "resample"
            | "where"
            | "mask"
            | "select"
            | "filter"
            | "query"
            | "assign"
            | "rename"
            | "drop"
            | "merge"
            | "join"
            | "contains"
            | "startswith"
            | "endswith"
            | "match"
            | "fullmatch"
            | "lower"
            | "upper"
            | "strip"
            | "replace"
            | "slice"
            | "len"
            | "get"
            | "keys"
            | "items"
            | "values"
            | "isnan"
            | "isfinite"
            | "isinf"
            | "count_nonzero"
            | "nonzero"
            | "argwhere"
            | "flatnonzero"
            | "logical_and"
            | "logical_or"
            | "logical_not"
            | "sqrt"
            | "log"
            | "exp"
            | "sin"
            | "cos"
            | "array"
            | "asarray"
            | "Series"
            | "DataFrame"
    )
}

fn is_readonly_call(call: &ExprCall) -> bool {
    match call.func.as_ref() {
        Expr::Attribute(attr) => is_readonly_method(attr.attr.as_str(), &call.arguments),
        Expr::Name(name) => {
            !call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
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
        }
        _ => false,
    }
}

fn expr_may_mutate(expr: &Expr) -> bool {
    any_over_expr(expr, |inner| match inner {
        Expr::Named(_) | Expr::Await(_) | Expr::Yield(_) | Expr::YieldFrom(_) => true,
        Expr::Call(call) => !is_readonly_call(call),
        _ => false,
    })
}

fn expr_may_mutate_args(arguments: &Arguments) -> bool {
    arguments.args.iter().any(expr_may_mutate)
        || arguments
            .keywords
            .iter()
            .any(|kw| expr_may_mutate(&kw.value))
}

fn is_pure_repeatable_mask(expr: &Expr) -> bool {
    !any_over_expr(expr, |inner| match inner {
        Expr::Named(_)
        | Expr::Await(_)
        | Expr::Yield(_)
        | Expr::YieldFrom(_)
        | Expr::Lambda(_)
        | Expr::ListComp(_)
        | Expr::SetComp(_)
        | Expr::DictComp(_)
        | Expr::Generator(_) => true,
        Expr::Call(call) => !is_readonly_call(call),
        _ => false,
    })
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

fn collect_function_names(func: &StmtFunctionDef) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    for param in &func.parameters {
        names.insert(param.name().to_string());
    }
    let _ = any_over_body(&func.body, |expr| {
        if let Expr::Name(n) = expr {
            names.insert(n.id.to_string());
        }
        false
    });
    names
}

fn allocate_mask_name(used: &mut FxHashSet<String>) -> String {
    if used.insert("mask".to_string()) {
        return "mask".to_string();
    }
    let mut index = 2usize;
    loop {
        let candidate = format!("mask_{index}");
        if used.insert(candidate.clone()) {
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
    let has_comment = checker
        .tokens()
        .in_range(finding.first_expr.range())
        .iter()
        .any(|tok| tok.kind() == TokenKind::Comment);
    if has_comment {
        return None;
    }
    let indent = indentation(checker.source(), finding.first_stmt)?;
    let var_name = allocate_mask_name(used_names);
    let mask_source = checker.slice(finding.first_expr);
    let nl = checker.stylist().line_ending().as_str();
    let binding_stmt = format!("{var_name} = {mask_source}{nl}{indent}");

    let insert = Edit::insertion(binding_stmt, finding.first_stmt.start());
    let replacements = finding
        .occurrences
        .iter()
        .map(|&range| Edit::range_replacement(var_name.clone(), range));
    Some(Fix::unsafe_edits(insert, replacements))
}
