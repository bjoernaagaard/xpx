use std::collections::hash_map::DefaultHasher;
use std::fmt::Write;
use std::hash::{Hash, Hasher};

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::whitespace::indentation;
use ruff_python_ast::{Expr, Stmt, StmtFunctionDef};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::FxHashSet;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/repeated-block",
    name: "repeated-block",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace three or more structurally identical statement groups that vary in one name part with a loop.",
};

const MESSAGE: &str = "This function repeats three or more structurally identical groups of at least two statements that differ in one name part. Replace them with one for loop over the varying part that builds each name from it and updates one dict with derived |= ....";

const MAX_GROUP_LEN: usize = 20;

const fn is_separator_byte(b: u8) -> bool {
    matches!(b, b'_' | b'-' | b'.' | b'/')
}

pub fn check<'a>(checker: &mut Checker<'a>, func: &'a StmtFunctionDef) {
    let Some((suite, found)) = find_in_suites(checker, &func.body) else {
        return;
    };
    let span = super::definition_range(
        checker,
        func.range(),
        &func.decorator_list,
        func.name.start(),
    );
    let fix = build_fix(checker, func, suite, &found);
    checker.report_full(&RULE, RULE.severity, span, MESSAGE, fix);
}

#[derive(Clone, Copy)]
enum Atom<'a> {
    Tag(u8),
    Fixed(&'a str),
    Ident(&'a str, TextRange),
    Str(&'a str, TextRange),
}

struct StmtSig<'a> {
    atoms: Vec<Atom<'a>>,
    shape_hash: u64,
    unsupported: bool,
}

struct RepeatedGroup<'a> {
    start: usize,
    group_len: usize,
    group_count: usize,
    parts: Vec<&'a str>,
    varying_positions: Vec<VaryingPos<'a>>,
}

struct VaryingPos<'a> {
    stmt_offset: usize,
    is_ident: bool,
    prefix: &'a str,
    suffix: &'a str,
    range: TextRange,
}

fn find_in_suites<'a>(
    checker: &Checker<'a>,
    body: &'a [Stmt],
) -> Option<(&'a [Stmt], RepeatedGroup<'a>)> {
    if body.len() >= 6
        && let Some(found) = find_repeated_group(checker, body)
    {
        return Some((body, found));
    }
    for stmt in body {
        let nested = match stmt {
            Stmt::If(s) => {
                if let Some(res) = find_in_suites(checker, &s.body) {
                    return Some(res);
                }
                for clause in &s.elif_else_clauses {
                    if let Some(res) = find_in_suites(checker, &clause.body) {
                        return Some(res);
                    }
                }
                continue;
            }
            Stmt::For(s) => [&s.body, &s.orelse],
            Stmt::While(s) => [&s.body, &s.orelse],
            Stmt::With(s) => {
                if let Some(res) = find_in_suites(checker, &s.body) {
                    return Some(res);
                }
                continue;
            }
            Stmt::Try(s) => {
                for suite in [&s.body, &s.orelse, &s.finalbody] {
                    if let Some(res) = find_in_suites(checker, suite) {
                        return Some(res);
                    }
                }
                for handler in &s.handlers {
                    let ruff_python_ast::ExceptHandler::ExceptHandler(h) = handler;
                    if let Some(res) = find_in_suites(checker, &h.body) {
                        return Some(res);
                    }
                }
                continue;
            }
            Stmt::Match(s) => {
                for case in &s.cases {
                    if let Some(res) = find_in_suites(checker, &case.body) {
                        return Some(res);
                    }
                }
                continue;
            }
            _ => continue,
        };
        for suite in nested {
            if let Some(res) = find_in_suites(checker, suite) {
                return Some(res);
            }
        }
    }
    None
}

fn find_repeated_group<'a>(checker: &Checker<'a>, suite: &'a [Stmt]) -> Option<RepeatedGroup<'a>> {
    let sigs: Vec<StmtSig<'a>> = suite.iter().map(|s| stmt_signature(checker, s)).collect();
    let n = sigs.len();
    let max_groups = compute_max_groups(&sigs);

    for start in 0..n {
        if sigs[start].unsupported {
            continue;
        }
        let max_s = ((n - start) / 3).min(MAX_GROUP_LEN);
        for group_len in (2..=max_s).rev() {
            let max_group_count = max_groups[start][group_len];
            if max_group_count < 3 {
                continue;
            }
            if let Some((group_count, parts, varying_positions)) = find_best_group_count(
                &sigs[start..start + max_group_count * group_len],
                group_len,
                max_group_count,
            ) {
                return Some(RepeatedGroup {
                    start,
                    group_len,
                    group_count,
                    parts,
                    varying_positions,
                });
            }
        }
    }
    None
}

fn compute_max_groups(sigs: &[StmtSig<'_>]) -> Vec<[usize; MAX_GROUP_LEN + 1]> {
    let n = sigs.len();
    let max_group_len = (n / 3).min(MAX_GROUP_LEN);
    let mut max_groups = vec![[1usize; MAX_GROUP_LEN + 1]; n];
    for group_len in 2..=max_group_len {
        let mut run = 0usize;
        for i in (0..n - group_len).rev() {
            if stmt_shape_eq(&sigs[i], &sigs[i + group_len]) {
                run += 1;
            } else {
                run = 0;
            }
            max_groups[i][group_len] = 1 + run / group_len;
        }
    }
    max_groups
}

fn stmt_shape_eq(sa: &StmtSig<'_>, sb: &StmtSig<'_>) -> bool {
    !sa.unsupported
        && !sb.unsupported
        && sa.shape_hash == sb.shape_hash
        && sa.atoms.len() == sb.atoms.len()
        && sa.atoms.iter().zip(&sb.atoms).all(|(x, y)| match (x, y) {
            (Atom::Tag(tx), Atom::Tag(ty)) => tx == ty,
            (Atom::Fixed(fx), Atom::Fixed(fy)) => fx == fy,
            (Atom::Ident(_, _), Atom::Ident(_, _)) | (Atom::Str(_, _), Atom::Str(_, _)) => true,
            _ => false,
        })
}

struct VaryingSlot {
    stmt_offset: usize,
    atom_index: usize,
    is_ident: bool,
    first_range: TextRange,
    splits: Vec<(usize, usize)>,
    breakpoints: Vec<usize>,
}

fn atom_text<'a>(
    window: &[StmtSig<'a>],
    group_len: usize,
    group: usize,
    stmt_offset: usize,
    atom_index: usize,
) -> Option<&'a str> {
    match window[group * group_len + stmt_offset].atoms[atom_index] {
        Atom::Ident(text, _) | Atom::Str(text, _) => Some(text),
        _ => None,
    }
}

const MAX_FILTER_SPLITS: usize = 32;
const MAX_OVERSIZED_COMPARE_BYTES: usize = 4096;

/// Enumerate all separator-bounded `(prefix_len, suffix_len)` pairs reachable by any prefix
/// `0..k` (`k >= 3`) on a varying slot. Returns `None` when the candidate count exceeds
/// `MAX_FILTER_SPLITS` so the caller falls back to the exact full scan without blowup.
fn possible_splits_for_triple(v0: &str, v1: &str, v2: &str) -> Option<Vec<(usize, usize)>> {
    if v0 == v1 || v0 == v2 || v1 == v2 {
        return Some(Vec::new());
    }
    let rp = common_prefix_len(v0, v1).min(common_prefix_len(v0, v2));
    let max_prefix = trim_prefix_to_separator(v0, rp);
    let rs_full = common_suffix_len(v0, v1).min(common_suffix_len(v0, v2));
    let min_len = v0.len().min(v1.len()).min(v2.len());

    let mut prefixes = Vec::new();
    prefixes.push(0);
    for (idx, &byte) in v0.as_bytes()[..max_prefix].iter().enumerate() {
        if is_separator_byte(byte) {
            prefixes.push(idx + 1);
            if prefixes.len() > MAX_FILTER_SPLITS {
                return None;
            }
        }
    }

    let mut out = Vec::new();
    for p in prefixes {
        let max_suffix_raw = rs_full.min(min_len - p);
        let tail = &v0.as_bytes()[p..];
        let min_start = tail.len().saturating_sub(max_suffix_raw);
        if p > 0 && min_len > p {
            out.push((p, 0));
            if out.len() > MAX_FILTER_SPLITS {
                return None;
            }
        }
        for (offset, &byte) in tail[min_start..].iter().enumerate() {
            if is_separator_byte(byte) {
                let s = tail.len() - (min_start + offset);
                if min_len > p + s {
                    out.push((p, s));
                    if out.len() > MAX_FILTER_SPLITS {
                        return None;
                    }
                }
            }
        }
    }
    Some(out)
}

