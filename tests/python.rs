use std::path::Path;
use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn rules(rule: &str) -> RuleSet {
    RuleSet::from_selectors(&[format!("python/{rule}")], &[]).unwrap()
}

fn marked<'a>(rule: &str, source: &'a str) -> Vec<&'a str> {
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.syntax_error.is_none(), "{source}");
    result
        .diagnostics
        .iter()
        .map(|d| &source[usize::from(d.range.start())..usize::from(d.range.end())])
        .collect()
}

fn fixed(rule: &str, source: &str) -> String {
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    let (output, _) = apply_fixes(source, &result.diagnostics, true);
    assert!(marked(rule, &output).is_empty(), "{output}");
    output
}

#[test]
fn citations_are_scoped_to_each_docstring() {
    let rule = "citation-outside-references";
    let source = "\"\"\"See Smith et al. (2020).\"\"\"\n";
    assert_eq!(marked(rule, source), ["Smith et al. (2020)"]);
    assert!(fixed(rule, source).contains("References\n----------\nSmith et al. (2020)"));
    assert_eq!(
        marked(
            rule,
            "'''2024\nReferences\n---\nSmith (2020)'''\n# Jones (2021)\nx='Brown (2020)'\nclass A:\n    '''Lee et al.'''\n"
        ),
        ["Jones (2021)", "Lee et al."]
    );
}

#[test]
fn comprehension_among_arguments() {
    let rule = "comprehension-among-arguments";
    let before = r#"def points(cache, days):
    return pd.concat([pd.read_parquet(cache / f"{day}.parquet") for day in days], ignore_index=True)"#;
    let after = r#"def points(cache, days):
    frames = [pd.read_parquet(cache / f"{day}.parquet") for day in days]
    return pd.concat(frames, ignore_index=True)"#;
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);
    assert_eq!(
        marked(rule, "f(a, rows={x for x in xs}, other=(x for x in xs))"),
        ["{x for x in xs}", "(x for x in xs)"]
    );
    assert_eq!(
        marked(rule, "f(x for x in xs)\nf(**{k:v for k,v in pairs})"),
        [""; 0]
    );
    assert!(
        fixed(
            rule,
            "def f(xs):\n    return g(items=[x for x in xs], flag=True)"
        )
        .contains("items = [x for x in xs]")
    );
}

#[test]
fn comprehension_merges_dicts() {
    let rule = "comprehension-merges-dicts";
    let before = r#"def table(models, catalog):
    return [{"id": m.id, **owner(m), **limits(catalog, m)} for m in models]"#;
    let after = r#"def table(models, catalog):
    rows = []
    for m in models:
        row = {"id": m.id}
        row.update(owner(m))
        row.update(limits(catalog, m))
        rows.append(row)
    return rows"#;
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);
    assert_eq!(
        marked(rule, "[{'k': x, **{k:v for k,v in x}} for x in xs]"),
        [""; 0]
    );
    assert_eq!(marked(rule, "(f(**x) for x in xs)").len(), 1);
}
