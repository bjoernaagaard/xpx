use std::path::Path;

use xpx::registry::RuleSet;

fn check(source: &str) -> xpx::FileCheckResult {
    let rules =
        RuleSet::from_selectors(&["hierarchicalforecast".to_string()], &[]).expect("valid pack");
    xpx::check_source(source, Path::new("sample.py"), &rules)
}

#[test]
fn mintrace_without_insample_checks_chained_adjacent_and_negatives() {
    let source = "\
from hierarchicalforecast.core import HierarchicalReconciliation
from hierarchicalforecast.methods import BottomUp, MinTrace

def run(base, summing, tags, fitted, opts, others, other):
    hrec = HierarchicalReconciliation(reconcilers=[MinTrace(method=\"mint_shrink\")])
    bad1 = hrec.reconcile(base, tags, summing)
    hrec2 = HierarchicalReconciliation(reconcilers=[MinTrace(method=\"mint_shrink\")])
    bad2 = hrec2.reconcile(Y_hat_df=base, S_df=summing, tags=tags, Y_df=None)
    bad3 = HierarchicalReconciliation([MinTrace(\"mint_shrink\")]).reconcile(base, tags, summing)
    hrec_mut = HierarchicalReconciliation(reconcilers=[MinTrace(method=\"mint_shrink\")])
    hrec_mut.reconcilers = [BottomUp()]
    ok_mutated = hrec_mut.reconcile(base, tags, summing)
    hrec_ydf = HierarchicalReconciliation(reconcilers=[MinTrace(method=\"mint_shrink\")])
    ok_ydf = hrec_ydf.reconcile(Y_hat_df=base, S_df=summing, tags=tags, Y_df=fitted)
    hrec_pos = HierarchicalReconciliation(reconcilers=[MinTrace(method=\"mint_shrink\")])
    ok_pos = hrec_pos.reconcile(base, tags, summing, fitted)
    hrec_unpack = HierarchicalReconciliation(reconcilers=[MinTrace(method=\"mint_shrink\")])
    ok_unpack = hrec_unpack.reconcile(base, tags, summing, **opts)
    hrec_temp = HierarchicalReconciliation(reconcilers=[MinTrace(method=\"mint_shrink\")])
    ok_temporal = hrec_temp.reconcile(base, tags, summing, temporal=True)
    hrec_comp = HierarchicalReconciliation(reconcilers=[MinTrace(method=\"mint_shrink\")])
    ok_comp = [hrec_comp.reconcile(base, tags, summing) for hrec_comp in others]
    hrec_walrus = HierarchicalReconciliation(reconcilers=[MinTrace(method=\"mint_shrink\")])
    ok_walrus = ((hrec_walrus := other), hrec_walrus.reconcile(base, tags, summing))
    ok_bottom = HierarchicalReconciliation(reconcilers=[BottomUp()]).reconcile(base, tags, summing)
    return bad1, bad2, bad3, ok_mutated, ok_ydf, ok_pos, ok_unpack, ok_temporal, ok_comp, ok_walrus, ok_bottom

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
    assert_eq!(lines, vec![6, 8, 9]);
    assert!(
        res.diagnostics
            .iter()
            .all(|d| d.rule.id == "hierarchicalforecast/mintrace-without-insample")
    );
}