fn eq_bytes_with_budget(a: &[u8], b: &[u8], budget: &mut usize) -> Option<bool> {
    debug_assert_eq!(
        a.len(),
        b.len(),
        "callers slice each candidate to the comparison key's byte length"
    );
    if a.is_empty() {
        return Some(true);
    }
    if *budget == 0 {
        return None;
    }
    *budget -= 1;
    if a[0] != b[0] {
        return Some(false);
    }
    if a.len() == 1 {
        return Some(true);
    }
    if *budget == 0 {
        return None;
    }
    *budget -= 1;
    if a[a.len() - 1] != b[b.len() - 1] {
        return Some(false);
    }
    let mid_a = &a[1..a.len() - 1];
    let mid_b = &b[1..b.len() - 1];
    if *budget < mid_a.len() {
        let probe = *budget;
        *budget = 0;
        return if mid_a[..probe] == mid_b[..probe] {
            None
        } else {
            Some(false)
        };
    }
    *budget -= mid_a.len();
    Some(mid_a == mid_b)
}

fn oversized_triple_matches_parts(
    b0: &str,
    b1: &str,
    b2: &str,
    k0: &str,
    k1: &str,
    k2: &str,
) -> bool {
    let Some(affix_len) = b0.len().checked_sub(k0.len()) else {
        return false;
    };
    if affix_len == 0
        || b1.len().checked_sub(k1.len()) != Some(affix_len)
        || b2.len().checked_sub(k2.len()) != Some(affix_len)
    {
        return false;
    }
    let rp = common_prefix_len(b0, b1).min(common_prefix_len(b0, b2));
    let max_prefix = trim_prefix_to_separator(b0, rp).min(affix_len);
    let rs_full = common_suffix_len(b0, b1).min(common_suffix_len(b0, b2));

    let min_p = affix_len.saturating_sub(rs_full);
    if min_p > max_prefix {
        return false;
    }

    // Check shortest parts first to fail fast on mismatched long strings.
    let mut pairs = [
        (b0.as_bytes(), k0.as_bytes()),
        (b1.as_bytes(), k1.as_bytes()),
        (b2.as_bytes(), k2.as_bytes()),
    ];
    pairs.sort_by_key(|&(_, k)| k.len());

    let mut budget = MAX_OVERSIZED_COMPARE_BYTES;
    let mut check_prefix = |p: usize| -> Option<bool> {
        let s = affix_len - p;
        if s > 0 && !is_separator_byte(b0.as_bytes()[b0.len() - s]) {
            return Some(false);
        }
        for &(b, k) in &pairs {
            match eq_bytes_with_budget(&b[p..p + k.len()], k, &mut budget) {
                Some(true) => {}
                other => return other,
            }
        }
        Some(true)
    };

    if min_p == 0 {
        match check_prefix(0) {
            Some(true) | None => return true,
            Some(false) => {}
        }
    }
    let start_idx = min_p.saturating_sub(1);
    for (offset, &byte) in b0.as_bytes()[start_idx..max_prefix].iter().enumerate() {
        if is_separator_byte(byte) {
            match check_prefix(start_idx + offset + 1) {
                Some(true) | None => return true,
                Some(false) => {}
            }
        }
    }
    false
}

