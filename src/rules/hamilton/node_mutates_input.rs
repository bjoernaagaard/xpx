use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::is_docstring_stmt;
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Expr, ExprCall, ModModule, Stmt, StmtFunctionDef};
use ruff_text_size::{Ranged, TextRange, TextSize};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "hamilton/node-mutates-input",
    name: "node-mutates-input",
    pack: Pack::Hamilton,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid mutating Hamilton node inputs in place; work on a copy or build a new value.",
};

const EXCLUDED_DECORATORS: &[&str] = &["load_from", "hamilton_exclude", "mutate", "dataloader"];

const INDEXER_ATTRS: &[&str] = &["loc", "iloc", "at", "iat"];

const MUTATING_METHODS: &[&str] = &[
    "insert",
    "update",
    "pop",
    "popitem",
    "append",
    "extend",
    "setdefault",
    "clear",
    "sort",
    "remove",
    "reverse",
    "add",
    "discard",
];

pub fn check_module<'a>(checker: &mut Checker<'a>, module: &'a ModModule) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    for stmt in &module.body {
        if let Stmt::FunctionDef(func) = stmt {
            check_node_function(checker, func);
        }
    }
}

fn check_node_function<'a>(checker: &mut Checker<'a>, func: &'a StmtFunctionDef) {
    if func.name.as_str().starts_with('_') || func.returns.is_none() {
        return;
    }
    if func
        .decorator_list
        .iter()
        .any(|d| is_excluded_decorator(checker, &d.expression))
    {
        return;
    }

    let all_params = collect_param_names(func);
    if all_params.is_empty() {
        return;
    }

    let mut rebind_info = RebindCollector::default();
    rebind_info.visit_body(&func.body);

    let active_params: FxHashSet<&'a str> = all_params
        .into_iter()
        .filter(|p| !rebind_info.rebound.contains(p))
        .collect();
    if active_params.is_empty() {
        return;
    }

    let aliases = resolve_param_aliases(&rebind_info, &active_params);
    let body_insert = body_copy_insertion_point(checker, func);

    let mut finder = MutationFinder {
        checker,
        active_params,
        aliases,
        body_insert,
    };
    finder.visit_body(&func.body);
}

fn is_excluded_decorator(checker: &Checker<'_>, expr: &Expr) -> bool {
    let mut cur = match expr {
        Expr::Call(call) => call.func.as_ref(),
        other => other,
    };
    if let Some(qname) = checker.semantic().resolve_qualified_name(cur)
        && qname
            .segments()
            .last()
            .is_some_and(|seg| EXCLUDED_DECORATORS.contains(seg))
    {
        return true;
    }
    loop {
        match cur {
            Expr::Attribute(attr) => {
                if EXCLUDED_DECORATORS.contains(&attr.attr.as_str()) {
                    return true;
                }
                cur = &attr.value;
            }
            Expr::Name(name) => return EXCLUDED_DECORATORS.contains(&name.id.as_str()),
            _ => return false,
        }
    }
}

fn collect_param_names(func: &StmtFunctionDef) -> Vec<&str> {
    let mut names = Vec::new();
    for p in &func.parameters.posonlyargs {
        names.push(p.parameter.name.as_str());
    }
    for p in &func.parameters.args {
        names.push(p.parameter.name.as_str());
    }
    for p in &func.parameters.kwonlyargs {
        names.push(p.parameter.name.as_str());
    }
    names
}

#[derive(Default)]
struct RebindCollector<'a> {
    /// Names bound by any simple assignment, unpacking assignment, or `for` target.
    rebound: FxHashSet<&'a str>,
    /// Names bound by an unpacking assignment, `for` target, or non-identifier assignment.
    non_alias_bound: FxHashSet<&'a str>,
    /// Simple `lhs = rhs` assignments where both sides are bare identifiers: `lhs -> Vec<(rhs_name, rhs_range)>`.
    simple_ident_assigns: FxHashMap<&'a str, Vec<(&'a str, TextRange)>>,
}

