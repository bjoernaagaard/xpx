use super::{append_keyword, has_unpacking};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/hashing-default-components",
    name: "hashing-default-components",
    pack: Pack::CategoryEncoders,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Choose a hash width for the encoded columns.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let args = &call.arguments;
    if args.args.len() >= 4 || args.find_keyword("n_components").is_some() || has_unpacking(args) {
        return;
    }
    match checker.semantic().current_expression_parent() {
        Some(Expr::Call(parent)) if matches!(&*parent.func, Expr::Name(n) if n.id == "isinstance") =>
        {
            return;
        }
        Some(Expr::Attribute(attr)) if attr.attr.as_str() == "hashing_trick" => return,
        _ => {}
    }
    let fix = append_keyword(checker, args, "n_components=1024");
    checker.report_full(&RULE,RULE.severity,call.range(),
        "HashingEncoder shares 8 output columns across all encoded columns by default. Choose n_components to reduce collisions.",fix);
}