fn oversized_slack_compatible(
    a_v0: &str,
    rp_a: usize,
    rs_a: usize,
    b_v0: &str,
    rp_b: usize,
    rs_b: usize,
) -> bool {
    let max_prefix_a = trim_prefix_to_separator(a_v0, rp_a);
    let max_prefix_b = trim_prefix_to_separator(b_v0, rp_b);
    let min_dp = (rp_a - max_prefix_a).max(rp_b - max_prefix_b);
    let max_dp = a_v0.as_bytes()[..rp_a]
        .iter()
        .rev()
        .zip(b_v0.as_bytes()[..rp_b].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    if min_dp > max_dp {
        return false;
    }
    let max_suffix_a = trim_suffix_to_separator(a_v0, rs_a);
    let max_suffix_b = trim_suffix_to_separator(b_v0, rs_b);
    let min_ds = (rs_a - max_suffix_a).max(rs_b - max_suffix_b);
    let max_ds = a_v0.as_bytes()[a_v0.len() - rs_a..]
        .iter()
        .zip(&b_v0.as_bytes()[b_v0.len() - rs_b..])
        .take_while(|(x, y)| x == y)
        .count();
    min_ds <= max_ds
}

fn oversized_pair_compatible(a: (&str, &str, &str), b: (&str, &str, &str)) -> bool {
    // Matching parts imply identical per-group length deltas regardless of prefix/suffix overlap.
    if a.1.len().checked_add(b.0.len()) != b.1.len().checked_add(a.0.len())
        || a.2.len().checked_add(b.0.len()) != b.2.len().checked_add(a.0.len())
    {
        return false;
    }
    let rp_a = common_prefix_len(a.0, a.1).min(common_prefix_len(a.0, a.2));
    let rs_a = common_suffix_len(a.0, a.1).min(common_suffix_len(a.0, a.2));
    let min_a = a.0.len().min(a.1.len()).min(a.2.len());
    let rp_b = common_prefix_len(b.0, b.1).min(common_prefix_len(b.0, b.2));
    let rs_b = common_suffix_len(b.0, b.1).min(common_suffix_len(b.0, b.2));
    let min_b = b.0.len().min(b.1.len()).min(b.2.len());

    // When common prefix and suffix overlap on a string, defer to the exact full scan.
    if rp_a + rs_a > min_a || rp_b + rs_b > min_b {
        return true;
    }
    // Every valid split leaves the differing cores byte-for-byte identical across slots.
    if a.0.as_bytes()[rp_a..a.0.len() - rs_a] != b.0.as_bytes()[rp_b..b.0.len() - rs_b]
        || a.1.as_bytes()[rp_a..a.1.len() - rs_a] != b.1.as_bytes()[rp_b..b.1.len() - rs_b]
        || a.2.as_bytes()[rp_a..a.2.len() - rs_a] != b.2.as_bytes()[rp_b..b.2.len() - rs_b]
    {
        return false;
    }
    oversized_slack_compatible(a.0, rp_a, rs_a, b.0, rp_b, rs_b)
}

struct SplitCandidate {
    ref_split: (usize, usize),
    other_splits: Vec<(usize, Vec<(usize, usize)>)>,
}

enum CandidateFilter {
    Tracked {
        ref_idx: usize,
        candidates: Vec<SplitCandidate>,
        oversized: Vec<usize>,
    },
    /// Every varying slot exceeded `MAX_FILTER_SPLITS` (2+ slots): apply differing-core and
    /// separator-slack bounds incrementally as `g` advances.
    AllOversized,
    /// Single varying slot: no cross-slot compatibility pruning needed.
    SingleSlot,
}

fn oversized_scans_compatible(
    a: &SlotScan<'_>,
    b: &SlotScan<'_>,
    window: &[StmtSig<'_>],
    group_len: usize,
    g: usize,
) -> bool {
    let (Some(vg_a), Some(vg_b)) = (
        atom_text(window, group_len, g, a.stmt_offset, a.atom_index),
        atom_text(window, group_len, g, b.stmt_offset, b.atom_index),
    ) else {
        return false;
    };
    if vg_a.len().checked_add(b.v0.len()) != vg_b.len().checked_add(a.v0.len()) {
        return false;
    }
    let (rp_a, rs_a, min_a) = (a.raw_prefix, a.full_raw_suffix, a.min_len);
    let (rp_b, rs_b, min_b) = (b.raw_prefix, b.full_raw_suffix, b.min_len);
    if rp_a + rs_a > min_a || rp_b + rs_b > min_b {
        return true;
    }
    if vg_a.as_bytes()[rp_a..vg_a.len() - rs_a] != vg_b.as_bytes()[rp_b..vg_b.len() - rs_b]
        || a.v0.as_bytes()[rp_a..a.v0.len() - rs_a] != b.v0.as_bytes()[rp_b..b.v0.len() - rs_b]
    {
        return false;
    }
    oversized_slack_compatible(a.v0, rp_a, rs_a, b.v0, rp_b, rs_b)
}

fn oversized_group_matches_part(scan: &SlotScan<'_>, vg: &str, k_g: &[u8], g: usize) -> bool {
    let Some(affix_len) = vg.len().checked_sub(k_g.len()) else {
        return false;
    };
    if affix_len == 0 || affix_len >= scan.min_len {
        return false;
    }
    let max_prefix = scan.splits[g].0.min(affix_len);
    let min_p = affix_len.saturating_sub(scan.full_raw_suffix);
    if min_p > max_prefix {
        return false;
    }
    let mut budget = MAX_OVERSIZED_COMPARE_BYTES;
    let mut check_prefix = |p: usize| -> Option<bool> {
        let s = affix_len - p;
        if s > 0 && !is_separator_byte(scan.v0.as_bytes()[scan.v0.len() - s]) {
            return Some(false);
        }
        eq_bytes_with_budget(&vg.as_bytes()[p..p + k_g.len()], k_g, &mut budget)
    };
    if min_p == 0 {
        match check_prefix(0) {
            Some(true) | None => return true,
            Some(false) => {}
        }
    }
    let start_idx = min_p.saturating_sub(1);
    for (offset, &byte) in scan.v0.as_bytes()[start_idx..max_prefix].iter().enumerate() {
        if is_separator_byte(byte) {
            match check_prefix(start_idx + offset + 1) {
                Some(true) | None => return true,
                Some(false) => {}
            }
        }
    }
    false
}

fn split_valid_at_group(scan: &SlotScan<'_>, vg: &str, p: usize, s: usize, g: usize) -> bool {
    p <= scan.splits[g].0 && s <= scan.full_raw_suffix.min(scan.min_len - p) && vg.len() > p + s
}

impl CandidateFilter {
    fn retain_for_group(
        &mut self,
        scans: &[SlotScan<'_>],
        window: &[StmtSig<'_>],
        group_len: usize,
        g: usize,
    ) -> bool {
        match self {
            Self::SingleSlot => true,
            Self::AllOversized => scans[1..]
                .iter()
                .all(|other| oversized_scans_compatible(&scans[0], other, window, group_len, g)),
            Self::Tracked {
                ref_idx,
                candidates,
                oversized,
            } => {
                let ref_scan = &scans[*ref_idx];
                if !oversized.iter().all(|&slot_idx| {
                    oversized_scans_compatible(ref_scan, &scans[slot_idx], window, group_len, g)
                }) {
                    return false;
                }
                let Some(ref_vg) = atom_text(
                    window,
                    group_len,
                    g,
                    ref_scan.stmt_offset,
                    ref_scan.atom_index,
                ) else {
                    return false;
                };
                candidates.retain_mut(|cand| {
                    let (p0, s0) = cand.ref_split;
                    if !split_valid_at_group(ref_scan, ref_vg, p0, s0, g) {
                        return false;
                    }
                    let k_g = &ref_vg.as_bytes()[p0..ref_vg.len() - s0];
                    for (slot_idx, slot_splits) in &mut cand.other_splits {
                        let scan = &scans[*slot_idx];
                        let Some(vg) =
                            atom_text(window, group_len, g, scan.stmt_offset, scan.atom_index)
                        else {
                            return false;
                        };
                        slot_splits.retain(|&(p, s)| {
                            split_valid_at_group(scan, vg, p, s, g)
                                && &vg.as_bytes()[p..vg.len() - s] == k_g
                        });
                        if slot_splits.is_empty() {
                            return false;
                        }
                    }
                    oversized.iter().all(|&slot_idx| {
                        let scan = &scans[slot_idx];
                        atom_text(window, group_len, g, scan.stmt_offset, scan.atom_index)
                            .is_some_and(|vg| oversized_group_matches_part(scan, vg, k_g, g))
                    })
                });
                !candidates.is_empty()
            }
        }
    }
}

fn build_candidate_filter(
    window: &[StmtSig<'_>],
    group_len: usize,
    raw_varying: &[(usize, usize, bool, TextRange)],
) -> Option<CandidateFilter> {
    let mut enumerable = Vec::new();
    let mut oversized = Vec::new();
    for (slot_idx, &(so, ai, _, _)) in raw_varying.iter().enumerate() {
        let (b0, b1, b2) = (
            atom_text(window, group_len, 0, so, ai)?,
            atom_text(window, group_len, 1, so, ai)?,
            atom_text(window, group_len, 2, so, ai)?,
        );
        match possible_splits_for_triple(b0, b1, b2) {
            Some(splits) if splits.is_empty() => return None,
            Some(splits) => enumerable.push((slot_idx, b0, b1, b2, splits)),
            None => oversized.push((slot_idx, b0, b1, b2)),
        }
    }
    let Some(((ref_idx, a0, a1, a2, first_splits), rest_enumerable)) = enumerable.split_first()
    else {
        let (_, b0, b1, b2) = *oversized.first()?;
        if oversized.len() == 1 {
            return Some(CandidateFilter::SingleSlot);
        }
        let ok = oversized[1..]
            .iter()
            .all(|&(_, c0, c1, c2)| oversized_pair_compatible((b0, b1, b2), (c0, c1, c2)));
        return ok.then_some(CandidateFilter::AllOversized);
    };
    if rest_enumerable.is_empty() && oversized.is_empty() {
        return Some(CandidateFilter::SingleSlot);
    }
    if !oversized
        .iter()
        .all(|&(_, b0, b1, b2)| oversized_pair_compatible((a0, a1, a2), (b0, b1, b2)))
    {
        return None;
    }

    let mut candidates = Vec::new();
    'cand: for &(p0, s0) in first_splits {
        let k0 = &a0[p0..a0.len() - s0];
        let k1 = &a1[p0..a1.len() - s0];
        let k2 = &a2[p0..a2.len() - s0];
        let mut other_splits = Vec::with_capacity(rest_enumerable.len());
        for &(slot_idx, b0, b1, b2, ref splits) in rest_enumerable {
            let matching: Vec<(usize, usize)> = splits
                .iter()
                .copied()
                .filter(|&(p, s)| {
                    &b0[p..b0.len() - s] == k0
                        && &b1[p..b1.len() - s] == k1
                        && &b2[p..b2.len() - s] == k2
                })
                .collect();
            if matching.is_empty() {
                continue 'cand;
            }
            other_splits.push((slot_idx, matching));
        }
        if !oversized
            .iter()
            .all(|&(_, b0, b1, b2)| oversized_triple_matches_parts(b0, b1, b2, k0, k1, k2))
        {
            continue 'cand;
        }
        candidates.push(SplitCandidate {
            ref_split: (p0, s0),
            other_splits,
        });
    }
    if candidates.is_empty() {
        return None;
    }
    Some(CandidateFilter::Tracked {
        ref_idx: *ref_idx,
        candidates,
        oversized: oversized.into_iter().map(|(idx, _, _, _)| idx).collect(),
    })
}

struct SlotScan<'a> {
    stmt_offset: usize,
    atom_index: usize,
    is_ident: bool,
    first_range: TextRange,
    v0: &'a str,
    distinct: FxHashSet<&'a str>,
    raw_prefix: usize,
    full_raw_suffix: usize,
    min_len: usize,
    splits: Vec<(usize, usize)>,
    breakpoints: Vec<usize>,
}

fn separator_prefix_blocks_all_groups(
    window: &[StmtSig<'_>],
    group_len: usize,
    cap: usize,
    stmt_offset: usize,
    atom_index: usize,
) -> bool {
    let (Some(v0), Some(v1), Some(v2)) = (
        atom_text(window, group_len, 0, stmt_offset, atom_index),
        atom_text(window, group_len, 1, stmt_offset, atom_index),
        atom_text(window, group_len, 2, stmt_offset, atom_index),
    ) else {
        return false;
    };
    if !v0.as_bytes().last().is_some_and(|&b| is_separator_byte(b))
        || !v1.starts_with(v0)
        || !v2.starts_with(v0)
    {
        return false;
    }
    let mut prev = v2;
    let mut max_len = v0.len().max(v1.len()).max(v2.len());
    let mut seen: Option<FxHashSet<&str>> = None;
    for g in 3..cap {
        let Some(vg) = atom_text(window, group_len, g, stmt_offset, atom_index) else {
            return false;
        };
        if !vg.starts_with(v0) {
            return false;
        }
        if let Some(set) = seen.as_mut() {
            if !set.insert(vg) {
                return true;
            }
            prev = vg;
            continue;
        }
        if vg.len() > max_len {
            max_len = vg.len();
            prev = vg;
            continue;
        }
        // Any repeated value caps the lockstep scan at `<= g`; every group in `1..g` already
        // starts with separator-terminated `v0`, so group 0 has an empty varying part for all k.
        if vg == v0 || vg == v1 || vg == v2 || vg == prev {
            return true;
        }
        if g >= 16 {
            let mut set = FxHashSet::default();
            for j in 0..=g {
                if let Some(vj) = atom_text(window, group_len, j, stmt_offset, atom_index)
                    && !set.insert(vj)
                {
                    return true;
                }
            }
            seen = Some(set);
        }
        prev = vg;
    }
    true
}

fn collect_varying_slots(
    window: &[StmtSig<'_>],
    group_len: usize,
    mut cap: usize,
) -> Option<(usize, Vec<VaryingSlot>)> {
    let mut raw_varying = Vec::new();
    let mut raw_constant = Vec::new();
    for stmt_offset in 0..group_len {
        for (atom_index, atom) in window[stmt_offset].atoms.iter().enumerate() {
            let (is_ident, v0, first_range) = match *atom {
                Atom::Ident(text, r) => (true, text, r),
                Atom::Str(text, r) => (false, text, r),
                _ => continue,
            };
            let v1 = atom_text(window, group_len, 1, stmt_offset, atom_index)?;
            if v0 == v1 {
                if atom_text(window, group_len, 2, stmt_offset, atom_index)? != v0 {
                    return None;
                }
                raw_constant.push((stmt_offset, atom_index, v0));
            } else {
                raw_varying.push((stmt_offset, atom_index, is_ident, first_range));
            }
        }
    }
    if raw_varying.is_empty() {
        return None;
    }
    let mut filter = build_candidate_filter(window, group_len, &raw_varying)?;
    // After the O(1) triple filter rejects trivial mismatches/duplicates, prune any window where
    // a separator-terminated first value remains a prefix of every group before the first repeat.
    if raw_varying.iter().any(|&(stmt_offset, atom_index, _, _)| {
        separator_prefix_blocks_all_groups(window, group_len, cap, stmt_offset, atom_index)
    }) {
        return None;
    }

    let initial_cap = cap.min(16);
    let mut scans = Vec::with_capacity(raw_varying.len());
    for (stmt_offset, atom_index, is_ident, first_range) in raw_varying {
        let v0 = atom_text(window, group_len, 0, stmt_offset, atom_index)?;
        let mut distinct = FxHashSet::default();
        distinct.insert(v0);
        let mut splits = Vec::with_capacity(initial_cap);
        splits.push((0, 0));
        scans.push(SlotScan {
            stmt_offset,
            atom_index,
            is_ident,
            first_range,
            v0,
            distinct,
            raw_prefix: v0.len(),
            full_raw_suffix: v0.len(),
            min_len: v0.len(),
            splits,
            breakpoints: Vec::new(),
        });
    }

    // Advance group-by-group across all constant and varying slots in lockstep so an early
    // duplicate or mismatched constant stops scanning before touching the remaining suffix.
    'groups: for g in 1..cap {
        if g >= 3 {
            for &(stmt_offset, atom_index, v0) in &raw_constant {
                if atom_text(window, group_len, g, stmt_offset, atom_index)? != v0 {
                    cap = g;
                    break 'groups;
                }
            }
        }
        for scan in &mut scans {
            let vg = atom_text(window, group_len, g, scan.stmt_offset, scan.atom_index)?;
            if !scan.distinct.insert(vg) {
                cap = g;
                break 'groups;
            }
            scan.raw_prefix = shrink_common_prefix_len(scan.v0, vg, scan.raw_prefix);
            scan.full_raw_suffix = shrink_common_suffix_len(scan.v0, vg, scan.full_raw_suffix);
            scan.min_len = scan.min_len.min(vg.len());
            let prefix_len = trim_prefix_to_separator(scan.v0, scan.raw_prefix);
            let raw_suffix = scan.full_raw_suffix.min(scan.min_len - prefix_len);
            let suffix_len = trim_suffix_to_separator(&scan.v0[prefix_len..], raw_suffix);
            if prefix_len == 0 && suffix_len == 0 {
                cap = g;
                break 'groups;
            }
            if g >= 2 && scan.splits[g - 1] != (prefix_len, suffix_len) {
                scan.breakpoints.push(g);
            }
            scan.splits.push((prefix_len, suffix_len));
        }
        if g >= 3 && !filter.retain_for_group(&scans, window, group_len, g) {
            cap = g;
            break 'groups;
        }
    }
    if cap < 3 {
        return None;
    }

    let varying_slots = scans
        .into_iter()
        .map(|s| VaryingSlot {
            stmt_offset: s.stmt_offset,
            atom_index: s.atom_index,
            is_ident: s.is_ident,
            first_range: s.first_range,
            splits: s.splits,
            breakpoints: s.breakpoints,
        })
        .collect();
    Some((cap, varying_slots))
}

fn find_best_group_count<'a>(
    window: &[StmtSig<'a>],
    group_len: usize,
    max_group_count: usize,
) -> Option<(usize, Vec<&'a str>, Vec<VaryingPos<'a>>)> {
    let (mut k, varying_slots) = collect_varying_slots(window, group_len, max_group_count)?;
    while k >= 3 {
        let mut failed_at = None;
        'check_g: for g in 0..k {
            let mut expected: Option<&'a str> = None;
            for slot in &varying_slots {
                let (prefix_len, suffix_len) = slot.splits[k - 1];
                let vg = atom_text(window, group_len, g, slot.stmt_offset, slot.atom_index)?;
                if vg.len() <= prefix_len + suffix_len {
                    failed_at = Some(g);
                    break 'check_g;
                }
                let part = &vg[prefix_len..vg.len() - suffix_len];
                if let Some(prev) = expected {
                    if prev != part {
                        failed_at = Some(g);
                        break 'check_g;
                    }
                } else {
                    expected = Some(part);
                }
            }
        }
        let Some(fail_g) = failed_at else {
            let first_slot = &varying_slots[0];
            let (p0, s0) = first_slot.splits[k - 1];
            let mut parts = Vec::with_capacity(k);
            for g in 0..k {
                let vg = atom_text(
                    window,
                    group_len,
                    g,
                    first_slot.stmt_offset,
                    first_slot.atom_index,
                )?;
                parts.push(&vg[p0..vg.len() - s0]);
            }
            let mut varying_positions = Vec::with_capacity(varying_slots.len());
            for slot in &varying_slots {
                let (prefix_len, suffix_len) = slot.splits[k - 1];
                let v0 = atom_text(window, group_len, 0, slot.stmt_offset, slot.atom_index)?;
                varying_positions.push(VaryingPos {
                    stmt_offset: slot.stmt_offset,
                    is_ident: slot.is_ident,
                    prefix: &v0[..prefix_len],
                    suffix: &v0[v0.len() - suffix_len..],
                    range: slot.first_range,
                });
            }
            return Some((k, parts, varying_positions));
        };
        let prev_change = varying_slots
            .iter()
            .filter_map(|slot| {
                let idx = slot.breakpoints.partition_point(|&b| b < k);
                idx.checked_sub(1).map(|i| slot.breakpoints[i])
            })
            .max()
            .unwrap_or(0);
        k = fail_g.max(prev_change);
    }
    None
}

fn shrink_common_prefix_len(a: &str, b: &str, max_len: usize) -> usize {
    let limit = max_len.min(a.len()).min(b.len());
    let a = &a.as_bytes()[..limit];
    let b = &b.as_bytes()[..limit];
    if a == b {
        return limit;
    }
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

fn shrink_common_suffix_len(a: &str, b: &str, max_len: usize) -> usize {
    let limit = max_len.min(a.len()).min(b.len());
    let a = &a.as_bytes()[a.len() - limit..];
    let b = &b.as_bytes()[b.len() - limit..];
    if a == b {
        return limit;
    }
    a.iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count()
}

fn common_prefix_len(a: &str, b: &str) -> usize {
    shrink_common_prefix_len(a, b, a.len())
}

fn common_suffix_len(a: &str, b: &str) -> usize {
    shrink_common_suffix_len(a, b, a.len())
}

fn trim_prefix_to_separator(s: &str, raw_len: usize) -> usize {
    let bytes = s.as_bytes();
    let limit = raw_len.min(bytes.len());
    bytes[..limit]
        .iter()
        .rposition(|&b| is_separator_byte(b))
        .map_or(0, |idx| idx + 1)
}

fn trim_suffix_to_separator(s: &str, raw_len: usize) -> usize {
    let bytes = s.as_bytes();
    let min_start = bytes.len().saturating_sub(raw_len);
    bytes[min_start..]
        .iter()
        .position(|&b| is_separator_byte(b))
        .map_or(0, |rel| bytes.len() - (min_start + rel))
}

struct SigBuilder<'a, 'b> {
    checker: &'b Checker<'a>,
    atoms: Vec<Atom<'a>>,
    unsupported: bool,
}

impl<'a> Visitor<'a> for SigBuilder<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.unsupported {
            return;
        }
        let tag = match stmt {
            Stmt::Assign(_) => 1,
            Stmt::AnnAssign(_) => 2,
            Stmt::AugAssign(a) => {
                self.atoms.push(Atom::Tag(3));
                self.atoms.push(Atom::Fixed(op_str(a.op)));
                visitor::walk_stmt(self, stmt);
                self.atoms.push(Atom::Tag(255));
                return;
            }
            Stmt::Expr(_) => 4,
            Stmt::Return(_) => 5,
            Stmt::If(_) => 6,
            Stmt::For(_) => 7,
            Stmt::While(_) => 8,
            Stmt::With(_) => 9,
            Stmt::Assert(_) => 10,
            Stmt::Delete(_) => 11,
            Stmt::Raise(_) => 12,
            Stmt::Pass(_) => 13,
            Stmt::Break(_) => 14,
            Stmt::Continue(_) => 15,
            _ => {
                self.unsupported = true;
                return;
            }
        };
        self.atoms.push(Atom::Tag(tag));
        visitor::walk_stmt(self, stmt);
        self.atoms.push(Atom::Tag(255));
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.unsupported {
            return;
        }
        match expr {
            Expr::Name(name) => {
                self.atoms.push(Atom::Ident(name.id.as_str(), name.range()));
            }
            Expr::StringLiteral(lit) => {
                self.atoms.push(Atom::Str(lit.value.to_str(), lit.range()));
            }
            Expr::Call(call) => self.visit_call_expr(call),
            Expr::Attribute(attr) => {
                self.atoms.push(Atom::Tag(26));
                self.visit_expr(&attr.value);
                self.atoms.push(Atom::Fixed(attr.attr.as_str()));
            }
            Expr::BinOp(bin) => {
                self.atoms.push(Atom::Tag(27));
                self.atoms.push(Atom::Fixed(op_str(bin.op)));
                self.visit_expr(&bin.left);
                self.visit_expr(&bin.right);
            }
            Expr::UnaryOp(un) => {
                self.atoms.push(Atom::Tag(28));
                self.atoms.push(Atom::Fixed(unary_op_str(un.op)));
                self.visit_expr(&un.operand);
            }
            Expr::Subscript(sub) => {
                self.atoms.push(Atom::Tag(29));
                self.visit_expr(&sub.value);
                self.atoms.push(Atom::Tag(30));
                self.visit_expr(&sub.slice);
            }
            Expr::NumberLiteral(_)
            | Expr::BooleanLiteral(_)
            | Expr::NoneLiteral(_)
            | Expr::BytesLiteral(_)
            | Expr::EllipsisLiteral(_) => {
                self.atoms.push(Atom::Tag(31));
                self.atoms.push(Atom::Fixed(self.checker.slice(expr)));
            }
            Expr::Compare(cmp) => {
                self.atoms.push(Atom::Tag(32));
                if let Some(left) = cmp.operands.first() {
                    self.visit_expr(left);
                }
                for (op, right) in cmp.ops.iter().zip(cmp.comparators()) {
                    self.atoms.push(Atom::Fixed(cmp_op_str(*op)));
                    self.visit_expr(right);
                }
            }
            Expr::BoolOp(_)
            | Expr::If(_)
            | Expr::Slice(_)
            | Expr::Tuple(_)
            | Expr::List(_)
            | Expr::Dict(_)
            | Expr::Set(_)
            | Expr::Starred(_)
            | Expr::Await(_) => self.visit_compound_expr(expr),
            _ => {
                self.unsupported = true;
            }
        }
    }
}

impl<'a> SigBuilder<'a, '_> {
    fn visit_compound_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::BoolOp(bool_op) => {
                self.atoms.push(Atom::Tag(40));
                self.atoms.push(Atom::Fixed(match bool_op.op {
                    ruff_python_ast::BoolOp::And => "and",
                    ruff_python_ast::BoolOp::Or => "or",
                }));
                for val in &bool_op.values {
                    self.visit_expr(val);
                    self.atoms.push(Atom::Tag(41));
                }
                self.atoms.push(Atom::Tag(42));
            }
            Expr::If(if_expr) => {
                self.atoms.push(Atom::Tag(43));
                self.visit_expr(&if_expr.test);
                self.atoms.push(Atom::Tag(44));
                self.visit_expr(&if_expr.body);
                self.atoms.push(Atom::Tag(45));
                self.visit_expr(&if_expr.orelse);
            }
            Expr::Slice(slice) => {
                self.atoms.push(Atom::Tag(46));
                for (tag, part) in [
                    (47, slice.lower.as_deref()),
                    (49, slice.upper.as_deref()),
                    (51, slice.step.as_deref()),
                ] {
                    self.atoms.push(Atom::Tag(tag));
                    if let Some(expr) = part {
                        self.visit_expr(expr);
                    }
                }
            }
            Expr::Tuple(_) => {
                self.atoms.push(Atom::Tag(33));
                visitor::walk_expr(self, expr);
                self.atoms.push(Atom::Tag(34));
            }
            Expr::List(_) => {
                self.atoms.push(Atom::Tag(35));
                visitor::walk_expr(self, expr);
                self.atoms.push(Atom::Tag(36));
            }
            Expr::Dict(dict) => {
                self.atoms.push(Atom::Tag(37));
                for item in &dict.items {
                    if let Some(key) = &item.key {
                        self.atoms.push(Atom::Tag(52));
                        self.visit_expr(key);
                    } else {
                        self.atoms.push(Atom::Tag(53));
                    }
                    self.visit_expr(&item.value);
                }
                self.atoms.push(Atom::Tag(38));
            }
            Expr::Set(_) => {
                self.atoms.push(Atom::Tag(54));
                visitor::walk_expr(self, expr);
                self.atoms.push(Atom::Tag(55));
            }
            Expr::Starred(starred) => {
                self.atoms.push(Atom::Tag(56));
                self.visit_expr(&starred.value);
            }
            Expr::Await(await_expr) => {
                self.atoms.push(Atom::Tag(57));
                self.visit_expr(&await_expr.value);
            }
            _ => self.unsupported = true,
        }
    }
    fn visit_call_expr(&mut self, call: &'a ruff_python_ast::ExprCall) {
        self.atoms.push(Atom::Tag(20));
        match call.func.as_ref() {
            Expr::Name(name) => {
                self.atoms.push(Atom::Fixed(name.id.as_str()));
            }
            Expr::Attribute(attr) => {
                self.atoms.push(Atom::Tag(21));
                self.visit_expr(&attr.value);
                self.atoms.push(Atom::Fixed(attr.attr.as_str()));
            }
            other => self.visit_expr(other),
        }
        self.atoms.push(Atom::Tag(22));
        for arg in &call.arguments.args {
            self.visit_expr(arg);
            self.atoms.push(Atom::Tag(23));
        }
        for kw in &call.arguments.keywords {
            self.atoms.push(Atom::Tag(24));
            if let Some(arg) = &kw.arg {
                self.atoms.push(Atom::Fixed(arg.as_str()));
            }
            self.visit_expr(&kw.value);
        }
        self.atoms.push(Atom::Tag(25));
    }
}

