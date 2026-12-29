use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/rainbow-colorscale",
    name: "rainbow-colorscale",
    pack: Pack::Plotly,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Choose a colorscale whose lightness changes in one direction.",
};

#[cfg(feature = "typed")]
pub(super) use typed::{check, check_assignment};

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::plotly::{
        plotly_path,
        typed::{Setting, Settings, Site, member, report},
    };
    use regex::Regex;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, StmtAssign};
    use ruff_text_size::Ranged;
    use std::sync::LazyLock;
    const MESSAGE: &str = "A spectrum colorscale changes direction in lightness and can suggest false edges. Use Viridis for ordered values or discrete colors for categories.";

    pub(crate) fn check_assignment(checker: &mut Checker<'_>, assign: &StmtAssign) {
        if let [target] = assign.targets.as_slice()
            && plotly_path(checker, target).is_some_and(|path| {
                path.segments() == ["plotly", "express", "defaults", "color_continuous_scale"]
            })
            && let Some(fix) = scale(checker, &assign.value)
            && let Some(proof) = member(checker, target)
        {
            report(
                checker,
                &RULE,
                assign.value.range(),
                MESSAGE,
                proof,
                Some(fix),
            );
        }
    }

    pub(crate) fn check<'a>(checker: &mut Checker<'a>, site: Site<'a>, field: Setting<'a>) {
        static SLOT: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^(color_continuous_scale|([a-z0-9]+_)*colorscale(_(sequential|sequentialminus|diverging))?)$").expect("valid colorscale property")
        });
        if (field.name == "colorscale"
            || matches!(field.container, Settings::Arguments(_)) && SLOT.is_match(field.name))
            && let Some(fix) = scale(checker, field.value)
        {
            site.report(checker, &RULE, field.value.range(), MESSAGE, Some(fix));
        }
    }

    fn scale(checker: &Checker<'_>, value: &Expr) -> Option<Fix> {
        let (name, range, group) = match value {
            Expr::StringLiteral(s) => {
                let range = s.as_single_part_string()?.content_range();
                (checker.slice(range), range, None)
            }
            Expr::Attribute(attr) => (&*attr.attr, attr.attr.range(), Some(attr.value.as_ref())),
            _ => return None,
        };
        let base = name.strip_suffix("_r").unwrap_or(name);
        if !["Jet", "Rainbow", "Turbo", "HSV"].iter().any(|s| {
            if group.is_some() {
                *s == base
            } else {
                s.eq_ignore_ascii_case(base)
            }
        }) {
            return None;
        }
        let rename = Edit::range_replacement(
            if name == base { "Viridis" } else { "Viridis_r" }.into(),
            range,
        );
        let Some(group) = group else {
            return Some(Fix::unsafe_edit(rename));
        };
        let (group_name, group_range) = match group {
            Expr::Attribute(attr) => (attr.attr.as_str(), attr.attr.range()),
            Expr::Name(n) => (n.id.as_str(), n.range()),
            _ => return None,
        };
        match group_name {
            "sequential" => Some(Fix::unsafe_edit(rename)),
            "cyclical" | "plotlyjs" if group.is_attribute_expr() => Some(Fix::unsafe_edits(
                rename,
                [Edit::range_replacement("sequential".into(), group_range)],
            )),
            "cyclical" | "plotlyjs" => crate::rules::plotly::typed::replace(
                checker,
                value,
                if name == base {
                    "\"Viridis\""
                } else {
                    "\"Viridis_r\""
                },
            ),
            _ => None,
        }
    }
}