impl<'a> RebindCollector<'a> {
    fn mark_pattern_bound(&mut self, target: &'a Expr) {
        match target {
            Expr::Name(n) => {
                self.rebound.insert(n.id.as_str());
                self.non_alias_bound.insert(n.id.as_str());
            }
            Expr::Tuple(t) => {
                for elt in &t.elts {
                    self.mark_pattern_bound(elt);
                }
            }
            Expr::List(l) => {
                for elt in &l.elts {
                    self.mark_pattern_bound(elt);
                }
            }
            Expr::Starred(s) => self.mark_pattern_bound(&s.value),
            _ => {}
        }
    }
}

impl<'a> Visitor<'a> for RebindCollector<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
            Stmt::Assign(assign) => {
                for target in &assign.targets {
                    if let Expr::Name(lhs) = target {
                        self.rebound.insert(lhs.id.as_str());
                        if let Expr::Name(rhs) = assign.value.as_ref() {
                            self.simple_ident_assigns
                                .entry(lhs.id.as_str())
                                .or_default()
                                .push((rhs.id.as_str(), rhs.range()));
                        } else {
                            self.non_alias_bound.insert(lhs.id.as_str());
                        }
                    } else {
                        self.mark_pattern_bound(target);
                    }
                }
            }
            Stmt::AnnAssign(ann) => {
                if let Some(value) = &ann.value {
                    if let Expr::Name(lhs) = ann.target.as_ref() {
                        self.rebound.insert(lhs.id.as_str());
                        if let Expr::Name(rhs) = value.as_ref() {
                            self.simple_ident_assigns
                                .entry(lhs.id.as_str())
                                .or_default()
                                .push((rhs.id.as_str(), rhs.range()));
                        } else {
                            self.non_alias_bound.insert(lhs.id.as_str());
                        }
                    } else {
                        self.mark_pattern_bound(&ann.target);
                    }
                }
            }
            Stmt::For(for_stmt) => {
                self.mark_pattern_bound(&for_stmt.target);
                self.visit_body(&for_stmt.body);
                self.visit_body(&for_stmt.orelse);
            }
            _ => visitor::walk_stmt(self, stmt),
        }
    }
}

fn resolve_param_aliases<'a>(
    info: &RebindCollector<'a>,
    active_params: &FxHashSet<&'a str>,
) -> FxHashMap<&'a str, (&'a str, Option<TextRange>)> {
    let mut aliases = FxHashMap::default();
    for (&lhs, assigns) in &info.simple_ident_assigns {
        if info.non_alias_bound.contains(lhs) || active_params.contains(lhs) {
            continue;
        }
        let Some(&(first_rhs, first_range)) = assigns.first() else {
            continue;
        };
        if !active_params.contains(first_rhs) {
            continue;
        }
        if assigns.iter().all(|&(r, _)| r == first_rhs) {
            let fix_range = (assigns.len() == 1).then_some(first_range);
            aliases.insert(lhs, (first_rhs, fix_range));
        }
    }
    aliases
}

fn body_copy_insertion_point<'a>(
    checker: &Checker<'a>,
    func: &StmtFunctionDef,
) -> Option<(TextSize, &'a str)> {
    let first_stmt = func.body.iter().enumerate().find_map(|(idx, s)| {
        if idx == 0 && is_docstring_stmt(s) {
            None
        } else {
            Some(s)
        }
    })?;
    let source = checker.source();
    let locator = checker.locator();
    let line = locator.line_index(first_stmt.start());
    let line_start = locator.line_start(line, source);
    let indent = &source[line_start.to_usize()..first_stmt.start().to_usize()];
    if !indent.bytes().all(|b| b == b' ' || b == b'\t') {
        return None;
    }
    Some((line_start, indent))
}

struct MutationFinder<'a, 'b> {
    checker: &'b mut Checker<'a>,
    active_params: FxHashSet<&'a str>,
    aliases: FxHashMap<&'a str, (&'a str, Option<TextRange>)>,
    body_insert: Option<(TextSize, &'a str)>,
}