fn stmt_signature<'a>(checker: &Checker<'a>, stmt: &'a Stmt) -> StmtSig<'a> {
    let mut builder = SigBuilder {
        checker,
        atoms: Vec::new(),
        unsupported: false,
    };
    builder.visit_stmt(stmt);

    let mut hasher = DefaultHasher::new();
    for atom in &builder.atoms {
        match atom {
            Atom::Tag(t) => {
                0u8.hash(&mut hasher);
                t.hash(&mut hasher);
            }
            Atom::Fixed(s) => {
                1u8.hash(&mut hasher);
                s.hash(&mut hasher);
            }
            Atom::Ident(_, _) => 2u8.hash(&mut hasher),
            Atom::Str(_, _) => 3u8.hash(&mut hasher),
        }
    }
    StmtSig {
        atoms: builder.atoms,
        shape_hash: hasher.finish(),
        unsupported: builder.unsupported,
    }
}

fn unary_op_str(op: ruff_python_ast::UnaryOp) -> &'static str {
    use ruff_python_ast::UnaryOp::*;
    match op {
        Invert => "~",
        Not => "not",
        UAdd => "+",
        USub => "-",
    }
}

fn op_str(op: ruff_python_ast::Operator) -> &'static str {
    use ruff_python_ast::Operator::*;
    match op {
        Add => "+",
        Sub => "-",
        Mult => "*",
        MatMult => "@",
        Div => "/",
        Mod => "%",
        Pow => "**",
        LShift => "<<",
        RShift => ">>",
        BitOr => "|",
        BitXor => "^",
        BitAnd => "&",
        FloorDiv => "//",
    }
}

