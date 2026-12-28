use std::path::Path;

use xpx::registry::RuleSet;

fn check(source: &str) -> xpx::FileCheckResult {
    let rules =
        RuleSet::from_selectors(&["hierarchicalforecast".to_string()], &[]).expect("valid pack");
    xpx::check_source(source, Path::new("sample.py"), &rules)
}

#[test]
fn mintrace_without_insample_checks_chained_assigned_and_negatives() {
    let source = "\
from hierarchicalforecast.core import HierarchicalReconciliation
from hierarchicalforecast.methods import BottomUp, MinTrace

def run(base, summing, tags, fitted, opts):
    hrec = HierarchicalReconciliation(reconcilers=[MinTrace(method=\"mint_shrink\")])
    bad1 = hrec.reconcile(base, tags, summing)
    bad2 = hrec.reconcile(Y_hat_df=base, S_df=summing, tags=tags, Y_df=None)
    bad3 = HierarchicalReconciliation([MinTrace(\"mint_shrink\")]).reconcile(base, tags, summing)
    ok_ydf = hrec.reconcile(Y_hat_df=base, S_df=summing, tags=tags, Y_df=fitted)
    ok_pos = hrec.reconcile(base, tags, summing, fitted)
    ok_unpack = hrec.reconcile(base, tags, summing, **opts)
    ok_temporal = hrec.reconcile(base, tags, summing, temporal=True)
    ok_bottom = HierarchicalReconciliation(reconcilers=[BottomUp()]).reconcile(base, tags, summing)
    return bad1, bad2, bad3, ok_ydf, ok_pos, ok_unpack, ok_temporal, ok_bottom

def shadowed(HierarchicalReconciliation, MinTrace, base, tags, summing):
    hrec = HierarchicalReconciliation(reconcilers=[MinTrace(method=\"mint_shrink\")])
    return hrec.reconcile(base, tags, summing)
";
    let res = check(source);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![6, 7, 8]);
    assert!(
        res.diagnostics
            .iter()
            .all(|d| d.rule.id == "hierarchicalforecast/mintrace-without-insample")
    );
}