impl<'a> MutationFinder<'a, '_> {
    fn check_write_target(&mut self, target: &'a Expr, allow_unpacking: bool) {
        if allow_unpacking {
            match target {
                Expr::Tuple(t) => {
                    for elt in &t.elts {
                        self.check_write_target(elt, true);
                    }
                    return;
                }
                Expr::List(l) => {
                    for elt in &l.elts {
                        self.check_write_target(elt, true);
                    }
                    return;
                }
                Expr::Starred(s) => {
                    self.check_write_target(&s.value, true);
                    return;
                }
                _ => {}
            }
        }

        let Some(base_name) = write_target_base_name(target) else {
            return;
        };

        if self.active_params.contains(base_name) {
            let msg = format!(
                "This node writes to its input {base_name}. Hamilton hands the same object to every node that takes {base_name}, so their results depend on which outputs were asked for. Work on {base_name}.copy(), or build a new value."
            );
            self.report_param_copy(target.range(), msg, base_name);
        } else if let Some(&(param_name, rhs_range)) = self.aliases.get(base_name) {
            let msg = format!(
                "{base_name} is another name for the input {param_name}, so this write changes {param_name}. Hamilton hands the same object to every node that takes {param_name}, so their results depend on which outputs were asked for. Start from a copy, as in {base_name} = {param_name}.copy()."
            );
            if let Some(range) = rhs_range {
                let edit = Edit::range_replacement(format!("{param_name}.copy()"), range);
                self.checker
                    .report_with_fix(&RULE, target.range(), msg, Fix::unsafe_edit(edit));
            } else {
                self.checker.report(&RULE, target.range(), msg);
            }
        }
    }

    fn report_param_copy(&mut self, range: TextRange, msg: String, param: &str) {
        if let Some((offset, indent)) = self.body_insert {
            let edit = Edit::insertion(format!("{indent}{param} = {param}.copy()\n"), offset);
            self.checker
                .report_with_fix(&RULE, range, msg, Fix::unsafe_edit(edit));
        } else {
            self.checker.report(&RULE, range, msg);
        }
    }

    fn check_mutating_call(&mut self, call: &'a ExprCall, is_expr_stmt: bool) {
        let Expr::Attribute(attr) = call.func.as_ref() else {
            return;
        };
        let method = attr.attr.as_str();
        if !MUTATING_METHODS.contains(&method) {
            return;
        }
        if !is_expr_stmt && !matches!(method, "pop" | "popitem") {
            return;
        }
        let Expr::Name(base) = attr.value.as_ref() else {
            return;
        };
        let param = base.id.as_str();
        if !self.active_params.contains(param) {
            return;
        }
        if let Some(bid) = self.checker.semantic().resolve_name(base)
            && !matches!(
                self.checker.semantic().binding(bid).kind,
                ruff_python_semantic::BindingKind::Argument
            )
        {
            return;
        }
        let msg = format!(
            "{method} changes the input {param} in place. Hamilton hands the same object to every node that takes {param}, so their results depend on which outputs were asked for. Work on a copy, or build a new value."
        );
        self.report_param_copy(call.range(), msg, param);
    }
}

fn write_target_base_name(target: &Expr) -> Option<&str> {
    match target {
        Expr::Subscript(sub) => match sub.value.as_ref() {
            Expr::Name(n) => Some(n.id.as_str()),
            Expr::Attribute(attr) if INDEXER_ATTRS.contains(&attr.attr.as_str()) => {
                match attr.value.as_ref() {
                    Expr::Name(n) => Some(n.id.as_str()),
                    _ => None,
                }
            }
            _ => None,
        },
        Expr::Attribute(attr) => match attr.value.as_ref() {
            Expr::Name(n) => Some(n.id.as_str()),
            _ => None,
        },
        _ => None,
    }
}

impl<'a> Visitor<'a> for MutationFinder<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
            Stmt::Assign(assign) => {
                for target in &assign.targets {
                    self.check_write_target(target, true);
                }
                self.visit_expr(&assign.value);
            }
            Stmt::AugAssign(aug) => {
                self.check_write_target(&aug.target, false);
                self.visit_expr(&aug.value);
            }
            Stmt::Delete(del) => {
                for target in &del.targets {
                    self.check_write_target(target, false);
                }
            }
            Stmt::Expr(expr_stmt) => {
                if let Expr::Call(call) = expr_stmt.value.as_ref() {
                    self.check_mutating_call(call, true);
                    self.visit_expr(&call.func);
                    self.visit_arguments(&call.arguments);
                } else {
                    self.visit_expr(&expr_stmt.value);
                }
            }
            _ => visitor::walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Lambda(_) => {}
            Expr::Call(call) => {
                self.check_mutating_call(call, false);
                visitor::walk_expr(self, expr);
            }
            _ => visitor::walk_expr(self, expr),
        }
    }
}