fn cmp_op_str(op: ruff_python_ast::CmpOp) -> &'static str {
    use ruff_python_ast::CmpOp::*;
    match op {
        Eq => "==",
        NotEq => "!=",
        Lt => "<",
        LtE => "<=",
        Gt => ">",
        GtE => ">=",
        Is => "is",
        IsNot => "is not",
        In => "in",
        NotIn => "not in",
    }
}

fn build_fix(
    checker: &Checker<'_>,
    func: &StmtFunctionDef,
    suite: &[Stmt],
    group: &RepeatedGroup<'_>,
) -> Option<Fix> {
    if group
        .parts
        .iter()
        .any(|p| p.contains(['"', '\\', '\n', '\r']))
        || group.varying_positions.iter().any(|v| {
            v.prefix.contains(['{', '}', '"', '\\', '\n', '\r'])
                || v.suffix.contains(['{', '}', '"', '\\', '\n', '\r'])
        })
    {
        return None;
    }

    let loop_var = pick_free_name(func, &["part", "key", "item", "name"])?;
    let all_strings = group.varying_positions.iter().all(|v| !v.is_ident);
    if all_strings {
        build_string_loop_fix(checker, suite, group, loop_var)
    } else {
        let derived_var = pick_free_name(func, &["derived", "result", "values_map"])?;
        build_derived_dict_fix(checker, suite, group, loop_var, derived_var)
    }
}

