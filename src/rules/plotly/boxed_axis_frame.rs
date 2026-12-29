use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/boxed-axis-frame",
    name: "boxed-axis-frame",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Keep axis lines without drawing a box around the data.",
};

#[cfg(feature = "typed")]
pub(super) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::plotly::typed::{Setting, Settings, Site};
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, ExprDict, token::TokenKind};
    use ruff_text_size::Ranged;
    use ruff_text_size::TextRange;

    pub(crate) fn check<'a>(checker: &mut Checker<'a>, site: Site<'a>, field: Setting<'a>) {
        if field.name != "mirror"
            || !matches!(field.value, Expr::BooleanLiteral(b) if b.value)
                && !matches!(field.value, Expr::StringLiteral(s) if matches!(s.value.to_str(), "all" | "ticks" | "allticks"))
        {
            return;
        }
        if !field.container.fields(field.parent).any(|f| {
            f.name.rsplit('_').next() == Some("showline")
                && f.value.as_boolean_literal_expr().is_some_and(|v| v.value)
        }) {
            return;
        }
        let fix = match field.container {
            Settings::Arguments(_) => field.remove(checker),
            Settings::Dict(dict) => remove_mirror(checker, dict, field),
        };
        site.report(
            checker,
            &RULE,
            field.written_range(checker),
            "Mirroring closes a box around the data. Keep showline=True and drop mirror.",
            fix,
        );
    }

    fn remove_mirror(checker: &Checker<'_>, dict: &ExprDict, field: Setting<'_>) -> Option<Fix> {
        let range = field.written_range(checker);
        let tokens = checker.tokens();
        let before = tokens.in_range(TextRange::new(dict.start(), range.start()));
        let after = tokens.in_range(TextRange::new(range.end(), dict.end()));
        let comma = before
            .iter()
            .rev()
            .find(|t| !t.kind().is_trivia())
            .filter(|t| t.kind() == TokenKind::Comma)
            .or_else(|| {
                after
                    .iter()
                    .find(|t| !t.kind().is_trivia())
                    .filter(|t| t.kind() == TokenKind::Comma)
            })?;
        let deletion = range.cover(comma.range());
        (!checker.indexer().comment_ranges().intersects(deletion))
            .then(|| Fix::unsafe_edit(Edit::range_deletion(deletion)))
    }
}
