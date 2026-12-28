use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, Stmt,
    statement_visitor::{self, StatementVisitor},
    traversal::{self, EnclosingSuite},
};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/empty-csr-write",
    name: "empty-csr-write",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Build empty compressed sparse arrays in LIL format before writing entries.",
};

pub fn check<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    let (target, value) = match stmt {
        Stmt::Assign(a) if a.targets.len() == 1 => (&a.targets[0], &*a.value),
        Stmt::AnnAssign(a) => {
            let Some(value) = a.value.as_deref() else {
                return;
            };
            (&*a.target, value)
        }
        _ => return,
    };
    if !matches!(target, Expr::Name(_) | Expr::Attribute(_)) {
        return;
    }
    let Expr::Call(call) = value else {
        return;
    };
    if !empty_shape(checker, value) {
        return;
    }
    let Some(name) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    let [
        "scipy",
        "sparse",
        class @ ("csr_matrix" | "csc_matrix" | "csr_array" | "csc_array"),
    ] = name.segments()
    else {
        return;
    };
    if !checker.resolves_unambiguously_to_module(&call.func, "scipy") {
        return;
    }
    let suite = match checker.semantic().current_statements().nth(1) {
        Some(parent) => traversal::suite(stmt, parent),
        None => EnclosingSuite::new(checker.module_body(), stmt.into()),
    };
    let Some(suite) = suite else {
        return;
    };
    let Some(last) = suite.next_siblings().last() else {
        return;
    };
    let mut uses = Uses {
        checker,
        target,
        constructor: call,
        until: last.end(),
        written: false,
        rebound: false,
    };
    if let Some(function) = checker
        .semantic()
        .current_statements()
        .take_while(|stmt| !stmt.is_class_def_stmt())
        .find_map(Stmt::as_function_def_stmt)
    {
        uses.visit_body(&function.body);
    } else {
        uses.visit_body(suite.next_siblings());
    }
    if !uses.written || uses.rebound {
        return;
    }
    let (span, fix) = if let Expr::Attribute(attr) = &*call.func {
        let replacement = if class.ends_with("_array") {
            "lil_array"
        } else {
            "lil_matrix"
        };
        (
            attr.range(),
            Some(Fix::unsafe_edit(Edit::range_replacement(
                replacement.into(),
                attr.attr.range(),
            ))),
        )
    } else {
        (call.range(), None)
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        span,
        format!(
            "Writing to {} after creating an empty {class} copies the matrix and \
                 emits SparseEfficiencyWarning. Build in LIL or DOK format and convert \
                 once after the writes.",
            checker.slice(target)
        ),
        fix,
    );
}

fn empty_shape(checker: &Checker<'_>, value: &Expr) -> bool {
    let Expr::Call(call) = value else {
        return false;
    };
    match &*call.arguments.args {
        [Expr::Attribute(attr)] => attr.attr.as_str() == "shape",
        [Expr::Tuple(pair)] if pair.elts.len() == 2 => pair.elts.iter().all(|arg| match arg {
            Expr::Tuple(_) | Expr::List(_) => false,
            Expr::Call(c) => checker.semantic().resolve_builtin_symbol(&c.func) == Some("len"),
            Expr::Name(n) => {
                let lower = n.id.to_ascii_lowercase();
                !["data", "val", "ij", "coord"]
                    .iter()
                    .any(|key| lower.contains(key))
            }
            _ => true,
        }),
        _ => false,
    }
}

struct Uses<'a, 'b> {
    checker: &'b Checker<'a>,
    target: &'a Expr,
    constructor: &'a ruff_python_ast::ExprCall,
    until: ruff_text_size::TextSize,
    written: bool,
    rebound: bool,
}

impl Uses<'_, '_> {
    fn record(&mut self, target: &Expr, value: Option<&Expr>) {
        if let Expr::Subscript(sub) = target
            && target.start() > self.constructor.end()
            && target.end() <= self.until
            && super::same(&sub.value, self.target)
        {
            self.written = true;
        }
        if let Some(value) = value
            && super::same(target, self.target)
            && !(empty_shape(self.checker, value)
                && matches!(value, Expr::Call(other) if super::same(&self.constructor.func, &other.func)))
        {
            self.rebound = true;
        }
    }
}

impl<'a> StatementVisitor<'a> for Uses<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
            Stmt::Assign(a) => {
                for target in &a.targets {
                    self.record(target, Some(&a.value));
                }
            }
            Stmt::AnnAssign(a) => {
                if let Some(value) = &a.value {
                    self.record(&a.target, Some(value));
                }
            }
            Stmt::AugAssign(a) => self.record(&a.target, None),
            _ => statement_visitor::walk_stmt(self, stmt),
        }
    }
}
