use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::{Expr, ExprCall, StmtAssign, StmtClassDef};
use ruff_text_size::Ranged;

use super::{enclosing_class, inherits_problem, is_super_init};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/constraint-not-declared",
    name: "constraint-not-declared",
    pack: Pack::Pymoo,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass the number of constraints to the problem before writing them to out.",
};

struct Constraint {
    /// Any of these names in the class counts as a declaration.
    declared_by: &'static [&'static str],
    message: &'static str,
}

const INEQUALITY: Constraint = Constraint {
    declared_by: &["n_ieq_constr", "n_constr"],
    message: "This writes out[\"G\"], and the class never passes n_ieq_constr, which defaults to \
              0. Evaluated on 2 solutions, it raised Exception, \"Problem Error, G can not be set, \
              expected shape (2, 0) but provided (2,)\". Pass n_ieq_constr with the number of \
              inequality constraints to super().__init__.",
};

const EQUALITY: Constraint = Constraint {
    declared_by: &["n_eq_constr"],
    message: "This writes out[\"H\"], and the class never passes n_eq_constr, which defaults to \
              0. Evaluated on 20 solutions, it raised Exception, \"Problem Error, H can not be \
              set, expected shape (20, 0) but provided (20,)\". Pass n_eq_constr with the number \
              of equality constraints to super().__init__.",
};

pub fn check(checker: &mut Checker<'_>, assign: &StmtAssign) {
    for target in &assign.targets {
        let Some(constraint) = written_constraint(target) else {
            continue;
        };
        let Some(class) = enclosing_class(checker) else {
            return;
        };
        if inherits_problem(checker, class)
            && !mentions_any(checker.slice(class), constraint.declared_by)
            && has_keyword_only_init(checker, class)
        {
            checker.report(&RULE, target.range(), constraint.message);
        }
    }
}

fn written_constraint(target: &Expr) -> Option<&'static Constraint> {
    let Expr::Subscript(subscript) = target else {
        return None;
    };
    let (Expr::Name(_), Expr::StringLiteral(key)) = (&*subscript.value, &*subscript.slice) else {
        return None;
    };
    match key.value.to_str() {
        "G" => Some(&INEQUALITY),
        "H" => Some(&EQUALITY),
        _ => None,
    }
}

/// Returns `true` if one of `names` is a word in `source`, also in a string or a comment.
fn mentions_any(source: &str, names: &[&str]) -> bool {
    source
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|word| names.contains(&word))
}

/// Returns `true` if the class sets up the problem with arguments that all have a visible name.
fn has_keyword_only_init(checker: &Checker<'_>, class: &StmtClassDef) -> bool {
    any_over_body(
        &class.body,
        |expr| matches!(expr, Expr::Call(call) if is_keyword_only(call) && is_super_init(checker, call)),
    )
}

fn is_keyword_only(call: &ExprCall) -> bool {
    call.arguments.args.is_empty()
        && !call.arguments.keywords.is_empty()
        && call.arguments.keywords.iter().all(|kw| kw.arg.is_some())
}
