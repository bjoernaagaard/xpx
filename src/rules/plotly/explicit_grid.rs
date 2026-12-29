use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/explicit-grid",
    name: "explicit-grid",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Leave out grid lines or use a pale grid.",
};

#[cfg(feature = "typed")]
pub(super) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::plotly::typed::{Setting, Site, replace};
    use regex::Regex;
    use ruff_text_size::Ranged;
    use std::sync::LazyLock;

    pub(crate) fn check<'a>(
        checker: &mut Checker<'a>,
        site: Site<'a>,
        field: Setting<'a>,
        key: &str,
    ) {
        static BLACK: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)^(black|#000|#000000|rgb\(0, ?0, ?0\))$")
                .expect("valid black grid colors")
        });
        let value = field.value;
        let siblings = || field.container.fields(field.parent);
        let (message, replacement) = match key {
            "showgrid"
                if value.as_boolean_literal_expr().is_some_and(|v| v.value)
                    && !siblings().any(|f| {
                        matches!(f.name.rsplit('_').next(), Some("gridcolor" | "gridwidth"))
                    }) =>
            {
                (
                    "A grid line at every tick can compete with the data. Disable the grid or choose a pale gridcolor.",
                    "False",
                )
            }
            "gridcolor"
                if value
                    .as_string_literal_expr()
                    .is_some_and(|v| BLACK.is_match(v.value.to_str()))
                    && !siblings().any(|f| {
                        f.name.rsplit('_').next() == Some("showgrid")
                            && f.value.as_boolean_literal_expr().is_some_and(|v| !v.value)
                    }) =>
            {
                (
                    "Black grid lines compete with the data. Use a pale gridcolor or leave the grid out.",
                    "\"#eee\"",
                )
            }
            _ => return,
        };
        site.report(
            checker,
            &RULE,
            value.range(),
            message,
            replace(checker, value, replacement),
        );
    }
}
