use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn polars_rules(id: &str) -> RuleSet {
    RuleSet::from_selectors(&[id.to_string()], &[]).expect("valid polars rule selector")
}

#[test]
fn polars_silent_dtype_coercion_example_and_fix() {
    let source = "\
import polars as pl

frame = frame.with_columns(pl.col('amount').cast(pl.Float64, strict=False))
ok = frame.with_columns(pl.col('amount').cast(pl.Float64, strict=True))
";
    let rule_set = polars_rules("polars/polars-silent-dtype-coercion");
    let res = xpx::check_source(source, Path::new("sample.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    assert_eq!(res.diagnostics.len(), 1);
    assert_eq!(res.diagnostics[0].location.line.get(), 3);

    // Unsafe fix only applies when include_unsafe=true.
    let (_, safe_count) = apply_fixes(source, &res.diagnostics, false);
    assert_eq!(safe_count, 0);

    let (fixed, unsafe_count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(unsafe_count, 1);
    assert_eq!(
        fixed,
        "\
import polars as pl

frame = frame.with_columns(pl.col('amount').cast(pl.Float64))
ok = frame.with_columns(pl.col('amount').cast(pl.Float64, strict=True))
"
    );
}
