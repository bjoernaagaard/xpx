//! Focused `arch` cases: the spec examples and the variants that the golden samples do not reach.

use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn rule_set(rule: &str) -> RuleSet {
    RuleSet::from_selectors(&[format!("arch/{rule}")], &[]).expect("rule must be registered")
}

/// The source text that each diagnostic marks.
fn marked<'s>(rule: &str, source: &'s str) -> Vec<&'s str> {
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    assert!(result.syntax_error.is_none(), "invalid sample: {source}");
    result
        .diagnostics
        .iter()
        .map(|d| &source[usize::from(d.range.start())..usize::from(d.range.end())])
        .collect()
}

fn messages(rule: &str, source: &str) -> Vec<String> {
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    result.diagnostics.into_iter().map(|d| d.message).collect()
}

/// Apply one pass of every fix and check that the result parses.
fn fixed(rule: &str, source: &str) -> String {
    let path = Path::new("sample.py");
    let rules = rule_set(rule);
    let result = xpx::check_source(source, path, &rules);
    let (output, _) = apply_fixes(source, &result.diagnostics, true);
    let after = xpx::check_source(&output, path, &rules);
    assert!(after.syntax_error.is_none(), "invalid fix: {output}");
    output
}

#[test]
fn opt_bandwidth_is_replaced_on_finite_kernels_only() {
    let rule = "opt-bandwidth-as-bandwidth";
    let source = "\
from arch.covariance.kernel import Andrews, Bartlett
import arch.covariance.kernel
first = Bartlett(returns)
again = Bartlett(returns, bandwidth=first.opt_bandwidth)
dotted = arch.covariance.kernel.TukeyParzen(returns, bandwidth=first.opt_bandwidth)
equal = Andrews(returns, bandwidth=first.opt_bandwidth)
other = first.opt_bandwidth
";
    assert_eq!(
        marked(rule, source),
        [
            "bandwidth=first.opt_bandwidth",
            "bandwidth=first.opt_bandwidth"
        ]
    );
    assert!(messages(rule, source)[1].contains("arch.covariance.kernel.TukeyParzen uses"));
    let output = fixed(rule, source);
    assert!(output.contains("again = Bartlett(returns, bandwidth=first.bandwidth)\n"));
    assert!(output.contains("equal = Andrews(returns, bandwidth=first.opt_bandwidth)\n"));
}
