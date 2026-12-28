use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/row-wise-spearman",
    name: "row-wise-spearman",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use pearsonr on row ranks for row-wise Spearman correlation.",
};

use ruff_python_ast::{
    Expr, Operator, Stmt, StmtAugAssign,
    statement_visitor::{self, StatementVisitor},
};
use ruff_python_semantic::ScopeKind;

pub fn check(checker: &mut Checker<'_>, stmt: &StmtAugAssign) {
    let ScopeKind::Function(function) = &checker.semantic().current_scope().kind else {
        return;
    };
    let Expr::Call(mean) = &*stmt.value else {
        return;
    };
    let Expr::Attribute(attr) = &*mean.func else {
        return;
    };
    let [axis, keep] = &*mean.arguments.keywords else {
        return;
    };
    if stmt.op != Operator::Sub
        || attr.attr.as_str() != "mean"
        || !super::same(&stmt.target, &attr.value)
        || !mean.arguments.args.is_empty()
        || axis.arg.as_deref() != Some("axis")
        || checker.slice(&axis.value) != "1"
        || keep.arg.as_deref() != Some("keepdims")
        || !matches!(&keep.value,Expr::BooleanLiteral(b) if b.value)
    {
        return;
    }
    let mut ranks = RankAssignment {
        checker,
        target: &stmt.target,
        found: false,
    };
    ranks.visit_body(&function.body);
    if ranks.found {
        checker.report(&RULE,stmt.range(),format!("This centers the row ranks of {} by hand. Use scipy.stats.pearsonr on the two ranked arrays with axis=1 for row-wise Spearman correlation.",checker.slice(&*stmt.target)));
    }
}

// The augmented assignment itself also binds the target. Look for a rankdata
// assignment in this function without following nested definitions.
struct RankAssignment<'a, 'b> {
    checker: &'b Checker<'a>,
    target: &'b Expr,
    found: bool,
}

impl<'a> StatementVisitor<'a> for RankAssignment<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.found {
            return;
        }
        let (target, value) = match stmt {
            Stmt::Assign(a) if a.targets.len() == 1 => (&a.targets[0], Some(&*a.value)),
            Stmt::AnnAssign(a) => (&*a.target, a.value.as_deref()),
            Stmt::ClassDef(_) | Stmt::FunctionDef(_) => return,
            _ => return statement_visitor::walk_stmt(self, stmt),
        };
        if let Some(Expr::Call(call)) = value {
            self.found = super::same(target, self.target)
                && self
                    .checker
                    .semantic()
                    .matches_qualified_name(&call.func, &["scipy", "stats", "rankdata"])
                && self
                    .checker
                    .resolves_unambiguously_to_module(&call.func, "scipy");
        }
    }
}
