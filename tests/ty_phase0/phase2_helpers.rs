//! Phase 2A domain helpers: import effects, caller propagation, receiver identity, join keys and
//! `NumPy` array facts, checked against the curated fixtures and against soundness counterexamples.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use ruff_python_ast as ast;
use ruff_text_size::Ranged;
use xpx::types::{
    ArrayDtype, ArrayFacts, DiagonalSide, EffectCertainty, EnvironmentMode, FileFacts,
    ImportWalkStatus, ImportedSideEffects, ObjectLibrary, PandasPlottingBackend, ProbeId,
    ShapeCompatibility, TyConfig, TyTypeProvider, TypeProvider, ValueKind, XpxDb, array_facts,
    collect_imported_side_effects, diagonal_product_evidence,
    expr_matches_probe_with_caller_propagation, has_prior_method_call, prove_join_keys,
    prove_parameter_via_callers,
};

use super::{
    TempWorkspace, curated_sample, find_function, find_method_calls, find_name_loads,
    find_named_calls, offline_db, receiver_of,
};

fn with_facts<R>(
    db: &XpxDb,
    path: &Path,
    check: impl FnOnce(&FileFacts<'_, '_, '_>, &str) -> R,
) -> R {
    let loaded = db.load_target_file(path, false).expect("parse");
    let provider = TyTypeProvider::new(db, loaded.program_file);
    let facts = FileFacts::new(&provider, loaded.parsed());
    check(&facts, loaded.source.as_str())
}

fn with_source<R>(source: &str, check: impl FnOnce(&FileFacts<'_, '_, '_>, &str) -> R) -> R {
    let ws = TempWorkspace::new("phase2");
    let path = ws.write("case.py", source);
    with_facts(&offline_db(ws.path()), &path, check)
}

fn line_of(source: &str, node: &impl Ranged) -> usize {
    source[..node.start().to_usize()].matches('\n').count() + 1
}

fn marked_lines(source: &str, rule: &str) -> BTreeSet<usize> {
    source
        .lines()
        .enumerate()
        .filter(|(_, line)| {
            line.split_once("# xpd:")
                .is_some_and(|(_, rules)| rules.split(',').any(|name| name.trim() == rule))
        })
        .map(|(index, _)| index + 1)
        .collect()
}

// --- Join keys ---------------------------------------------------------------------------------

/// Lines of every join that the helper cannot prove, keyed the way Phase 2B will report them.
fn unproven_join_lines(
    facts: &FileFacts<'_, '_, '_>,
    source: &str,
    library: ObjectLibrary,
) -> BTreeSet<usize> {
    let method = if library == ObjectLibrary::Pandas {
        "merge"
    } else {
        "join"
    };
    find_method_calls(&facts.parsed().syntax().body, method)
        .into_iter()
        .filter(|call| call.arguments.find_keyword("validate").is_none())
        .filter(|call| {
            !prove_join_keys(facts, call, library)
                .is_some_and(xpx::types::JoinKeyEvidence::cannot_repeat_rows)
        })
        .map(|call| line_of(source, &call.func.as_attribute_expr().expect("method").attr))
        .collect()
}

#[test]
fn key_guarantee_fixtures_match_every_marker() {
    for (sample, library, rule, functions) in [
        (
            "pandas/key_guarantees.py",
            ObjectLibrary::Pandas,
            "merge-without-validate",
            21,
        ),
        (
            "polars/key_guarantees.py",
            ObjectLibrary::Polars,
            "polars-join-without-validate",
            7,
        ),
    ] {
        let Some(path) = curated_sample(sample) else {
            continue;
        };
        let db = offline_db(path.parent().expect("parent"));
        with_facts(&db, &path, |facts, source| {
            let cases = facts
                .parsed()
                .syntax()
                .body
                .iter()
                .filter(|stmt| stmt.is_function_def_stmt())
                .count();
            assert_eq!(cases, functions, "{sample}");
            assert_eq!(
                unproven_join_lines(facts, source, library),
                marked_lines(source, rule),
                "{sample}"
            );
        });
    }
}

/// Wraps statements in a function and returns whether its one join is proven.
fn join_is_proven(library: ObjectLibrary, body: &str) -> bool {
    let mut source = String::from(
        "import pandas as pd\nimport polars as pl\n\ndef case(a, b, c, f, flag, items):\n",
    );
    for line in body.lines() {
        source.push_str("    ");
        source.push_str(line);
        source.push('\n');
    }
    with_source(&source, |facts, _| {
        let method = if library == ObjectLibrary::Pandas {
            "merge"
        } else {
            "join"
        };
        let body = &facts.parsed().syntax().body;
        let call = find_method_calls(body, method)
            .into_iter()
            .max_by_key(Ranged::start)
            .expect("one join");
        prove_join_keys(facts, call, library)
            .is_some_and(xpx::types::JoinKeyEvidence::cannot_repeat_rows)
    })
}

fn assert_joins(library: ObjectLibrary, expected: bool, cases: &[&str]) {
    for body in cases {
        assert_eq!(
            join_is_proven(library, body),
            expected,
            "{library:?}:\n{body}"
        );
    }
}

#[test]
fn pandas_key_proofs_accept_sound_producers_and_preservers() {
    assert_joins(
        ObjectLibrary::Pandas,
        true,
        &[
            // Producers.
            "r = b.drop_duplicates('k')\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k', keep='last')\npd.merge(a, r, how='left', on='k')",
            "r = b.drop_duplicates('k')\nr.merge(a, on=['k'], how='right')",
            "r = b.groupby('k', as_index=False).agg({'v': 'sum'})\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False).agg(total=('v', 'sum'))\na.merge(r, on='k', how='left')",
            "r = b.groupby(['k', 'd']).size().reset_index(name='n')\na.merge(r, on=['k', 'd'], how='left')",
            "s = b.groupby('k')['v'].sum()\nr = s.sort_values().reset_index()\na.merge(r, on='k', how='left')",
            "if not b['k'].is_unique:\n    raise ValueError\na.merge(b, on='k', how='left')",
            "assert flag and not b.duplicated(subset=['k']).any()\na.merge(b, on='k', how='left')",
            "if flag or b['k'].duplicated().any():\n    return None\na.merge(b, on='k', how='left')",
            "x = a.drop_duplicates('k').merge(b.drop_duplicates('k'), on='k')\nx.merge(c.drop_duplicates('k'), on='k')",
            // A key that is unique alone is unique together with more columns.
            "r = b.drop_duplicates('k')\na.merge(r, on=['k', 'd'], how='left')",
            "r = b.drop_duplicates('k')\na.merge(r, left_on='x', right_on='k', how='left')",
            // On nonempty frames drop_duplicates checks string keys against complete column
            // labels. It raises on MultiIndex columns even if the top level includes "k".
            "r = b.drop_duplicates('k').copy()\nr = r[(r['v'] > 0) & ~r['w'].isna()]\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nmask = r['v'] > 0\nr = r.loc[mask]\na.merge(r[:5], on='k', how='left')",
            "r = b.drop_duplicates('k').assign(v=1)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k').drop(columns=['v']).dropna(subset=['w'])\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False).agg({'v': 'max', 'w': lambda s: s.iloc[0]})\na.merge(r, on='k', how='left')",
            "if b.duplicated('k').any():\n    raise ValueError\nelse:\n    print(b)\na.merge(b, on='k', how='left')",
            "r = b.groupby('k', as_index=False).agg({'v': sum, 'w': 'max'})\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False).agg({'v': 'sum'})\nr = r[r['v'] > 0]\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False).agg(w=('v', 'sum'))\nr = r[r['w'] > 0]\na.merge(r, on='k', how='left')",
            "low = 3\nr = b.drop_duplicates('k')\nr = r[(r['v'] > r['v'].mean()) | (r.w == low)]\na.merge(r, on='k', how='left')",
            "for x in items:\n    assert b['k'].is_unique\n    x.merge(b, on='k', how='left')\n    b = f(x)",
            "r = b.drop_duplicates('k').assign(v=lambda d: d.v.astype(int) + 1)\na.merge(r, on='k', how='left')",
            "import numpy as np\nr = b.drop_duplicates('k')\ntop = np.max(r['v'].values)\nfirst = r['v'].values[0]\ntotal = r['v'].to_numpy().sum()\nhigh = r['v'].values[r['v'] > 3]\na.merge(r, on='k', how='left')",
            "t = pd.read_csv(f).groupby('k').sum()\nr = t[['v']].reset_index()\na.merge(r, on='k', how='left')",
            "r = b.groupby('k')[['v', 'w']].sum()[['v']].reset_index()\na.merge(r, on='k', how='left')",
            // Both branches prove the key.
            "if flag:\n    r = b.drop_duplicates('k')\nelse:\n    r = c.drop_duplicates('k')\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k') if flag else c.drop_duplicates('k')\na.merge(r, on='k', how='left')",
            // Reads leave the frame alone, and writes after the join come too late to matter.
            "r = b.drop_duplicates('k')\nprint(len(r), r.shape)\na.merge(r, on='k', how='left')\nr['k'] = 1",
            "for x in items:\n    r = x.drop_duplicates('k')\n    a.merge(r, on='k', how='left')\n    r['k'] = 1",
            "def helper(r):\n    r['k'] = 1\nr = b.drop_duplicates('k')\na.merge(r, on='k', how='left')",
        ],
    );
}

#[test]
fn pandas_key_proofs_reject_every_invalidator() {
    assert_joins(
        ObjectLibrary::Pandas,
        false,
        &[
            // An aggregate that reuses the key name replaces the key (checked on pandas 3.1.2).
            "r = b.groupby('k', as_index=False).agg(k=('v', 'count'))\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False).agg({'k': 'count'})\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False)['k'].count()\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False).agg(f)\na.merge(r, on='k', how='left')",
            // More than one row per group, or an unknown grouping.
            "r = b.groupby('k', as_index=False).head(2)\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False).quantile([0.1, 0.9])\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=flag)['v'].sum()\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', axis=1)['v'].sum().reset_index()\na.merge(r, on='k', how='left')",
            "r = b.groupby('k')['v'].sum().reset_index(drop=True)\na.merge(r, on='k', how='left')",
            "r = b.groupby(items)['v'].sum().reset_index()\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False).agg('head')\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False).agg({'v': ['sum', 'max']})\nr = r[r['v'] > 0]\na.merge(r, on='k', how='left')",
            // A guard or a second grouping proves the keys but keeps the two column levels.
            "r = b.groupby('k').ohlc().reset_index()\nassert r['k'].is_unique\nr = r[r['v'] > 0]\na.merge(r, on='k', how='left')",
            "r = pd.concat({'v': b, 'w': c}, axis=1).reset_index()\nassert r['k'].is_unique\nr = r[r['v'] > 0]\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr = r[r['v'].dt.components > 0]\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False).agg({'v': ['sum', 'max']})\nassert r['k'].is_unique\nr = r[r['v'] > 0]\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False).agg({'v': ['sum', 'max']})\nr = r.groupby('k', as_index=False).sum()\nr = r.loc[r['v'].notna()]\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False).agg({'v': ['sum', 'max']})\nr = c.merge(r, on='k', validate='1:1')\nr = r[r['v'] > 0]\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False).agg({'v': 'cumsum'})\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False).agg(v=('v', 'head'))\na.merge(r, on='k', how='left')",
            "how = 'head'\nr = b.groupby('k', as_index=False).agg({'v': how})\na.merge(r, on='k', how='left')",
            "r = b.groupby('k', as_index=False).agg({'v': undefined})\na.merge(r, on='k', how='left')",
            // `df[frame_mask]` replaces values with NaN and keeps every row.
            "r = b.drop_duplicates('k')\nr = r[r > 1]\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr = r[r.isna()]\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr = r[f]\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr = r[c.scores > 0]\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr = r[r > r['v']]\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr = r[r['v'] == r['v'].to_frame()]\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nmask = r['v'] > 0\nmask[:] = f\na.merge(r[mask], on='k', how='left')",
            "r = b.drop_duplicates('k')\nr = r[r.values > r.v.values]\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr = r[r.v.values > c.values]\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr = r[r.v > c]\na.merge(r, on='k', how='left')",
            // A dropped key can come back from an index of the same name.
            "r = b.drop_duplicates('k').drop(columns='k').reset_index()\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k').dropna(axis=1).reset_index()\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k').iloc[[0, 0]]\na.merge(r, on='k', how='left')",
            // A list selects rows of a grouped Series, and can repeat them.
            "s = b.groupby('k')['v'].sum()\nr = s[['x', 'y', 'x']].reset_index()\na.merge(r, on='k', how='left')",
            "r = b.groupby('k').size()[['x', 'x']].reset_index()\na.merge(r, on='k', how='left')",
            "s = pd.read_csv(f).groupby(['k', 'd']).agg('size')\nr = s.groupby('k').sum()[['x', 'x']].reset_index()\na.merge(r, on='k', how='left')",
            "r = b.groupby('k').sum()['v'][['x', 'x']].reset_index()\na.merge(r, on='k', how='left')",
            "r = b.groupby('k')[['v']].agg('size')[['x', 'x']].reset_index()\na.merge(r, on='k', how='left')",
            "s = b.set_index('k')['v']\nr = s.groupby('k').sum()[['x', 'x']].reset_index()\na.merge(r, on='k', how='left')",
            // Whole rows, part of a key, or a projection that drops a key.
            "r = b.drop_duplicates()\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates(['k', 'd'])\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')[['v']]\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates(f)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k', **f)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k').assign(v=c.v)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k').assign(v=lambda d: c.v)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k').assign(v=lambda d: d.v.reindex(range(3)))\na.merge(r, on='k', how='left')",
            // Writes through every path that ty does not report as a rebinding.
            "r = b.drop_duplicates('k')\nr.loc[0, 'k'] = 1\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr.k = 1\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr['k'] += 1\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr.update(c)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr.fillna(0, inplace=True)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr.pipe(f)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nwrite = r.insert\nwrite(0, 'k', 1)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nalias = r\nalias['k'] = 1\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nitems.append(r)\nf()\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nf(frame=[r])\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\ndef later():\n    r['k'] = 1\nlater()\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nlater = lambda: f(r)\nlater()\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\ndef later():\n    nonlocal r\n    r = c\nlater()\na.merge(r, on='k', how='left')",
            "r = r['k'] = b.drop_duplicates('k')\na.merge(r, on='k', how='left')",
            "r = other = b.drop_duplicates('k')\nother['k'] = 1\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nfill = r.fillna\nfill(0, inplace=True)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nfor r['k'] in items:\n    pass\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr = r.assign(**f)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr = r.replace(1, 2)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\ndef get():\n    return r\nget()['k'] = 1\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nlater = lambda r=r: r.update(c)\nlater()\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr['k'].replace(1, 2, inplace=True)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr['k'].update(c['k'])\na.merge(r, on='k', how='left')",
            // Control flow.
            "r = b.drop_duplicates('k')\nfor x in items:\n    a.merge(r, on='k', how='left')\n    f(r)",
            "for x in items:\n    if x:\n        r = x.drop_duplicates('k')\n    a.merge(r, on='k', how='left')\n    r['k'] = 1",
            "r = b\nfor x in items:\n    a.merge(r, on='k', how='left')\n    r = x.drop_duplicates('k')",
            "r = b.drop_duplicates('k')\ntry:\n    r['k'] = 1\nexcept KeyError:\n    a.merge(r, on='k', how='left')",
            "for x in items:\n    if x:\n        r['k'] = 1\n    else:\n        r = b.drop_duplicates('k')\na.merge(r, on='k', how='left')",
            // Guards that do not hold at the join.
            "if flag:\n    assert b['k'].is_unique\na.merge(b, on='k', how='left')",
            "try:\n    assert b['k'].is_unique\nexcept AssertionError:\n    pass\na.merge(b, on='k', how='left')",
            "assert b['k'].is_unique\nb = c\na.merge(b, on='k', how='left')",
            "assert b['k'].is_unique\nb['k'] = 1\na.merge(b, on='k', how='left')",
            "if b.duplicated('k').any():\n    raise ValueError\nelse:\n    b.update(c)\na.merge(b, on='k', how='left')",
            "if b.duplicated('k').any():\n    raise ValueError\nelif flag:\n    b.fillna(0, inplace=True)\na.merge(b, on='k', how='left')",
            "r = b\nassert r['k'].is_unique\nb['k'] = 1\na.merge(r, on='k', how='left')",
            "alias = b\nassert b['k'].is_unique\nalias['k'] = 1\na.merge(b, on='k', how='left')",
            "assert flag or b['k'].is_unique\na.merge(b, on='k', how='left')",
            "assert not b['k'].is_unique\na.merge(b, on='k', how='left')",
            "assert b['v'].is_unique\na.merge(b, on='k', how='left')",
            "if b.duplicated('k').any():\n    print('duplicate')\na.merge(b, on='k', how='left')",
            "if b.duplicated('k').all():\n    raise ValueError\na.merge(b, on='k', how='left')",
            "for x in items:\n    assert b['k'].is_unique\n    if x:\n        b = f(x)\n    x.merge(b, on='k', how='left')",
            "assert b['k'].is_unique and f(b)\na.merge(b, on='k', how='left')",
            "r = b if flag else c\nassert r['k'].is_unique\nb['k'] = 1\na.merge(r, on='k', how='left')",
            "r = items[0]\nassert r['k'].is_unique\nitems[0]['k'] = 1\na.merge(r, on='k', how='left')",
            "r, other = b, c\nassert r['k'].is_unique\nb['k'] = 1\na.merge(r, on='k', how='left')",
            // Joins: the wrong side, unknown arguments, or no named key.
            "r = b.drop_duplicates('k')\na.merge(r, on='k')",
            "r = b.drop_duplicates('k')\na.merge(r, on='k', how='outer')",
            "r = b.drop_duplicates('k')\na.merge(r, on='k', how=f)",
            "r = b.drop_duplicates('k')\na.merge(r, how='left')",
            "r = b.drop_duplicates('k')\na.merge(r, left_index=True, right_index=True, how='left')",
            "r = b.drop_duplicates('k')\nkeys = r['k'].array\nkeys[keys < 0] = 0\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nkeys = r.k.to_numpy()\nkeys[0] = 'x'\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr['k'].to_numpy()[r['k'] < 0] = 0\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr['k'].to_numpy().fill('x')\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nkeys = r['k'].array.ravel()\nkeys[0] = 0\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nkeys = r['k'].values[:, None]\nkeys[0, 0] = 'x'\na.merge(r, on='k', how='left')",
            "x = a.merge(b, on='k', validate='one_to_many')\nc.merge(x, on='k', how='left')",
            // Unique `d` on both sides does not make the matches on `k` unique.
            "r = b.drop_duplicates('d').merge(c.drop_duplicates('d'), on='k', suffixes=('', '_c'))\na.merge(r, on=['k', 'd'], how='left')",
            // A tuple names one column in pandas.
            "r = b.drop_duplicates('k')\na.merge(r, on=('k', 'd'), how='left')",
        ],
    );
}

#[test]
fn pandas_masks_need_evidence_about_the_source_columns() {
    assert_joins(
        ObjectLibrary::Pandas,
        false,
        &[
            "r = b.drop_duplicates('k')\na.merge(r[r['v'].between(c, 5)], on='k', how='left')",
            "r = b.drop_duplicates('k')\na.merge(r[r['v'].between(0, **c)], on='k', how='left')",
            "r = b.drop_duplicates('k')\na.merge(r[r.style.data > 0], on='k', how='left')",
            // A zero-column peer can still join with rows on its named index.
            "r = b.groupby('k')['v'].sum().reset_index()\npeer = pd.DataFrame(index=pd.Index([1, 2], name='k'), columns=pd.MultiIndex.from_tuples([], names=['x', 'y']))\nr[r['v'] > 0].merge(peer.drop_duplicates('k'), on='k')",
            "r = b.groupby('k')['v'].sum().reset_index()\npeer = c.drop_duplicates('k').reset_index()\nr[r['v'] > 0].merge(peer[['k']], on='k')",
            // A unique key can coexist with several columns under "v".
            "assert b['k'].is_unique\nr = b[b['v'] > 0]\na.merge(r, on='k', how='left')",
            "from pandas import pivot_table\nr = pivot_table(b, index='k', columns='d', values=['v']).reset_index()\nassert r['k'].is_unique\na.merge(r[r['v'] > 0], on='k', how='left')",
            "r = b.drop_duplicates('k')\nr.columns = pd.MultiIndex.from_tuples([('k', ''), ('v', 'x')])\nassert r['k'].is_unique\na.merge(r[r['v'] > 0], on='k', how='left')",
            "assert b['k'].is_unique\nmask = b['v'] > 0\na.merge(b.loc[mask], on='k', how='left')",
            "r = b.drop_duplicates('k')\nr = r[r['v'] > r['v'].shift([1, 2])]\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\nr = r[r._values > 0]\na.merge(r, on='k', how='left')",
            "class Fake:\n    def drop_duplicates(self, k) -> pd.DataFrame: return c\nr = Fake().drop_duplicates('k')\nassert r['k'].is_unique\na.merge(r[r['v'] > 0], on='k', how='left')",
            "class Fake:\n    def groupby(self, k): return self\n    def agg(self, **kw) -> pd.DataFrame: return c\nr = Fake().groupby('k').agg(v=('v', 'sum'))\nassert r['k'].is_unique\na.merge(r[r['v'] > 0], on='k', how='left')",
            // The spelling of the variable survives a rebinding. Its columns need not.
            "r = b.groupby('k').ohlc().reset_index()\nmask = r['v'] > 0\nr = c.drop_duplicates('k')\na.merge(r[mask], on='k', how='left')",
            "r = b.drop_duplicates('k')\nmask = c['v'] > 0\nif flag:\n    mask = r['v'] > 0\na.merge(r[mask], on='k', how='left')",
            // The selected group may still contain several subcolumns.
            "r = b.groupby('k')['v'].sum().reset_index()\na.merge(r[r['v'] > 0], on='k', how='left')",
            "r = b.groupby('k')['v'].sum().reset_index()\nassert a['k'].is_unique\na.merge(r[r['v'] > 0], on='k')",
        ],
    );
    assert_joins(
        ObjectLibrary::Pandas,
        true,
        &[
            "from pandas import pivot_table\nr = pivot_table(b, index='k', columns='d', values=['v']).reset_index()\nassert r['k'].is_unique\na.merge(r[:5], on='k', how='left')",
            "r = b.drop_duplicates('k')\nr.columns = pd.MultiIndex.from_tuples([('k', ''), ('v', 'x')])\nassert r['k'].is_unique\na.merge(r, on='k', how='left')",
            "r = b.groupby('k').ohlc().reset_index()\nr = c.drop_duplicates('k')\nmask = r['v'] > 0\na.merge(r[mask], on='k', how='left')",
        ],
    );
}

#[test]
fn pandas_filters_keep_flat_columns_through_row_operations() {
    assert_joins(
        ObjectLibrary::Pandas,
        true,
        &[
            "r = b.drop_duplicates('k')\nr = r[r['v'] > 0]\nr = r[r['w'] > 0]\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')[:9].reset_index(drop=True).dropna().assign(v=1)\na.merge(r[r['v'] > 0], on='k', how='left')",
            "r = b.groupby('k').agg(t=('v', 'sum')).reset_index()\na.merge(r[r['t'] > 0], on='k', how='left')",
            "r = b.groupby('k').agg(t=pd.NamedAgg(column='v', aggfunc='sum')).reset_index()\na.merge(r[r['t'] > 0], on='k', how='left')",
            "r = b.drop_duplicates('k') if flag else c.drop_duplicates('k')\na.merge(r[r['v'] > 0], on='k', how='left')",
        ],
    );
}

#[test]
fn pandas_masks_distinguish_column_accessors_and_index_resets() {
    assert_joins(
        ObjectLibrary::Pandas,
        true,
        &[
            "r = b.drop_duplicates('k')\na.merge(r[r['d'].dt.year > 2020], on='k', how='left')",
            "r = b.drop_duplicates('k')\na.merge(r[r['s'].str.len() > 3], on='k', how='left')",
            "r = b.drop_duplicates('k')\na.merge(r[r['s'].str.strip().str.lower() == 'x'], on='k', how='left')",
            "r = b.drop_duplicates('k')\na.merge(r[r['s'].astype(str).str.len() > 3], on='k', how='left')",
            "r = b.drop_duplicates('k')\na.merge(r[r['index'] > 0], on='k', how='left')",
            "r = b.drop_duplicates('k').assign(y=lambda d: d['d'].dt.year, s=lambda d: d['s'].str.lower(), idx=lambda d: d.index)\na.merge(r, on='k', how='left')",
            "r = b.groupby('k').size().reset_index(name='n')\na.merge(r[r['n'] > 0], on='k', how='left')",
        ],
    );
    assert_joins(
        ObjectLibrary::Pandas,
        false,
        &[
            "r = b.drop_duplicates('k')\na.merge(r[r.index > 0], on='k', how='left')",
            "b = pd.DataFrame(index=pd.Index(['x', 'x'], name='k'))\nr = b.drop_duplicates('k')\na.merge(r[r.index.str.casefold() == 'x'], on='k', how='left')",
            "r = b.groupby('k').size().reset_index(name=('v', 'x'))\nassert r['k'].is_unique\na.merge(r[r['v'] > 0], on='k', how='left')",
            "r = b.drop_duplicates('k').assign(v=lambda d: d.attrs)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k').assign(v=lambda d: d.flags)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k').assign(v=lambda d: d.shape)\na.merge(r, on='k', how='left')",
            "r = b.drop_duplicates('k')\na.merge(r[r['s'].str.split(expand=True) == 'x'], on='k', how='left')",
            "r = b.drop_duplicates('k')\na.merge(r[r['d'].dt.year.values > 2000], on='k', how='left')",
            "r = b.drop_duplicates('k').reset_index()\na.merge(r[r['v'] > 0], on='k', how='left')",
        ],
    );
}

// A Series can have a tuple name, and pandas-stubs can report a Series for
// a multi-column group selection. Neither guarantees a flat reset result.
const AMBIGUOUS_RESETS: &str = r"
import pandas as pd

def tuple_name(a: pd.DataFrame):
    r = pd.Series([1, 2], name=('v', 'x'), index=pd.Index([1, 2], name='k')).reset_index()
    assert r['k'].is_unique
    return a.merge(r[r['v'] > 0], on='k', how='left')

def tuple_group_size(a: pd.DataFrame):
    b = pd.Series([1, 2], name=('v', 'x'), index=pd.Index([1, 2], name='k'))
    r = b.groupby('k').size().reset_index()
    return a.merge(r[r['v'] > 0], on='k', how='left')

def annotated(a: pd.DataFrame, b: pd.DataFrame):
    r = b.groupby('k')['v'].sum().reset_index()
    return a.merge(r[r['v'] > 0], on='k', how='left')
";

fn assert_ambiguous_resets(facts: &FileFacts<'_, '_, '_>, source: &str) {
    assert_eq!(
        unproven_join_lines(facts, source, ObjectLibrary::Pandas).len(),
        3
    );
}

#[test]
fn series_type_does_not_prove_flat_columns_after_reset() {
    with_source(AMBIGUOUS_RESETS, assert_ambiguous_resets);
}

#[test]
fn group_sizes_with_known_output_names_have_flat_columns() {
    let source = r"
import pandas as pd

def frame_size(a, b: pd.DataFrame):
    r = b.groupby('k').size().reset_index()
    return a.merge(r[r['k'] > 0], on='k', how='left')

def renamed_size(a, b: pd.Series):
    r = b.groupby('k').size().reset_index(name='n')
    return a.merge(r[r['n'] > 0], on='k', how='left')
";
    with_source(source, |facts, source| {
        assert!(unproven_join_lines(facts, source, ObjectLibrary::Pandas).is_empty());
    });
}

#[test]
fn joins_need_reliable_bindings_on_exception_paths() {
    assert_joins(
        ObjectLibrary::Pandas,
        false,
        &[
            "try:\n    f()\nfinally:\n    class Cleanup:\n        r = b.drop_duplicates('k')\n        a.merge(r, on='k', how='left')",
            "def unrelated():\n    try:\n        f()\n    finally:\n        return\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "def unrelated():\n    try:\n        _ = {flag: 1}\n    except TypeError:\n        pass\n    except Exception:\n        raise\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "try:\n    f()\nfinally:\n    def cleanup():\n        r = b.drop_duplicates('k')\n        a.merge(r, on='k', how='left')\n    cleanup()",
            "from typing import NoReturn\ndef abort(f) -> NoReturn:\n    with f():\n        raise ValueError\nr = b.drop_duplicates('k')\nif flag:\n    r = c\n    abort(f)\na.merge(r, on='k', how='left')",
            "r = c\ntry:\n    _ = {flag: 1}\n    r = b.drop_duplicates('k')\nfinally:\n    a.merge(r, on='k', how='left')",
            "r = c\ntry:\n    _ = {flag: 1}\n    r = b.drop_duplicates('k')\nfinally:\n    return a.merge(r, on='k', how='left')",
        ],
    );
    for expr in ["{flag: 1}", "{flag}", "f'{flag:d}'", "[*flag]"] {
        let body = format!(
            "def limit(flag):\n    val = pd.DataFrame()\n    try:\n        _ = {expr}\n        val = 1\n    except Exception:\n        pass\n    return val\nr = b.drop_duplicates('k')\na.merge(r[r['v'] > limit(flag)], on='k', how='left')"
        );
        assert!(!join_is_proven(ObjectLibrary::Pandas, &body), "{body}");
    }
}

#[test]
fn calls_from_function_headers_and_union_members_can_suppress() {
    for invocation in [
        "@risky\ndef nested(): pass",
        "def nested(x=risky(int)): pass",
        "def nested(x: risky(int)): pass",
        "def nested() -> risky(int): pass",
        "def safe(x): return x\nselect = safe if flag else risky\nselect(int)",
    ] {
        let body = format!(
            "def risky(x):\n    with f():\n        raise ValueError\n    return x\n{invocation}\na.merge(b.drop_duplicates('k'), on='k', how='left')"
        );
        assert!(!join_is_proven(ObjectLibrary::Pandas, &body), "{body}");
    }
}

#[test]
fn implicit_calls_can_suppress_exceptions() {
    assert_joins(
        ObjectLibrary::Pandas,
        false,
        &[
            "class Box:\n    @property\n    def threshold(self) -> int:\n        with f(): pass\n        return 1\nr = b.drop_duplicates('k')\na.merge(r[r['v'] > Box().threshold], on='k', how='left')",
            "class Risky:\n    def __init__(self, fn):\n        with f(): pass\n@Risky\ndef nested(): pass\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "class Risky:\n    def __new__(cls, fn):\n        with f(): pass\n        return fn\n@Risky\ndef nested(): pass\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "class Risky:\n    def __call__(self, fn):\n        with f(): pass\n        return fn\n@Risky()\ndef nested(): pass\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "class Safe:\n    def __init__(self): pass\nclass Risky:\n    def __init__(self):\n        with f(): pass\n(Safe if flag else Risky)()\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "class Reducer:\n    def __init__(self, values):\n        with f(): pass\nr = b.groupby('k', as_index=False).agg({'v': Reducer})\na.merge(r, on='k', how='left')",
            "class Manager:\n    def __init__(self): self.__exit__ = self._noop\n    def _noop(self, *exc) -> None: pass\n    def __enter__(self): pass\n    def __exit__(self, *exc): return True\nwith Manager(): pass\na.merge(b.drop_duplicates('k'), on='k', how='left')",
        ],
    );
    assert_joins(
        ObjectLibrary::Pandas,
        true,
        &[
            "class Box:\n    @property\n    def threshold(self) -> int: return 1\n    def unused(self):\n        with open(f): pass\nr = b.drop_duplicates('k')\na.merge(r[r['v'] > Box().threshold], on='k', how='left')",
        ],
    );
}

#[test]
fn eager_classes_helpers_and_finally_can_hide_exceptions() {
    assert_joins(
        ObjectLibrary::Pandas,
        false,
        &[
            "class C:\n    val = c\n    with f():\n        _ = {flag: 1}\n        val = 1\nr = b.drop_duplicates('k')\na.merge(r[r['v'] > C.val], on='k', how='left')",
            "def threshold(f, flag):\n    val = pd.DataFrame()\n    with f():\n        _ = {flag: 1}\n        val = 1\n    return val\nr = b.drop_duplicates('k')\na.merge(r[r['v'] > threshold(f, flag)], on='k', how='left')",
            "def threshold():\n    with f():\n        return 1\nlimit = threshold()\nr = b.drop_duplicates('k').assign(v=limit)\na.merge(r, on='k', how='left')",
            "r = c\nwhile True:\n    try:\n        _ = {flag: 1}\n        r = b.drop_duplicates('k')\n    finally:\n        break\na.merge(r, on='k', how='left')",
        ],
    );
    assert_joins(
        ObjectLibrary::Polars,
        false,
        &[
            "def wanted():\n    with f():\n        return [1, 2]\nr = b.unique('k').filter(pl.col('k').is_in(wanted()))\na.join(r, on='k', how='left')",
        ],
    );
    assert_joins(
        ObjectLibrary::Pandas,
        true,
        &[
            "try:\n    _ = {flag: 1}\nexcept TypeError:\n    return\nexcept Exception:\n    raise\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "try:\n    r = b.drop_duplicates('k')\nfinally:\n    print(flag)\na.merge(r, on='k', how='left')",
        ],
    );
}

#[test]
fn join_inputs_can_come_from_enclosing_scopes() {
    let source = r"
import numpy as np
import pandas as pd
import polars as pl
from datetime import date

THRESHOLD = 5

def case(a, b, f):
    def unrelated():
        with open(f):
            return 1
    r = b.drop_duplicates('k')
    a.merge(r[r['v'] > THRESHOLD], on='k', how='left')
    a.merge(r[r['v'].between(0, THRESHOLD)], on='k', how='left')
    a.merge(r[r['v'] > date(2024, 1, 1)], on='k', how='left')
    a.merge(b.groupby('k', as_index=False).agg({'v': np.sum}), on='k', how='left')
    factor = 2
    a.merge(r.assign(v=lambda d: d['v'] * factor), on='k', how='left')
    a.join(b.unique('k').filter(pl.col('v') > THRESHOLD), on='k', how='left')
";
    with_source(source, |facts, source| {
        for library in [ObjectLibrary::Pandas, ObjectLibrary::Polars] {
            assert_eq!(
                unproven_join_lines(facts, source, library),
                BTreeSet::new(),
                "{library:?}"
            );
        }
    });
}

#[test]
fn joins_accept_known_non_suppressing_managers_and_plain_receivers() {
    assert_joins(
        ObjectLibrary::Pandas,
        true,
        &[
            "class Swallow:\n    def __exit__(self, *exc): return True\nclass M:\n    def __init__(self): self.__exit__ = Swallow().__exit__\n    def __enter__(self): pass\n    def __exit__(self, *exc) -> None: pass\nwith M(): pass\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "from pathlib import Path\nwith Path('data').open(): pass\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "from threading import Lock\nwith Lock(): pass\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "from zipfile import ZipFile\nwith ZipFile('data.zip'): pass\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "import sqlite3\nwith sqlite3.connect(':memory:'): pass\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "r = b.drop_duplicates('k')\nwith open(f, 'w') as fh:\n    fh.write('x')\na.merge(r, on='k', how='left')",
            "with open(f) as fh:\n    r = pd.read_csv(fh)\nassert r['k'].is_unique\na.merge(r, on='k', how='left')",
            "import warnings\nwith warnings.catch_warnings():\n    warnings.simplefilter('ignore')\nassert b['k'].is_unique\na.merge(b, on='k', how='left')",
            "from typing import Literal\nclass Propagate:\n    def __enter__(self): pass\n    def __exit__(self, *exc) -> Literal[False]: return False\nwith Propagate():\n    f()\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "raw, other = f()\na.merge(raw.drop_duplicates('k'), on='k', how='left')",
            "raw = pd.concat([pd.read_csv(p) for p in items])\na.merge(raw.drop_duplicates('k'), on='k', how='left')",
        ],
    );
}

#[test]
fn manager_entry_and_class_exit_can_suppress_exceptions() {
    assert_joins(
        ObjectLibrary::Pandas,
        false,
        &[
            "class Safe:\n    def __exit__(self, *exc) -> None: pass\nclass Swallow:\n    def __enter__(self): pass\n    def __exit__(self, *exc): return True\nclass M(Swallow):\n    def __init__(self): self.__exit__ = Safe().__exit__\nwith M(): pass\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "class Safe:\n    def __exit__(self, *exc) -> None: pass\nclass M:\n    def __init__(self): self.__exit__ = Safe().__exit__\n    def __enter__(self): pass\n    def __exit__(self, *exc): return True\nwith M(): pass\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "class M:\n    def __enter__(self) -> int:\n        with f(): pass\n        return 1\n    def __exit__(self, *exc) -> None: pass\nwith M() as limit:\n    r = b.drop_duplicates('k')\n    a.merge(r[r['v'] > limit], on='k', how='left')",
        ],
    );
}

#[test]
fn context_manager_exits_can_invalidate_join_inputs() {
    for (library, unique, join) in [
        (
            ObjectLibrary::Pandas,
            "b.drop_duplicates('k')",
            "a.merge(r, on='k', how='left')",
        ),
        (
            ObjectLibrary::Polars,
            "b.unique('k')",
            "a.join(r, on='k', how='left')",
        ),
    ] {
        let manager = "class Swallow:\n    def __enter__(self): pass\n    def __exit__(self, *exc): return True";
        assert_joins(
            library,
            false,
            &[
                &format!(
                    "{manager}\nr = {unique}\nif flag:\n    r = c\n    with Swallow():\n        return f'{{flag:d}}'\n{join}"
                ),
                &format!("r = c\nwith f():\n    _ = {{flag: 1}}\n    r = {unique}\n{join}"),
                &format!(
                    "from contextlib import suppress\nr = c\nwith suppress(ValueError):\n    f()\n    r = {unique}\n{join}"
                ),
                &format!(
                    "r = {unique}\nfor x in items:\n    {join}\n    with f():\n        r = c\n        raise ValueError"
                ),
                &format!("r = c\nwith open('in') as fh, f():\n    r = {unique}\n{join}"),
                &format!("def unrelated():\n    with f(): pass\nr = {unique}\n{join}"),
                &format!("with f():\n    r = {unique}\n    {join}"),
                &format!("r = {unique}\n{join}\nwith f():\n    r = c"),
                &format!("with f():\n    for x in items:\n        r = {unique}\n        {join}"),
            ],
        );
    }
}

#[test]
fn suppression_can_affect_types_and_captured_inputs() {
    assert_joins(
        ObjectLibrary::Pandas,
        false,
        &[
            "class Generator:\n    def __enter__(self): pass\n    def __exit__(self, *exc) -> None: yield\nwith Generator():\n    pass\na.merge(b.drop_duplicates('k'), on='k', how='left')",
            "r = c.copy()\nwith f():\n    r = b.copy()\nassert r['k'].is_unique\na.merge(r, on='k', how='left')",
            "with f():\n    _ = [*flag]\n    threshold = 1\ndef inner():\n    r = b.drop_duplicates('k')\n    return a.merge(r[r['v'] > threshold], on='k', how='left')",
            "with f():\n    raw = b\ninner = lambda: a.merge(raw.drop_duplicates('k'), on='k', how='left')",
            "def inner():\n    return a.merge(raw.drop_duplicates('k'), on='k', how='left')\nwith f():\n    raw = b\nreturn inner()",
        ],
    );
    for source in [
        r"
import pandas as pd

def case(a, b, f, threshold: int | pd.DataFrame):
    r = b.drop_duplicates('k')
    if isinstance(threshold, pd.DataFrame):
        with f():
            raise ValueError
    return a.merge(r[r['v'] > threshold], on='k', how='left')
",
        r"
import pandas as pd

with manager():
    pass

def captured(a, b):
    return a.merge(b.drop_duplicates('k'), on='k', how='left')
",
    ] {
        with_source(source, |facts, source| {
            assert_eq!(
                unproven_join_lines(facts, source, ObjectLibrary::Pandas).len(),
                1,
                "{source}"
            );
        });
    }
}

#[test]
fn exit_annotations_must_exclude_suppression() {
    for (prefix, returns, proven) in [
        ("", "None", true),
        ("async ", "None", true),
        ("async ", "bool", false),
        ("", "Any", false),
        ("", "Literal[True]", false),
        ("", "Unknown", false),
    ] {
        let marker = if prefix.is_empty() { "" } else { "a" };
        let source = format!(
            r"
from typing import Any, Literal
import pandas as pd
class Manager:
    {prefix}def __{marker}enter__(self): pass
    {prefix}def __{marker}exit__(self, *exc) -> {returns}: ...

{prefix}def case(a, b):
    {prefix}with Manager():
        pass
    return a.merge(b.drop_duplicates('k'), on='k', how='left')
"
        );
        with_source(&source, |facts, source| {
            assert_eq!(
                unproven_join_lines(facts, source, ObjectLibrary::Pandas).is_empty(),
                proven,
                "{prefix}{returns}"
            );
        });
    }
}

#[test]
fn key_proofs_stop_on_long_chains_of_variables() {
    let mut body = String::from("r0 = b\n");
    for i in 1..=3000 {
        writeln!(body, "r{i} = r{}", i - 1).unwrap();
    }
    body.push_str("assert r3000['k'].is_unique\nr = r3000[r3000['v'] > 0]\n");
    body.push_str("a.merge(r, on='k', how='left')");
    assert!(!join_is_proven(ObjectLibrary::Pandas, &body));
}

#[test]
fn polars_key_proofs_are_sound() {
    assert_joins(
        ObjectLibrary::Polars,
        true,
        &[
            "r = b.unique(subset='k').filter(pl.col('v') > 0).select('k', 'v')\na.join(r, 'k', 'left')",
            "r = b.lazy().group_by('k', 'd').agg(pl.len())\na.join(r, on=['k', 'd'], how='left')",
            "r = b.unique('k').with_columns(pl.col('v').sum().alias('w'), z=1)\na.join(r, on='k', how='left')",
            "r = b.unique('k').filter(pl.col('d').dt.year().is_in([1, 2]) & ~pl.col.v.is_null())\na.join(r, on='k', how='left')",
            "r = b.unique('k').select(['k', 'v']).sort(['v', pl.col('k').abs()], descending=[True, False])\na.join(r, on='k', how='left')",
            "wanted = [1, 2]\nr = b.unique('k').filter(pl.col('k').is_in(wanted)).top_k(f, by='v')\na.join(r, on='k', how='left')",
            "r = b.unique('k').with_columns(w=pl.when(pl.col('v') > 1).then(pl.lit('x')).otherwise(None))\na.join(r, on='k', how='left')",
            "r = b.unique('k').select('k', w=pl.col('v').cast(pl.Float64).rank().over('d') / pl.len())\na.join(r, on='k', how='left')",
            "assert b['k'].is_unique().all()\na.join(b, on='k', how='left')",
            "if b['k'].is_duplicated().any():\n    raise ValueError\na.join(b, on='k', how='left')",
            "x = a.join(b, on='k', validate='1:1')\nc.join(x, on='k', how='left')",
        ],
    );
    assert_joins(
        ObjectLibrary::Polars,
        false,
        &[
            // A regular expression can select several columns or none of the keys.
            "r = b.unique(subset='^k.*$')\na.join(r, on='^k.*$', how='left')",
            "r = b.unique('k').with_columns(k=pl.lit(1))\na.join(r, on='k', how='left')",
            "r = b.unique('k').with_columns(pl.col('v').alias('k'))\na.join(r, on='k', how='left')",
            "r = b.unique('k').select(pl.col('k') // 2)\na.join(r, on='k', how='left')",
            // The only row of a frame is repeated to match a longer expression.
            "r = b.unique('k').top_k(3, by='v').with_columns(rank=pl.int_range(1, 4))\na.join(r, on='k', how='left')",
            "r = b.unique('k').select('k', w=pl.col('tags').explode())\na.join(r, on='k', how='left')",
            "r = b.unique('k').with_columns(w=pl.col('v') + pl.lit(pl.Series([1, 2])))\na.join(r, on='k', how='left')",
            "r = b.unique('k').filter(pl.Series([True, True]))\na.join(r, on='k', how='left')",
            "r = b.lazy().unique('k').sort(b['v'])\na.join(r, on='k', how='left')",
            "r = b.lazy().unique('k').top_k(2, by=b['v'])\na.join(r, on='k', how='left')",
            "r = b.unique('k').sort('v', pl.col('tags').explode())\na.join(r, on='k', how='left')",
            "r = b.unique('k').filter(pl.col('k').is_in(b['tags']))\na.join(r, on='k', how='left')",
            "r = b.unique('k').with_columns(w=pl.col('v').sum().over('d', mapping_strategy='explode'))\na.join(r, on='k', how='left')",
            "r = b.unique('k')[[0, 0]]\na.join(r, on='k', how='left')",
            "r = b.unique('k')\nr.insert_column(0, f)\na.join(r, on='k', how='left')",
            "r = b.group_by('k').head(2)\na.join(r, on='k', how='left')",
            "r = b.group_by(pl.col('k') // 2).agg(pl.len())\na.join(r, on='k', how='left')",
            "r = b.unique('k').explode('tags')\na.join(r, on='k', how='left')",
            "r = b.unique(['k', 'd']).join(c.unique(['k', 'd']), on='k')\na.join(r, on=['k', 'd'], how='left')",
            // Validation ignores null keys, and an outer join adds them.
            "x = a.join(b, on='k', how='full', validate='1:1')\nc.join(x, on='k', how='left')",
            "x = a.join(b, on='k', how='left', validate='1:1')\nc.join(x, on='k', how='left')",
            "r = b.unique('k')\na.join(r, on='k', how='left', nulls_equal=True)",
        ],
    );
}

#[test]
fn key_proofs_reject_foreign_types_and_other_scopes() {
    let source = r#"
import pandas as pd

class Table:
    def drop_duplicates(self, key): return self
    def merge(self, other, on, how): return self

shared = pd.DataFrame().drop_duplicates("k")

def foreign(a, table: Table):
    lookup = table.drop_duplicates("k")
    return a.merge(lookup, on="k", how="left")

def closure(a):
    return a.merge(shared, on="k", how="left")

def comprehension(b, frames):
    lookup = b.drop_duplicates("k")
    return [frame.merge(lookup, on="k", how="left") for frame in frames]

def default(b, lookup=shared.head()):
    return b.merge(lookup, on="k", how="left")

pd.DataFrame().merge(shared, on="k", how="left")

try:
    import modin.pandas as mpd
except ImportError:
    import pandas as mpd

def module_function(b, orders):
    customers = b.drop_duplicates("k")
    return mpd.merge(customers, orders, on="k", how="left")
"#;
    with_source(source, |facts, source| {
        let unproven = unproven_join_lines(facts, source, ObjectLibrary::Pandas);
        assert_eq!(unproven, BTreeSet::from([12, 15, 19, 22, 33]));
    });
}

#[test]
fn key_proofs_reject_a_local_module_named_like_the_library() {
    let ws = TempWorkspace::new("shadow");
    ws.write(
        "pandas.py",
        "class DataFrame:\n    def drop_duplicates(self, key): return self\n    def merge(self, *a, **k): return self\n",
    );
    let path = ws.write(
        "case.py",
        "import pandas as pd\ndef case(a: pd.DataFrame, b: pd.DataFrame):\n    r = b.drop_duplicates('k')\n    a.merge(r, on='k', how='left')\n",
    );
    with_facts(&offline_db(ws.path()), &path, |facts, source| {
        let unproven = unproven_join_lines(facts, source, ObjectLibrary::Pandas);
        assert_eq!(unproven, BTreeSet::from([4]));
    });
}

// --- NumPy facts -------------------------------------------------------------------------------

/// Evaluates the last expression statement after the given setup lines.
fn facts_of(setup: &str, expr: &str) -> ArrayFacts {
    let source = format!(
        "from typing import Any\nimport numpy as np\nfrom numpy.typing import NDArray\n{setup}\n{expr}\n"
    );
    with_source(&source, |facts, _| {
        let last = facts.parsed().syntax().body.last().expect("expression");
        array_facts(facts, &last.as_expr_stmt().expect("expression").value)
    })
}

#[test]
fn numpy_constructor_and_operator_facts() {
    for (setup, expr, dtype, ndim) in [
        ("", "np.zeros(3)", ArrayDtype::RealFloat, 1),
        (
            "",
            "np.ones((2, 3), dtype=np.float32)",
            ArrayDtype::RealFloat,
            2,
        ),
        (
            "",
            "np.empty([2, 3], dtype='float16')",
            ArrayDtype::RealFloat,
            2,
        ),
        ("", "np.full(3, 1.5)", ArrayDtype::RealFloat, 1),
        ("", "np.full((3, 1), 2)", ArrayDtype::Int, 2),
        ("", "np.eye(3, dtype=int)", ArrayDtype::Int, 2),
        ("", "np.identity(3, dtype=complex)", ArrayDtype::Complex, 2),
        ("", "np.array([1.0, 2.0])", ArrayDtype::RealFloat, 1),
        ("", "np.array([[1, 2], [3, 4]])", ArrayDtype::Int, 2),
        ("", "np.asarray([True, False])", ArrayDtype::Bool, 1),
        ("a = np.ones((2, 3))", "a.T", ArrayDtype::RealFloat, 2),
        ("a = np.ones((2, 3))", "a[0]", ArrayDtype::RealFloat, 1),
        ("a = np.ones(3)", "a[:, None]", ArrayDtype::RealFloat, 2),
        ("a = np.ones(3)", "a > 0.5", ArrayDtype::Bool, 1),
        ("a = np.ones(3)", "a * 2 - 1", ArrayDtype::RealFloat, 1),
        (
            "a = np.ones(3, dtype=int)",
            "a / 2",
            ArrayDtype::RealFloat,
            1,
        ),
        (
            "a = np.ones(3, dtype=int)",
            "np.sqrt(a)",
            ArrayDtype::RealFloat,
            1,
        ),
        ("a = np.ones((2, 3))", "a @ a.T", ArrayDtype::RealFloat, 2),
        (
            "a = np.ones((2, 3))",
            "np.diag(a)",
            ArrayDtype::RealFloat,
            1,
        ),
    ] {
        let facts = facts_of(setup, expr);
        assert_eq!(
            (facts.kind, facts.dtype, facts.ndim, facts.pure),
            (ValueKind::Array, dtype, Some(ndim), true),
            "{setup}; {expr}: {facts:?}"
        );
    }
    let scalar = facts_of("a = np.ones((2, 3))", "a[0, 1]");
    assert_eq!(
        (scalar.kind, scalar.dtype),
        (ValueKind::Scalar, ArrayDtype::RealFloat)
    );
    assert_eq!(
        facts_of("a = np.ones(3)", "np.mean(a)").kind,
        ValueKind::Scalar
    );
    assert_eq!(facts_of("", "[1.0, 2.0]").kind, ValueKind::Sequence);
}

#[test]
fn numpy_facts_reject_gradual_types_and_unknown_operations() {
    let parameters = r"
def case(any_: Any, unknown, bare: np.ndarray, anydtype: NDArray[Any], ints: NDArray[np.int64],
         flat: np.ndarray[tuple[int], np.dtype[np.float64]],
         grid: np.ndarray[tuple[int, int], np.dtype[np.float32]],
         loose: np.ndarray[tuple[Any, ...], np.dtype[np.float64]],
                  floats: NDArray[np.float64], matrix: np.matrix[tuple[int, int], np.dtype[np.float64]]):
    matrix
    (any_, unknown, bare, anydtype, ints, floats, loose, flat, grid)
    grid.shape = (6,)
";
    let source = format!(
        "from typing import Any\nimport numpy as np\nfrom numpy.typing import NDArray\n{parameters}"
    );
    with_source(&source, |facts, _| {
        let case = find_function(facts.parsed().syntax(), "case").expect("case");
        let check = |name: &str| array_facts(facts, find_name_loads(&case.body, name)[0]);
        for name in ["any_", "unknown", "bare", "anydtype", "matrix"] {
            let found = check(name);
            assert_eq!(found.dtype, ArrayDtype::Unknown, "{name}: {found:?}");
            assert!(
                !found.is_real_float_array(1) && !found.is_real_float_array(2),
                "{name}"
            );
        }
        assert_eq!(check("ints").dtype, ArrayDtype::Int);
        assert_eq!(
            (check("floats").dtype, check("floats").ndim),
            (ArrayDtype::RealFloat, None)
        );
        assert_eq!(
            (check("loose").dtype, check("loose").ndim),
            (ArrayDtype::RealFloat, None)
        );
        assert!(check("flat").is_real_float_array(1));
        // `grid` is reshaped in place, so its annotation no longer describes it.
        assert_eq!(check("grid").ndim, None);
    });

    for (setup, expr) in [
        ("n = input()", "np.ones(n)"),
        ("", "np.array([1.0, [2.0]])"),
        ("", "np.array([unknown, 1.0])"),
        ("", "np.array([1.0], ndmin=2)"),
        (
            "a = np.array([3], dtype=np.uint32)\nb = np.array([1], dtype=np.int64)",
            "b - np.sum(a)",
        ),
        (
            "a = np.array([3], dtype=np.uint64)\nb = np.array([1], dtype=np.int64)",
            "a - b",
        ),
        ("", "np.ones(3, like=other)"),
        ("a = np.ones(3)", "np.sum(a, axis=0)"),
        ("a = np.ones(3)", "np.exp(a, out=a)"),
        ("def np(): ...", "np.ones(3)"),
        (
            "class np:\n    ones = staticmethod(lambda n: n)",
            "np.ones(3)",
        ),
        ("a = np.ones(3)\na.shape = (3, 1)", "a"),
        ("a = np.ones(3)\na.resize((3, 1))", "a"),
        ("a = np.ones(3)\nif input():\n    a = 1", "a"),
    ] {
        let facts = facts_of(setup, expr);
        assert_eq!(facts.ndim, None, "{setup}; {expr}: {facts:?}");
    }
    let oversized = facts_of("", "np.array([10_000_000_000_000_000_000])");
    assert_eq!(oversized.dtype, ArrayDtype::Unknown);
    for (setup, expr) in [
        ("", "print(1)"),
        ("a = np.ones(3)", "a[print(1)]"),
        ("a = np.ones(3)", "np.exp(a, out=a)"),
        ("def f(): return 1.0", "f() + 1.0"),
        ("", "np.ones(3, dtype=input())"),
        ("a = np.ones((2, 3))\nb = np.ones((2, 4))", "a + b"),
        ("a = np.ones((2, 3))\nb = np.ones((2, 5))", "a @ b.T"),
        ("a = np.ones((2, 3))", "a @ np.ones(2)"),
        ("a = np.ones(3)", "a @ np.ones(2)"),
        ("rng = np.random.default_rng()", "np.array(rng.random(3))"),
        ("def make(): return np.ones(3)", "make() + 1"),
        ("", "np.full(3, float(input()))"),
    ] {
        assert!(!facts_of(setup, expr).pure, "{setup}; {expr} is not pure");
    }
}

fn right_product(setup: &str, matrix: &str, vector: &str) -> xpx::types::DiagonalRewriteEvidence {
    let source = format!("import numpy as np\n{setup}\n({matrix}, {vector})\n");
    with_source(&source, |facts, _| {
        let last = facts.parsed().syntax().body.last().expect("pair");
        let pair = last
            .as_expr_stmt()
            .expect("pair")
            .value
            .as_tuple_expr()
            .expect("pair");
        diagonal_product_evidence(facts, &pair.elts[0], &pair.elts[1], DiagonalSide::Right)
    })
}

#[test]
fn diagonal_rewrite_requires_matching_lengths() {
    let safe = right_product("a = np.eye(6)\nv = np.ones(6)", "a", "v**2");
    assert!(safe.is_value_preserving(), "{safe:?}");
    let named = right_product("n = 4\na = np.zeros((2, n))\nv = np.full(n, 0.5)", "a", "v");
    assert!(named.is_value_preserving(), "{named:?}");

    // [[1.], [2.]] @ np.diag([1., 1.]) raises, but [[1.], [2.]] * [1., 1.] broadcasts to (2, 2).
    let mismatch = right_product("a = np.ones((2, 1))\nv = np.ones(2)", "a", "v");
    assert!(mismatch.operands_match);
    assert_eq!(mismatch.shape, ShapeCompatibility::Incompatible);
    assert!(!mismatch.is_value_preserving());
}

#[test]
fn diagonal_rewrite_requires_finite_signless_values() {
    for (setup, matrix, vector, reason) in [
        (
            "v = np.ones(2)",
            "np.array([[np.inf, 1.0]])",
            "v",
            "infinite element",
        ),
        (
            "v = np.ones(2)",
            "np.full((2, 2), np.nan)",
            "v",
            "NaN element",
        ),
        (
            "v = np.ones(2)",
            "np.full((2, 2), 1e300)",
            "v",
            "outside float16",
        ),
        (
            "v = np.ones(2)",
            "np.array([[-0.0, 1.0]])",
            "v",
            "negative zero",
        ),
        (
            "v = np.ones(2)",
            "np.zeros((2, 2)) * -1.0",
            "v",
            "negative zero by product",
        ),
        ("v = np.ones(2)", "np.empty((2, 2))", "v", "uninitialized"),
        (
            "v = np.ones(2)\nv[0] = np.inf",
            "np.ones((2, 2))",
            "v",
            "element write",
        ),
        (
            "v = np.ones(2)\nw = v[:]\nw[0] = np.inf",
            "np.ones((2, 2))",
            "v",
            "write through a view",
        ),
        (
            "v = np.ones(2)\nnp.divide(v, 0, out=v)",
            "np.ones((2, 2))",
            "v",
            "out argument",
        ),
        (
            "v = np.ones(2)\nfill(v)",
            "np.ones((2, 2))",
            "v",
            "unknown call",
        ),
        (
            "v = np.zeros(2)\nnp.log(v, v)",
            "np.ones((2, 2))",
            "v",
            "positional out",
        ),
        (
            "v = np.ones(2)\nnp.dot(m, n, v)",
            "np.ones((2, 2))",
            "v",
            "third positional out",
        ),
        (
            "v = w = np.ones(2)\nw[0] = np.inf",
            "np.ones((2, 2))",
            "v",
            "second name",
        ),
        (
            "v = np.ones(2)\nw = v.conj()\nw[0] = np.inf",
            "np.ones((2, 2))",
            "v",
            "real conj",
        ),
        (
            "v = np.ones(2)\nw = np.array(v, copy=False)\nw[0] = np.inf",
            "np.ones((2, 2))",
            "v",
            "uncopied",
        ),
        (
            "m = np.eye(2)\nv = np.diag(m)\nm[0, 0] = np.inf",
            "np.ones((2, 2))",
            "v",
            "diagonal view",
        ),
        (
            "v = np.ones(2)\nw = np.array(v, **options)\nw[0] = np.inf",
            "np.ones((2, 2))",
            "v",
            "hidden copy=False",
        ),
        (
            "v = np.ones(2)",
            "np.full((2, 2), 0.7, dtype=np.float32) - 0.7",
            "v",
            "rounding",
        ),
        ("v = np.ones(2)", "np.ones((2, 2)) / 0.0", "v", "division"),
        (
            "n = int(input())\nv = np.ones(n)",
            "np.ones((2, 2))",
            "v",
            "unknown length",
        ),
    ] {
        let evidence = right_product(setup, matrix, vector);
        assert!(!evidence.is_value_preserving(), "{reason}: {evidence:?}");
    }
}

#[test]
fn diagonal_rewrite_rejects_other_dtypes_and_ranks() {
    for (setup, matrix, vector) in [
        ("v = np.ones(2)", "np.ones((2, 2), dtype=int)", "v"),
        ("v = np.ones(2, dtype=bool)", "np.ones((2, 2))", "v"),
        ("v = np.ones(2, dtype=complex)", "np.ones((2, 2))", "v"),
        ("v = np.ones((2, 2))", "np.ones((2, 2))", "v"),
        ("v = np.ones(2)", "np.ones(2)", "v"),
        ("v = [1.0, 1.0]", "np.ones((2, 2))", "v"),
    ] {
        let evidence = right_product(setup, matrix, vector);
        assert!(!evidence.operands_match, "{setup}; {matrix}: {evidence:?}");
    }
}

/// Every call visits its argument twice and every mask reuses the previous one twice, so without a
/// memo and a step budget these walks take millions of steps.
#[test]
fn shared_operands_do_not_multiply_the_work() {
    use std::fmt::Write as _;
    let nested = format!("{}np.ones(3){}", "np.abs(".repeat(22), ")".repeat(22));
    let mut masks = String::from("r = b.drop_duplicates('k')\nm0 = r['v'] > 0\n");
    for index in 0..14 {
        writeln!(masks, "m{} = m{index} & m{index}", index + 1).expect("write");
    }
    masks.push_str("a.merge(r[m14], on='k', how='left')");
    let start = std::time::Instant::now();
    let facts = facts_of("", &nested);
    assert_eq!((facts.dtype, facts.ndim), (ArrayDtype::RealFloat, Some(1)));
    assert!(
        !join_is_proven(ObjectLibrary::Pandas, &masks),
        "the step budget ends the proof"
    );
    assert!(start.elapsed() < std::time::Duration::from_secs(20));
}

#[test]
fn matmul_diagonal_fixture_matches_markers_with_safe_evidence() {
    if let Some(path) = curated_sample("numpy/reductions-and-linalg.py") {
        assert_matmul_fixture(&offline_db(path.parent().expect("parent")), &path);
    }
}

fn assert_matmul_fixture(db: &XpxDb, path: &Path) {
    with_facts(db, path, |facts, source| {
        let case = find_function(facts.parsed().syntax(), "matmul_diagonal").expect("case");
        let returned = case
            .body
            .last()
            .expect("return")
            .as_return_stmt()
            .expect("return");
        let products = returned
            .value
            .as_deref()
            .expect("value")
            .as_tuple_expr()
            .expect("tuple");
        let marked = marked_lines(source, "matmul-diagonal");
        let mut checked = 0;
        for element in &products.elts {
            let Some(product) = element.as_bin_op_expr() else {
                continue;
            };
            let diag = |side: &'_ ast::Expr| {
                side.as_call_expr().is_some_and(|call| {
                    call.func
                        .as_attribute_expr()
                        .is_some_and(|attr| attr.attr.as_str() == "diag")
                })
            };
            let (matrix, call, side) = if diag(&product.right) {
                (&product.left, &product.right, DiagonalSide::Right)
            } else {
                (&product.right, &product.left, DiagonalSide::Left)
            };
            let vector = &call.as_call_expr().expect("np.diag").arguments.args[0];
            let evidence = diagonal_product_evidence(facts, matrix, vector, side);
            let line = line_of(source, element);
            assert_eq!(
                evidence.operands_match,
                marked.contains(&line),
                "line {line}: {evidence:?}"
            );
            assert_eq!(
                evidence.is_value_preserving(),
                marked.contains(&line),
                "line {line}"
            );
            checked += 1;
        }
        assert_eq!(checked, 4);
    });
}

// --- Import effects ----------------------------------------------------------------------------

fn effects_of(files: &[(&str, &str)]) -> ImportedSideEffects {
    let ws = TempWorkspace::new("effects");
    let paths: Vec<PathBuf> = files
        .iter()
        .map(|(name, text)| ws.write(name, text))
        .collect();
    let db = offline_db(ws.path());
    let loaded = db.load_target_file(&paths[0], false).expect("parse");
    collect_imported_side_effects(&db, loaded.program_file).clone()
}

#[test]
fn plotting_backend_distinguishes_plotly_from_other_values() {
    use PandasPlottingBackend::{Other, Plotly, Unknown, Unset};
    let head = "import pandas as pd\n";
    for (body, expected) in [
        ("", Unset),
        ("pd.options.plotting.backend = 'plotly'", Plotly),
        ("pd.options.plotting.backend = 'matplotlib'", Other),
        ("pd.options.plotting.backend = choose()", Unknown),
        ("pd.set_option('plotting.backend', 'plotly')", Plotly),
        ("pd.set_option('plotting.backend', 'hvplot')", Other),
        ("pd.set_option('plotting.backend', name)", Unknown),
        (
            "pd.set_option('display.width', 80, 'plotting.backend', 'plotly')",
            Plotly,
        ),
        ("pd.set_option({'plotting.backend': 'plotly'})", Plotly),
        ("pd.set_option('Plotting.Back', 'plotly')", Plotly),
        ("pd.set_option('display.width', 80)", Unset),
        ("pd.set_option(name, 'plotly')", Unknown),
        ("pd.set_option(*pair)", Unknown),
        // Patterns that pandas reads as regular expressions, and names that are not literals.
        ("pd.set_option('plotting.*backend', 'plotly')", Unknown),
        (
            "pd.options.plotting.backend = 'plotly'\npd.reset_option('^plotting')",
            Unknown,
        ),
        (
            "pd.options.plotting.backend = 'plotly'\npd.reset_option(name)",
            Unknown,
        ),
        (
            "class Setup:\n    pd.options.plotting.backend = 'plotly'",
            Plotly,
        ),
        (
            "options = pd.options if flag else fake\noptions.plotting.backend = 'plotly'",
            Unknown,
        ),
        (
            "pd.options.plotting.backend = 'plotly'\nflag and pd.set_option('plotting.backend', 'matplotlib')",
            Unknown,
        ),
        (
            "pd.options.plotting.backend = 'matplotlib'\npd.options.plotting.backend += name",
            Unknown,
        ),
        ("_ = pd.set_option('plotting.backend', 'plotly')", Plotly),
        // The last write wins.
        (
            "pd.options.plotting.backend = 'plotly'\npd.options.plotting.backend = 'matplotlib'",
            Other,
        ),
        (
            "pd.options.plotting.backend = 'plotly'\npd.reset_option('plotting.backend')",
            Other,
        ),
        (
            "pd.options.plotting.backend = 'matplotlib'\npd.set_option('plotting.backend', 'plotly')",
            Plotly,
        ),
        // Conditional writes that disagree.
        (
            "if flag:\n    pd.options.plotting.backend = 'plotly'",
            Unknown,
        ),
        (
            "pd.options.plotting.backend = 'plotly'\nif flag:\n    pd.options.plotting.backend = 'plotly'",
            Plotly,
        ),
        (
            "options = pd.options\noptions.plotting.backend = 'plotly'",
            Plotly,
        ),
        ("pd = make()\npd.options.plotting.backend = 'plotly'", Unset),
        ("plotting = pd.plotting\nplotting.backend = 'plotly'", Unset),
    ] {
        let effects = effects_of(&[("main.py", &format!("{head}{body}\n"))]);
        assert_eq!(effects.pandas_plotting_backend, expected, "{body}");
    }
    let conditional_first = effects_of(&[
        ("main.py", "if flag:\n    import look\nimport look\n"),
        (
            "look.py",
            "import pandas as pd\npd.options.plotting.backend = 'plotly'\n",
        ),
    ]);
    assert_eq!(conditional_first.pandas_plotting_backend, Plotly);
    // The imported write runs first, and the importer overwrites it.
    let overwritten = effects_of(&[
        (
            "main.py",
            "import pandas as pd\nimport look\npd.options.plotting.backend = 'matplotlib'\n",
        ),
        (
            "look.py",
            "from pandas import options\noptions.plotting.backend = 'plotly'\n",
        ),
    ]);
    assert_eq!(overwritten.pandas_plotting_backend, Other);
}

#[test]
fn conditional_and_rebound_template_aliases_are_not_definite() {
    use EffectCertainty::{Definite, Maybe, NotSet};
    let set = "pio.templates.default = 'simple_white'";
    for (body, expected) in [
        (format!("import plotly.io as pio\n{set}"), Definite),
        (
            format!("import plotly.io as pio\nif flag:\n    {set}"),
            Maybe,
        ),
        (
            format!("import plotly.io as pio\nif flag:\n    pass\nelse:\n    {set}"),
            Maybe,
        ),
        (
            format!("import plotly.io as pio\nfor _ in x:\n    {set}"),
            Maybe,
        ),
        (
            format!("import plotly.io as pio\nwith guard():\n    {set}"),
            Maybe,
        ),
        (
            format!("import plotly.io as pio\ntry:\n    {set}\nexcept Exception:\n    pass"),
            Maybe,
        ),
        (
            format!("import plotly.io as pio\ntry:\n    {set}\nfinally:\n    pass"),
            Definite,
        ),
        (
            format!("import plotly.io as pio\nmatch x:\n    case 1:\n        {set}"),
            Maybe,
        ),
        // Branches that never run at import time.
        (
            format!("import plotly.io as pio\nif TYPE_CHECKING:\n    {set}"),
            NotSet,
        ),
        (
            format!("import plotly.io as pio\nif not TYPE_CHECKING:\n    {set}"),
            Definite,
        ),
        (
            format!("import plotly.io as pio\nif False:\n    {set}"),
            NotSet,
        ),
        (
            format!("import plotly.io as pio\ndef setup():\n    {set}"),
            NotSet,
        ),
        // Aliases that hold something else by the time of the write.
        (
            format!("import plotly.io as pio\npio = Fake()\n{set}"),
            NotSet,
        ),
        (
            format!("import plotly.io as pio\nimport json as pio\n{set}"),
            NotSet,
        ),
        (
            format!("import plotly.io as pio\ndef pio(): ...\n{set}"),
            NotSet,
        ),
        (format!("import plotly.io as pio\ndel pio\n{set}"), NotSet),
        (
            format!("import plotly.io as pio\nprint(pio := Fake())\n{set}"),
            NotSet,
        ),
        (
            format!("import plotly.io as pio\nif flag:\n    pio = Fake()\n{set}"),
            Maybe,
        ),
        (
            format!(
                "try:\n    import plotly.io as pio\nexcept ImportError:\n    pio = None\n{set}"
            ),
            Maybe,
        ),
        (
            format!("import plotly.io as pio\nfrom look import *\n{set}"),
            Maybe,
        ),
        (
            format!(
                "import plotly.io as pio\ntry:\n    work()\nexcept Exception as pio:\n    {set}"
            ),
            NotSet,
        ),
        (
            format!("import plotly.io as pio\nnames = [pio for pio in rows]\n{set}"),
            Definite,
        ),
        (
            "import plotly.io as pio\npio.templates.default += '+x'".to_string(),
            Definite,
        ),
        // Aliases that still hold the module.
        (format!("import plotly\npio = plotly.io\n{set}"), Definite),
        (
            "from plotly.io import templates as t\nt.default = 'x'".to_string(),
            Definite,
        ),
    ] {
        let effects = effects_of(&[("main.py", &format!("{body}\n"))]);
        assert_eq!(effects.plotly_global_template, expected, "{body}");
    }
    let shadowed = effects_of(&[
        (
            "main.py",
            "import plotly.io as pio\npio.templates.default = 'x'\n",
        ),
        ("plotly/__init__.py", ""),
        ("plotly/io.py", "class templates: ...\n"),
    ]);
    assert_eq!(shadowed.plotly_global_template, NotSet);
}

#[test]
fn reexported_library_modules_are_followed() {
    use EffectCertainty::{Definite, NotSet};
    let common = "import plotly.io as pio\nclass Env: ...\nenv = Env()\n";
    for (body, expected) in [
        (
            "from common import pio\npio.templates.default = 'x'",
            Definite,
        ),
        (
            "import common\ncommon.pio.templates.default = 'x'",
            Definite,
        ),
        (
            "from common import *\npio.templates.default = 'x'",
            Definite,
        ),
        (
            "from common import pio\nt = pio.templates\nt.default = 'x'",
            Definite,
        ),
        // Another object with the same attributes, such as a Jinja environment.
        (
            "from common import env\nenv.templates.default = 'x'",
            NotSet,
        ),
    ] {
        let effects = effects_of(&[("main.py", &format!("{body}\n")), ("common.py", common)]);
        assert_eq!(effects.plotly_global_template, expected, "{body}");
    }
}

#[test]
fn import_replay_handles_cycles_guards_and_conditional_imports() {
    use EffectCertainty::{Definite, Maybe, NotSet};
    let look = "import plotly.io as pio\npio.templates.default = 'simple_white'\n";
    let conditional = effects_of(&[
        ("main.py", "if flag:\n    import look\n"),
        ("look.py", look),
    ]);
    assert_eq!(conditional.plotly_global_template, Maybe);
    let later = effects_of(&[
        ("main.py", "if flag:\n    import look\nimport look\n"),
        ("look.py", look),
    ]);
    assert_eq!(later.plotly_global_template, Definite);

    // `if __name__ == "__main__":` does not run in an imported module.
    let demo =
        "import plotly.io as pio\nif __name__ == '__main__':\n    pio.templates.default = 'x'\n";
    let imported = effects_of(&[("main.py", "import demo\n"), ("demo.py", demo)]);
    assert_eq!(imported.plotly_global_template, NotSet);
    assert_eq!(
        effects_of(&[("demo.py", demo)]).plotly_global_template,
        Maybe
    );

    // Every member of a cycle sees the complete result, in whichever order they are asked.
    let ws = TempWorkspace::new("cycle");
    let a = ws.write("a.py", "import b\n");
    let b = ws.write("b.py", "import a\nimport look\n");
    ws.write("look.py", look);
    let db = offline_db(ws.path());
    for path in [&a, &b, &a] {
        let loaded = db.load_target_file(path, false).expect("parse");
        let effects = collect_imported_side_effects(&db, loaded.program_file);
        assert_eq!(effects.plotly_global_template, Definite);
        assert_eq!(effects.visited_modules, ["a", "b", "look"]);
        assert_eq!(effects.status, ImportWalkStatus::Complete);
    }
}

#[test]
fn import_effects_are_cached_per_file_and_follow_source_overrides() {
    let ws = TempWorkspace::new("effects_cache");
    let main = ws.write("main.py", "import look\n");
    let look = ws.write("look.py", "x = 1\n");
    let mut db = offline_db(ws.path());
    {
        let loaded = db.load_target_file(&main, false).expect("parse");
        let first = collect_imported_side_effects(&db, loaded.program_file);
        let second = collect_imported_side_effects(&db, loaded.program_file);
        assert!(
            std::ptr::eq(first, second),
            "the second call reuses the cached result"
        );
        assert_eq!(first.plotly_global_template, EffectCertainty::NotSet);
    }
    let look_file = db.open_target_file(&look).expect("open");
    let source = "import plotly.io as pio\npio.templates.default = 'x'\n".to_string();
    db.stage_source_override(look_file, source).expect("stage");
    let loaded = db.load_target_file(&main, false).expect("parse");
    let updated = collect_imported_side_effects(&db, loaded.program_file);
    assert_eq!(updated.plotly_global_template, EffectCertainty::Definite);
}

#[test]
fn pandas_backend_fixture_selects_plotly() {
    let Some(path) = curated_sample("plotly/pandas_backend.py") else {
        return;
    };
    let db = offline_db(path.parent().expect("parent"));
    let loaded = db.load_target_file(&path, false).expect("parse");
    let effects = collect_imported_side_effects(&db, loaded.program_file);
    assert!(effects.pandas_plotting_backend.is_plotly());
}

// --- Receiver identity and caller propagation --------------------------------------------------

#[test]
fn prior_method_call_requires_the_same_receiver_definition() {
    let source = r"
def same(make, data):
    model = make()
    model.fit(data)
    model.predict()

def nested_scope(make, data):
    model = make()
    model.fit(data)
    def inner(model):
        model.predict()
    return inner

def rebound_in_loop(make, data):
    model = make()
    model.fit(data)
    for _ in data:
        model.predict()
        model = make()

def deleted(make, data):
    model = make()
    model.fit(data)
    del model
    model = make()
    model.predict()

def maybe_fitted(make, data, flag):
    model = make()
    if flag:
        model.fit(data)
    model.predict()

def refit_in_argument(make, data):
    model = make()
    model.fit(model.fit(data))
    model.predict()

def rebound_between(make, data):
    model = make()
    for x in data:
        model.fit(data)
        if x:
            model = make()
        model.predict()

def predict_inside_fit(make, data):
    model = make()
    model.fit(model.predict())

def parameter(model, data):
    model.fit(data)
    model.predict()
";
    with_source(source, |facts, _| {
        let mut results = BTreeMap::new();
        for stmt in &facts.parsed().syntax().body {
            let function = stmt.as_function_def_stmt().expect("function");
            let predict = find_method_calls(&function.body, "predict")[0];
            // Phase 2B passes the block that holds the call.
            let suite = match &function.body[..] {
                [_, ast::Stmt::For(block)] => &block.body,
                body => body,
            };
            let matched = has_prior_method_call(
                facts.provider(),
                suite,
                receiver_of(predict),
                "fit",
                predict.range(),
                |_| true,
            );
            results.insert(function.name.as_str(), matched);
        }
        let matched: Vec<&str> = results
            .iter()
            .filter(|(_, hit)| **hit)
            .map(|(name, _)| *name)
            .collect();
        assert_eq!(matched, ["parameter", "same"], "{results:?}");
    });
}

#[test]
fn caller_propagation_shares_one_index_across_many_functions() {
    use std::fmt::Write as _;
    let mut source = String::from("import plotly.express as px\nclass Drawing: ...\n");
    for index in 0..60 {
        writeln!(
            source,
            "def draw_{index}(fig):\n    return fig.update_xaxes()"
        )
        .expect("write");
        let value = if index % 2 == 0 {
            "px.bar()"
        } else {
            "Drawing()"
        };
        writeln!(source, "draw_{index}({value})").expect("write");
    }
    with_source(&source, |facts, _| {
        for index in 0..60 {
            let name = format!("draw_{index}");
            let function = find_function(facts.parsed().syntax(), &name).expect("function");
            let receiver = find_name_loads(&function.body, "fig")[0];
            let evidence = expr_matches_probe_with_caller_propagation(
                facts,
                Some(function),
                receiver,
                ProbeId::PlotlyFigure,
            );
            assert_eq!(evidence.matched, index % 2 == 0, "{name}: {evidence:?}");
            let callers = prove_parameter_via_callers(
                facts,
                function,
                receiver.as_name_expr().expect("name"),
                |_| true,
            );
            assert_eq!((callers.proven, callers.caller_count), (true, 1));
        }
    });
}

// --- Stubs -------------------------------------------------------------------------------------

const STUB_PROBES: &str = r#"
import numpy as np
import pandas as pd
import plotly.express as px
import plotly.graph_objects as go
import polars as pl

def case(path):
    lf = pl.scan_parquet(path)
    df = pl.read_csv(path)
    frame = pd.read_parquet(path)
    lazy(lf.filter(pl.col("x") > 1).select("x").with_columns(y=1).sort("x").head(3))
    lazy(lf.group_by("x").agg(pl.col("y").sum()))
    lazy(lf.unique(subset="x").join(lf, on="x").drop("y").rename({"x": "z"}).lazy())
    lazy(pl.concat([lf, lf]))
    lazy(df.lazy())
    eager(lf.collect())
    eager(df.group_by("x").agg(pl.col("y").sum()))
    eager(df.unique(subset="x").with_columns(y=1).head().sort("x"))
    eager(pl.concat([df, df]))
    eager(pl.collect_all([lf])[0])
    pandas(frame.merge(frame, on="k").head().copy().assign(v=1).explode("v"))
    pandas(pd.read_csv(path))
    pandas(pd.read_csv(path, chunksize=500))
    pandas(frame.groupby("k").sum())
    pandas(pd.concat([frame, frame]))
    figure(px.scatter(frame).update_layout(title="t").update_xaxes(showgrid=False))
    figure(px.histogram(frame).add_hline(y=1).for_each_trace(print))
    figure(go.Figure(go.Bar(x=[1], y=[2])).add_trace(go.Heatmap(z=[[1]])))
    widget(go.FigureWidget())
    f64(np.ones((2, 3)))
    f64(np.eye(3))
    f64(np.zeros(3, dtype=np.float64))
    f64(np.asarray([1], dtype=np.float64))
    f32(np.ones(3, dtype=np.float32))
"#;

fn stub_probe_results(db: &XpxDb, path: &Path) -> Vec<(String, bool)> {
    with_facts(db, path, |facts, source| {
        let case = find_function(facts.parsed().syntax(), "case").expect("case");
        [
            ("lazy", ProbeId::PolarsLazyFrame),
            ("eager", ProbeId::PolarsDataFrame),
            ("pandas", ProbeId::PandasDataFrame),
            ("figure", ProbeId::PlotlyFigure),
            ("widget", ProbeId::PlotlyFigureWidget),
            ("f64", ProbeId::NumpyNdarrayFloat64),
            ("f32", ProbeId::NumpyNdarrayFloat32),
        ]
        .into_iter()
        .flat_map(|(callee, probe)| {
            find_named_calls(&case.body, callee)
                .into_iter()
                .map(move |call| {
                    let argument = &call.as_call_expr().expect("call").arguments.args[0];
                    let evidence = facts.provider().matches_probe(argument, probe);
                    (source[argument.range()].to_string(), evidence.matched)
                })
        })
        .collect()
    })
}

#[test]
fn fallback_stubs_cover_the_vertical_slices() {
    let ws = TempWorkspace::new("stub_coverage");
    let path = ws.write("probes.py", STUB_PROBES);
    let results = stub_probe_results(&offline_db(ws.path()), &path);
    assert_eq!(results.len(), 24);
    for (expression, matched) in results {
        // With `chunksize`, the result is a reader.
        assert_eq!(matched, !expression.contains("chunksize"), "{expression}");
    }
}

/// Every bundled stub on disk is embedded, so none can be added without being mounted.
#[test]
fn every_stub_file_is_embedded() {
    fn collect(dir: &Path, root: &Path, found: &mut BTreeSet<String>) {
        for entry in fs::read_dir(dir).expect("read stubs") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                collect(&path, root, found);
            } else {
                let relative = path.strip_prefix(root).expect("below root");
                found.insert(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("stubs");
    let mut on_disk = BTreeSet::new();
    collect(&root, &root, &mut on_disk);
    on_disk.remove(xpx::types::PROBES_FILE_NAME);
    let embedded: BTreeSet<String> = xpx::types::BUNDLED_STUBS
        .iter()
        .map(|stub| stub.rel_path.to_string())
        .collect();
    assert_eq!(on_disk, embedded);
}

/// Real packages must give the same helper results with and without the bundled stubs, and the
/// same join and array proofs as the offline stubs.
#[test]
fn real_venv_helper_parity_when_configured() {
    let Ok(venv) = std::env::var("XPX_PHASE0_REAL_VENV") else {
        return;
    };
    let ws = TempWorkspace::new("phase2_real_venv");
    let path = ws.write("probes.py", STUB_PROBES);
    let database = |root: &Path, enable_bundled_stubs: bool| {
        XpxDb::new(&TyConfig {
            environment: EnvironmentMode::Explicit(PathBuf::from(&venv)),
            project_root: Some(root.to_path_buf()),
            src_roots: vec![root.to_path_buf()],
            enable_bundled_stubs,
            ..TyConfig::default()
        })
        .expect("init real venv db")
    };
    let bundled = database(ws.path(), true);
    let plain = database(ws.path(), false);
    let resets = ws.write("ambiguous_resets.py", AMBIGUOUS_RESETS);
    for db in [&bundled, &plain] {
        with_facts(db, &resets, assert_ambiguous_resets);
    }
    let with_stubs = stub_probe_results(&bundled, &path);
    let without_stubs = stub_probe_results(&plain, &path);
    for ((expression, matched), (_, plain_matched)) in with_stubs.iter().zip(&without_stubs) {
        // The real `FigureWidget` needs the optional `anywidget` package.
        if expression != "go.FigureWidget()" {
            assert_eq!(matched, plain_matched, "{expression}");
        }
        // With `chunksize`, the result is a reader.
        assert_eq!(*matched, !expression.contains("chunksize"), "{expression}");
    }

    if let Some(path) = curated_sample("numpy/reductions-and-linalg.py") {
        for enable_bundled_stubs in [true, false] {
            let db = database(path.parent().expect("parent"), enable_bundled_stubs);
            assert_matmul_fixture(&db, &path);
        }
    }
    for (sample, library, rule) in [
        (
            "pandas/key_guarantees.py",
            ObjectLibrary::Pandas,
            "merge-without-validate",
        ),
        (
            "polars/key_guarantees.py",
            ObjectLibrary::Polars,
            "polars-join-without-validate",
        ),
    ] {
        let Some(path) = curated_sample(sample) else {
            continue;
        };
        for enable_bundled_stubs in [true, false] {
            let db = database(path.parent().expect("parent"), enable_bundled_stubs);
            with_facts(&db, &path, |facts, source| {
                assert_eq!(
                    unproven_join_lines(facts, source, library),
                    marked_lines(source, rule),
                    "{sample} with bundled stubs: {enable_bundled_stubs}"
                );
            });
        }
    }
}
