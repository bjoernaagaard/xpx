use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/all-caps-title",
    name: "all-caps-title",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Use sentence case for titles instead of all capitals.",
};

#[cfg(feature = "typed")]
pub(super) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::plotly::typed::{Kind, Setting, Settings, Site};
    use regex::Regex;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::Expr;
    use ruff_text_size::Ranged;
    use std::sync::LazyLock;

    pub(crate) fn check<'a>(checker: &mut Checker<'a>, site: Site<'a>, field: Setting<'a>) {
        static TITLE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^([a-z0-9]+_)*title(_text)?$").expect("valid title property")
        });
        let dict = matches!(field.container, Settings::Dict(_));
        if field.name == "subplot_titles" && !dict {
            let titles = match field.value {
                Expr::List(l) => &l.elts,
                Expr::Tuple(t) => &t.elts,
                _ => return,
            };
            for title in titles {
                check_title(checker, site, title);
            }
        } else if field.name == "title"
            || (!dict && TITLE.is_match(field.name))
            || (field.name == "text"
                && field
                    .parent
                    .is_some_and(|p| p.ends_with("title") && TITLE.is_match(p)))
            || (dict && field.parent == Some("labels") && matches!(site.kind, Kind::Express(_)))
        {
            check_title(checker, site, field.value);
        }
    }

    fn check_title<'a>(checker: &mut Checker<'a>, site: Site<'a>, value: &Expr) {
        static CAPS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\p{Lu}{4,}\P{L}(?:.*\P{L})?\p{Lu}{4,}").expect("two uppercase words")
        });
        static TEXT: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?s)<[^>]*>|\\.|[^<\\]+|[<\\]")
                .expect("title text outside tags and escapes")
        });
        let Some(literal) = value
            .as_string_literal_expr()
            .and_then(|v| v.as_single_part_string())
        else {
            return;
        };
        let text = checker.slice(literal.content_range());
        if !CAPS.is_match(text) {
            return;
        }
        let mut first = true;
        let mut result = String::with_capacity(text.len());
        for part in TEXT.find_iter(text) {
            // Do not change escaped characters or the contents of HTML tags.
            let word = part.as_str();
            if word.starts_with(['<', '\\']) {
                result.push_str(word);
                continue;
            }
            if word.contains('{') || word.chars().any(char::is_lowercase) {
                return;
            }
            for c in word.chars() {
                if first {
                    result.push(c);
                    first = !c.is_uppercase();
                } else {
                    result.extend(c.to_lowercase());
                }
            }
        }
        if result == text {
            return;
        }
        let fix = Fix::unsafe_edit(Edit::range_replacement(result, literal.content_range()));
        site.report(
            checker,
            &RULE,
            value.range(),
            "All-capital titles are harder to read. Use sentence case and keep \
             capitals for abbreviations.",
            Some(fix),
        );
    }
}
