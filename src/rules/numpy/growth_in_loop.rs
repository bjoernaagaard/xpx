use super::{numpy_attr, one_arg, same, suite, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Expr, ExprCall, Stmt, StmtAssign};
use ruff_text_size::{Ranged, TextRange};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/growth-in-loop",
    name: "growth-in-loop",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid repeatedly copying an array to grow it in a loop.",
};

pub fn check<'a>(checker: &mut Checker<'a>, assign: &'a StmtAssign) {
    let Some((out, call, name, _)) = growth_call(checker, assign) else {
        return;
    };
    if has_sibling_assignment(checker, assign, out) {
        return;
    }
    let mut stmts = checker.semantic().current_statements();
    let Some(stmt) = stmts.find(|s| matches!(s, Stmt::For(_) | Stmt::While(_))) else {
        return;
    };
    let body = match stmt {
        Stmt::For(f) if !any_over_expr(&f.target, |e| same(e, out)) => &f.body,
        Stmt::While(w) => &w.body,
        _ => return,
    };
    if has_disqualifying_use(checker, body, out) {
        return;
    }
    let fix = collapse(checker, stmt, stmts.next(), out, call);
    drop(stmts);
    checker.report_full(
        &RULE,
        RULE.severity,
        assign.range(),
        format!("Each {name} copies the accumulated array. Collect the pieces and concatenate once after the loop."),
        fix,
    );
}

fn has_sibling_assignment(checker: &Checker<'_>, assign: &StmtAssign, out: &Expr) -> bool {
    let semantic = checker.semantic();
    suite(
        checker,
        semantic.current_statement(),
        semantic.current_statement_parent(),
    )
    .is_some_and(|block| {
        block.iter().any(|stmt| {
            matches!(
                stmt,
                Stmt::Assign(other)
                    if other.range() != assign.range()
                        && other.targets.iter().any(|t| same(t, out))
            )
        })
    })
}

fn growth_call<'a>(
    checker: &Checker<'a>,
    assign: &'a StmtAssign,
) -> Option<(&'a Expr, &'a ExprCall, &'a str, TextRange)> {
    let [out] = assign.targets.as_slice() else {
        return None;
    };
    if !matches!(out, Expr::Name(_) | Expr::Attribute(_) | Expr::Subscript(_)) {
        return None;
    }
    let Expr::Call(call) = &*assign.value else {
        return None;
    };
    let attr = numpy_attr(checker, &call.func)?;
    let name = attr.attr.as_str();
    if !matches!(
        name,
        "append"
            | "concatenate"
            | "vstack"
            | "hstack"
            | "row_stack"
            | "column_stack"
            | "dstack"
            | "stack"
    ) {
        return None;
    }
    let first = call.arguments.find_positional(0)?;
    let allowed_out_range = match first {
        Expr::Tuple(t) => t.elts.iter().find(|e| same(e, out)).map(Ranged::range),
        Expr::List(l) => l.elts.iter().find(|e| same(e, out)).map(Ranged::range),
        e if name == "append" && same(e, out) => Some(e.range()),
        _ => None,
    }?;
    if any_over_expr(
        &assign.value,
        |e| matches!(e, Expr::Subscript(s) if same(&s.value, out)),
    ) {
        return None;
    }
    Some((out, call, name, allowed_out_range))
}

fn has_disqualifying_use<'a>(checker: &Checker<'a>, body: &'a [Stmt], out: &'a Expr) -> bool {
    struct DisqualifyingUse<'a, 'b> {
        checker: &'b Checker<'a>,
        out: &'a Expr,
        skip_range: Option<TextRange>,
        found: bool,
    }

    impl<'a> Visitor<'a> for DisqualifyingUse<'a, '_> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            if self.found {
                return;
            }
            if let Stmt::Assign(other) = stmt
                && let Some((other_out, _, _, allowed_out_range)) = growth_call(self.checker, other)
                && same(other_out, self.out)
            {
                let prev = self.skip_range.replace(allowed_out_range);
                self.visit_expr(&other.value);
                self.skip_range = prev;
                return;
            }
            visitor::walk_stmt(self, stmt);
        }

        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.found || self.skip_range == Some(expr.range()) {
                return;
            }
            if same(expr, self.out) {
                self.found = true;
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }

    let mut finder = DisqualifyingUse {
        checker,
        out,
        skip_range: None,
        found: false,
    };
    finder.visit_body(body);
    finder.found
}

fn collapse<'a>(
    checker: &Checker<'a>,
    stmt: &'a Stmt,
    parent: Option<&'a Stmt>,
    out: &Expr,
    call: &ExprCall,
) -> Option<ruff_diagnostics::Fix> {
    let Stmt::For(f) = stmt else { return None };
    if f.is_async
        || !f.orelse.is_empty()
        || !matches!(f.body.as_slice(), [Stmt::Assign(_)])
        || !f.target.is_name_expr()
        || !out.is_name_expr()
    {
        return None;
    }
    let attr = call.func.as_attribute_expr()?;
    if attr.attr.as_str() != "append"
        || call.arguments.len() != 2
        || !same(call.arguments.find_positional(0)?, out)
        || !same(call.arguments.find_positional(1)?, &f.target)
    {
        return None;
    }
    let Stmt::Assign(init) = suite(checker, stmt, parent)?.previous_sibling()? else {
        return None;
    };
    let constructor = init.value.as_call_expr()?;
    if !matches!(init.targets.as_slice(), [x] if same(x, out))
        || numpy_attr(checker, &constructor.func)?.attr.as_str() != "array"
        || !one_arg(constructor)?.as_list_expr()?.elts.is_empty()
        || matches!(
            &*f.iter,
            Expr::Yield(_) | Expr::YieldFrom(_) | Expr::Generator(_)
        )
        || any_over_expr(&f.iter, |e| same(e, out))
    {
        return None;
    }
    let np = checker.slice(&*attr.value);
    let iter = if matches!(&*f.iter, Expr::Tuple(t) if !t.parenthesized) {
        format!("({})", checker.slice(&*f.iter))
    } else {
        checker.slice(&*f.iter).to_owned()
    };
    unsafe_replacement(
        checker,
        TextRange::new(init.start(), f.end()),
        format!("{} = {np}.concatenate({iter})", checker.slice(out)),
    )
}