fn pick_free_name<'a>(func: &StmtFunctionDef, candidates: &[&'a str]) -> Option<&'a str> {
    candidates.iter().copied().find(|&cand| {
        !func.parameters.iter().any(|p| p.name().as_str() == cand)
            && !ruff_python_ast::helpers::any_over_body(
                &func.body,
                |e| matches!(e, Expr::Name(n) if n.id.as_str() == cand),
            )
    })
}

fn build_string_loop_fix(
    checker: &Checker<'_>,
    suite: &[Stmt],
    group: &RepeatedGroup<'_>,
    loop_var: &str,
) -> Option<Fix> {
    let end_idx = group.start + group.group_len * group.group_count;
    let first_stmt = &suite[group.start];
    let last_stmt = &suite[end_idx - 1];
    let replace_range = TextRange::new(first_stmt.start(), last_stmt.end());
    if checker.indexer().comment_ranges().intersects(replace_range) {
        return None;
    }

    let indent = indentation(checker.source(), first_stmt)?;
    let step_indent = checker.stylist().indentation().as_str();
    let nl = checker.stylist().line_ending().as_str();

    let mut out = format!("for {loop_var} in ({}):", format_parts_tuple(&group.parts));
    for offset in 0..group.group_len {
        let stmt = &suite[group.start + offset];
        let rewritten = rewrite_stmt_with_fstrings(checker, stmt, offset, group, loop_var)?;
        write!(out, "{nl}{indent}{step_indent}{rewritten}").ok()?;
    }

    Some(Fix::unsafe_edit(Edit::range_replacement(
        out,
        replace_range,
    )))
}

fn build_derived_dict_fix(
    checker: &Checker<'_>,
    suite: &[Stmt],
    group: &RepeatedGroup<'_>,
    loop_var: &str,
    derived_var: &str,
) -> Option<Fix> {
    let end_idx = group.start + group.group_len * group.group_count;
    let return_stmt = suite.get(end_idx)?;
    let Stmt::Return(ret) = return_stmt else {
        return None;
    };
    let ret_value = ret.value.as_deref()?;

    // Require every statement in the repeated group to be a plain `var = expr` assignment
    // where only the LHS target identifier and RHS string literals vary.
    let mut all_assigned_vars = FxHashSet::default();
    for g in 0..group.group_count {
        for offset in 0..group.group_len {
            let Stmt::Assign(assign) = &suite[group.start + g * group.group_len + offset] else {
                return None;
            };
            let [Expr::Name(target)] = assign.targets.as_slice() else {
                return None;
            };
            all_assigned_vars.insert(target.id.as_str());
        }
    }

    // Verify every varying identifier is the LHS target of its statement.
    for v in &group.varying_positions {
        if !v.is_ident {
            continue;
        }
        let Stmt::Assign(assign) = &suite[group.start + v.stmt_offset] else {
            return None;
        };
        if assign.targets[0].range() != v.range {
            return None;
        }
    }

    // Check return statement is either `{ "v": v, ... }` or `<obj>.assign(v=v, ...)`.
    let return_replacement =
        match_derived_return(checker, ret_value, &all_assigned_vars, derived_var)?;

    let first_stmt = &suite[group.start];
    let replace_range = TextRange::new(first_stmt.start(), return_stmt.end());
    if checker.indexer().comment_ranges().intersects(replace_range) {
        return None;
    }

    let indent = indentation(checker.source(), first_stmt)?;
    let step_indent = checker.stylist().indentation().as_str();
    let nl = checker.stylist().line_ending().as_str();

    let mut out = format!(
        "{derived_var} = {{}}{nl}{indent}for {loop_var} in ({}):",
        format_parts_tuple(&group.parts)
    );
    for offset in 0..group.group_len {
        let Stmt::Assign(assign) = &suite[group.start + offset] else {
            return None;
        };
        let target_var = group
            .varying_positions
            .iter()
            .find(|v| v.stmt_offset == offset && v.is_ident)?;
        let rhs_rewritten =
            rewrite_expr_with_fstrings(checker, &assign.value, offset, group, loop_var)?;
        write!(
            out,
            "{nl}{indent}{step_indent}{derived_var}[f\"{prefix}{{{loop_var}}}{suffix}\"] = {rhs_rewritten}",
            prefix = target_var.prefix,
            suffix = target_var.suffix,
        )
        .ok()?;
    }
    write!(out, "{nl}{indent}return {return_replacement}").ok()?;

    Some(Fix::unsafe_edit(Edit::range_replacement(
        out,
        replace_range,
    )))
}

