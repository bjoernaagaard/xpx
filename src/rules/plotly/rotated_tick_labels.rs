use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/rotated-tick-labels",
    name: "rotated-tick-labels",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Keep tick labels horizontal.",
};

#[cfg(feature = "typed")]
pub(super) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;

    use crate::rules::plotly::{
        is_number,
        typed::{Setting, Site},
    };
    use regex::Regex;
    use ruff_python_ast::{Expr, UnaryOp};
    use std::sync::LazyLock;

    pub(crate) fn check<'a>(checker: &mut Checker<'a>, site: Site<'a>, field: Setting<'a>) {
        static LEVEL: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^[-+]?(0+|180|360)(\.0*)?$").expect("valid horizontal angles")
        });
        let value = field.value;
        if !(is_number(value)
            || matches!(value, Expr::UnaryOp(op) if matches!(op.op, UnaryOp::UAdd | UnaryOp::USub) && is_number(&op.operand)))
            || LEVEL.is_match(checker.slice(value))
        {
            return;
        }
        let fix = match field.name {
            "tickangle" | "xaxis_tickangle" | "yaxis_tickangle" => field.remove(checker),
            _ => None,
        };
        site.report(
            checker,
            &RULE,
            field.written_range(checker),
            "Rotated tick labels are harder to read. Keep labels horizontal, \
             putting long category names on the y axis.",
            fix,
        );
    }
}
