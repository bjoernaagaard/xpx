use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn hamilton_rules(id: &str) -> RuleSet {
    RuleSet::from_selectors(&[id.to_string()], &[]).expect("valid hamilton rule selector")
}

#[test]
fn hamilton_node_mutates_input_all_variants_and_fixes() {
    let source = "\
import pandas as pd
from hamilton.function_modifiers import dataloader, mutate

def clipped(raw: pd.DataFrame) -> pd.DataFrame:
    \"\"\"Clip negatives.\"\"\"
    raw.loc[raw['uk'] < 0, 'uk'] = 0
    return raw

def aliased(buildings: pd.DataFrame) -> pd.DataFrame:
    gdf = buildings
    gdf['area'] = gdf['width'] * gdf['depth']
    return gdf

def popper(items: list) -> int:
    return items.pop()

@dataloader()
def loaded(raw: pd.DataFrame) -> pd.DataFrame:
    raw['x'] = 1
    return raw

@mutate()
def mutated(raw: pd.DataFrame) -> pd.DataFrame:
    raw['x'] = 1
    return raw
";
    let rule_set = hamilton_rules("hamilton/node-mutates-input");
    let res = xpx::check_source(source, Path::new("nodes.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![6, 11, 15]);

    let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(count, 3);
    assert!(fixed.contains("    raw = raw.copy()\n    raw.loc"));
    assert!(fixed.contains("    gdf = buildings.copy()\n"));
    assert!(fixed.contains("    items = items.copy()\n    return items.pop()"));

    let after = xpx::check_source(&fixed, Path::new("nodes.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}