fn match_derived_return(
    checker: &Checker<'_>,
    ret_value: &Expr,
    expected_vars: &FxHashSet<&str>,
    derived_var: &str,
) -> Option<String> {
    match ret_value {
        Expr::Dict(dict) if dict.items.len() == expected_vars.len() => {
            let mut seen = FxHashSet::default();
            for item in &dict.items {
                let Some(Expr::StringLiteral(key)) = &item.key else {
                    return None;
                };
                let Expr::Name(val) = &item.value else {
                    return None;
                };
                if key.value.to_str() != val.id.as_str()
                    || !expected_vars.contains(val.id.as_str())
                    || !seen.insert(val.id.as_str())
                {
                    return None;
                }
            }
            Some(derived_var.to_owned())
        }
        Expr::Call(call)
            if call.arguments.args.is_empty()
                && call.arguments.keywords.len() == expected_vars.len() =>
        {
            let Expr::Attribute(attr) = call.func.as_ref() else {
                return None;
            };
            if attr.attr.as_str() != "assign" {
                return None;
            }
            let mut seen = FxHashSet::default();
            for kw in &call.arguments.keywords {
                let arg = kw.arg.as_ref()?;
                let Expr::Name(val) = &kw.value else {
                    return None;
                };
                if arg.as_str() != val.id.as_str()
                    || !expected_vars.contains(val.id.as_str())
                    || !seen.insert(val.id.as_str())
                {
                    return None;
                }
            }
            Some(format!(
                "{}.assign(**{derived_var})",
                checker.slice(attr.value.as_ref())
            ))
        }
        _ => None,
    }
}

fn rewrite_stmt_with_fstrings(
    checker: &Checker<'_>,
    stmt: &Stmt,
    offset: usize,
    group: &RepeatedGroup<'_>,
    loop_var: &str,
) -> Option<String> {
    let base_start = stmt.start();
    let stmt_text = checker.slice(stmt);
    if stmt_text.contains('\n') {
        return None;
    }
    rewrite_range_with_fstrings(stmt_text, base_start, offset, group, loop_var)
}

fn rewrite_expr_with_fstrings(
    checker: &Checker<'_>,
    expr: &Expr,
    offset: usize,
    group: &RepeatedGroup<'_>,
    loop_var: &str,
) -> Option<String> {
    let expr_text = checker.slice(expr);
    if expr_text.contains('\n') {
        return None;
    }
    rewrite_range_with_fstrings(expr_text, expr.start(), offset, group, loop_var)
}

fn rewrite_range_with_fstrings(
    text: &str,
    base_start: ruff_text_size::TextSize,
    offset: usize,
    group: &RepeatedGroup<'_>,
    loop_var: &str,
) -> Option<String> {
    let mut replacements: Vec<(usize, usize, String)> = group
        .varying_positions
        .iter()
        .filter(|v| v.stmt_offset == offset && !v.is_ident && v.range.start() >= base_start)
        .filter_map(|v| {
            let start = usize::from(v.range.start() - base_start);
            let end = usize::from(v.range.end() - base_start);
            (end <= text.len()).then(|| {
                (
                    start,
                    end,
                    format!(
                        "f\"{prefix}{{{loop_var}}}{suffix}\"",
                        prefix = v.prefix,
                        suffix = v.suffix
                    ),
                )
            })
        })
        .collect();
    replacements.sort_by_key(|(start, _, _)| *start);

    let mut out = String::with_capacity(text.len() + 16);
    let mut cursor = 0;
    for (start, end, repl) in replacements {
        if start < cursor {
            return None;
        }
        out.push_str(&text[cursor..start]);
        out.push_str(&repl);
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    Some(out)
}

fn format_parts_tuple(parts: &[&str]) -> String {
    let mut out = String::new();
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "\"{part}\"");
    }
    out
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::path::Path;

    use ruff_python_parser::parse_module;

    use super::{eq_bytes_with_budget, oversized_pair_compatible};
    use crate::checker::Checker;
    use crate::diagnostic::apply_fixes;
    use crate::registry::RuleSet;

    fn run(src: &str) -> Vec<crate::diagnostic::Diagnostic> {
        let rules = RuleSet::from_selectors(&["python/repeated-block".to_string()], &[])
            .expect("valid selector");
        let parsed = parse_module(src).expect("valid python");
        Checker::check_module(
            parsed.syntax(),
            parsed.tokens(),
            src,
            Path::new("example.py"),
            &rules,
        )
    }

    #[test]
    fn large_identical_statement_run_completes_cleanly() {
        let mut src = String::from("def big():\n");
        for _ in 0..1000 {
            src.push_str("    x = compute(a, b)\n");
        }
        src.push_str("    return x\n");

        let diags = run(&src);
        assert!(diags.is_empty());
    }

    #[test]
    fn large_mismatched_varying_and_oversized_separator_runs_complete_cleanly() {
        let mut src = String::from("def big(base, sink):\n");
        for i in 0..450 {
            let _ = writeln!(src, "    raw = base[\"in_{i}\"]");
            let _ = writeln!(src, "    sink[\"out_{i}_{i}\"] = raw");
        }
        src.push_str("    return sink\n");
        assert!(run(&src).is_empty());

        // One slot exceeds MAX_FILTER_SPLITS (33 underscores) while another is enumerable.
        let underscores = "_".repeat(33);
        let mut oversized = String::from("def oversized(base, sink):\n");
        for i in 0..300 {
            let _ = writeln!(oversized, "    raw = base[\"{underscores}{i}\"]");
            let _ = writeln!(oversized, "    sink[\"b_{i}_{i}\"] = raw");
        }
        oversized.push_str("    return sink\n");
        assert!(run(&oversized).is_empty());

        // All varying slots exceed MAX_FILTER_SPLITS with incompatible differing cores / slack.
        let mut all_oversized = String::from("def all_oversized(base, sink):\n");
        for i in 0..300 {
            let _ = writeln!(all_oversized, "    raw = base[\"{underscores}{i}\"]");
            let _ = writeln!(all_oversized, "    sink[\"{underscores}b{i}\"] = raw");
        }
        all_oversized.push_str("    return sink\n");
        assert!(run(&all_oversized).is_empty());

        // Overlapping prefix/suffix on cycling second slot terminates via lockstep duplicate check.
        let mut overlapping = String::from("def overlapping(base, sink):\n");
        for i in 0..300 {
            let extra = "_".repeat(i % 3);
            let _ = writeln!(overlapping, "    raw = base[\"{underscores}{i}\"]");
            let _ = writeln!(overlapping, "    sink[\"{underscores}{extra}\"] = raw");
        }
        overlapping.push_str("    return sink\n");
        assert!(run(&overlapping).is_empty());

        // Repeating 3-group prefix with constant slot terminates via lockstep duplicate check.
        let mut cycling = String::from("def cycling(base, sink):\n");
        for _ in 0..300 {
            cycling.push_str("    raw = base[\"p_q_\"]\n    sink.append(raw)\n");
            cycling.push_str("    raw = base[\"p_q_r\"]\n    sink.append(raw)\n");
            cycling.push_str("    raw = base[\"p_q_s\"]\n    sink.append(raw)\n");
        }
        cycling.push_str("    return sink\n");
        assert!(run(&cycling).is_empty());
    }

    #[test]
    fn prefix_shrink_matches_full_four_group_run() {
        // 4th group shrinks prefix so 4 groups succeed even though 3 groups would have empty part.
        let shrink_src = "\
def shrink(sink, values):
    raw = values.get(\"p_q_\", 0)
    sink[\"s_q_\"] = raw
    raw = values.get(\"p_q_r\", 0)
    sink[\"s_q_r\"] = raw
    raw = values.get(\"p_q_s\", 0)
    sink[\"s_q_s\"] = raw
    raw = values.get(\"p_t_u\", 0)
    sink[\"s_t_u\"] = raw
    return sink
";
        let shrink_diags = run(shrink_src);
        assert_eq!(shrink_diags.len(), 1);
        let (fixed_shrink, applied_shrink) = apply_fixes(shrink_src, &shrink_diags, true);
        assert_eq!(applied_shrink, 1);
        assert!(
            fixed_shrink.contains("for part in (\"q_\", \"q_r\", \"q_s\", \"t_u\"):"),
            "{fixed_shrink}"
        );

        // Without the 4th shrinking group, the separator-terminated prefix leaves group 0 empty.
        let no_shrink_src = "\
def no_shrink(sink, values):
    raw = values.get(\"p_q_\", 0)
    sink[\"s_q_\"] = raw
    raw = values.get(\"p_q_r\", 0)
    sink[\"s_q_r\"] = raw
    raw = values.get(\"p_q_s\", 0)
    sink[\"s_q_s\"] = raw
    return sink
";
        assert!(run(no_shrink_src).is_empty());

        // Leading-separator suffix containment must still match when a shared prefix peels off first.
        let suffix_match_src = "\
def suffix_match(sink, values):
    raw = values.get(\"_a_b\", 0)
    sink[\"_a_b\"] = raw
    raw = values.get(\"_a_x_a_b\", 0)
    sink[\"_a_x_a_b\"] = raw
    raw = values.get(\"_a_y_a_b\", 0)
    sink[\"_a_y_a_b\"] = raw
    return sink
";
        let suffix_diags = run(suffix_match_src);
        assert_eq!(suffix_diags.len(), 1);
    }

    #[test]
    fn oversized_separator_slots_match_positive_mixed_and_all_oversized_cases() {
        let u = "_".repeat(33);

        // Mixed: one oversized slot (>32 separators) + one enumerable slot (4 groups to exercise
        // incremental filtering at g >= 3).
        let mixed_src = format!(
            "\
def mixed(base, sink):
    raw = base[\"{u}alpha\"]
    sink[\"out_alpha\"] = raw
    raw = base[\"{u}beta\"]
    sink[\"out_beta\"] = raw
    raw = base[\"{u}gamma\"]
    sink[\"out_gamma\"] = raw
    raw = base[\"{u}delta\"]
    sink[\"out_delta\"] = raw
    return sink
"
        );
        let mixed_diags = run(&mixed_src);
        assert_eq!(mixed_diags.len(), 1);
        let (mixed_fixed, mixed_applied) = apply_fixes(&mixed_src, &mixed_diags, true);
        assert_eq!(mixed_applied, 1);
        assert!(
            mixed_fixed.contains("for part in (\"alpha\", \"beta\", \"gamma\", \"delta\"):"),
            "{mixed_fixed}"
        );

        // All varying slots oversized (>32 separators on both slots).
        let all_src = format!(
            "\
def all_oversized_match(base, sink):
    raw = base[\"{u}alpha\"]
    sink[\"dst{u}alpha\"] = raw
    raw = base[\"{u}beta\"]
    sink[\"dst{u}beta\"] = raw
    raw = base[\"{u}gamma\"]
    sink[\"dst{u}gamma\"] = raw
    raw = base[\"{u}delta\"]
    sink[\"dst{u}delta\"] = raw
    return sink
"
        );
        let all_diags = run(&all_src);
        assert_eq!(all_diags.len(), 1);
        let (all_fixed, all_applied) = apply_fixes(&all_src, &all_diags, true);
        assert_eq!(all_applied, 1);
        assert!(
            all_fixed.contains("for part in (\"alpha\", \"beta\", \"gamma\", \"delta\"):"),
            "{all_fixed}"
        );
    }

    #[test]
    fn eq_bytes_with_budget_and_length_delta_bounds() {
        // Budget 0 defers immediately; empty slice succeeds with 0 budget.
        let mut b = 0;
        assert_eq!(eq_bytes_with_budget(b"", b"", &mut b), Some(true));
        assert_eq!(eq_bytes_with_budget(b"abc", b"xyz", &mut b), None);

        // Budget 1 rejects first-byte mismatch and defers on multi-byte match.
        let mut b = 1;
        assert_eq!(eq_bytes_with_budget(b"abc", b"xbc", &mut b), Some(false));
        assert_eq!(b, 0);
        let mut b = 1;
        assert_eq!(eq_bytes_with_budget(b"ab", b"ac", &mut b), None);

        // Budget 2 rejects last-byte mismatch on long strings without exhausting on full length.
        let mut b = 2;
        assert_eq!(
            eq_bytes_with_budget(b"a_long_mid_x", b"a_long_mid_y", &mut b),
            Some(false)
        );
        assert_eq!(b, 0);

        // Partial middle probe detects early mismatch and defers when probed prefix matches.
        let mut b = 4;
        assert_eq!(
            eq_bytes_with_budget(b"a12345z", b"a1x345z", &mut b),
            Some(false)
        );
        let mut b = 4;
        assert_eq!(eq_bytes_with_budget(b"a12345z", b"a123x5z", &mut b), None);
        assert_eq!(b, 0);

        // Exact fit matches and consumes full length.
        let mut b = 5;
        assert_eq!(eq_bytes_with_budget(b"hello", b"hello", &mut b), Some(true));
        assert_eq!(b, 0);

        // Length-delta check rejects overlapping prefix/suffix strings with mismatched deltas.
        let u = "_".repeat(33);
        let a = (format!("{u}0"), format!("{u}1"), format!("{u}2"));
        let b_bad = (u.clone(), format!("{u}_"), format!("{u}__"));
        assert!(!oversized_pair_compatible(
            (&a.0, &a.1, &a.2),
            (&b_bad.0, &b_bad.1, &b_bad.2)
        ));
    }

    #[test]
    fn cycling_separator_prefixed_keys_reject_cleanly() {
        let mut src = String::from("def f(source, sink):\n");
        let keys = ["p_", "p_a", "p_a"];
        for i in 0..120 {
            let key = keys[i % keys.len()];
            writeln!(src, "    v = source['{key}']\n    sink['{key}'] = v")
                .expect("writing to a String cannot fail");
        }
        assert!(run(&src).is_empty());

        let mut src20 = String::from("def f(source, sink):\n");
        let mut keys20 = vec!["p_".to_owned()];
        for j in 0..18 {
            keys20.push(format!("p_{j:02}"));
        }
        keys20.push("p_05".to_owned());
        for key in &keys20 {
            writeln!(src20, "    v = source['{key}']\n    sink['{key}'] = v")
                .expect("writing to a String cannot fail");
        }
        let diags = run(&src20);
        assert_eq!(diags.len(), 1);
        let (fixed, applied) = apply_fixes(&src20, &diags, true);
        assert_eq!(applied, 1);
        assert!(fixed.contains("source['p_']"), "{fixed}");
        assert!(fixed.contains("\"00\""), "{fixed}");
        assert!(fixed.contains("\"17\""), "{fixed}");
    }
}
