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

const SEPARATORS: [char; 4] = ['_', '-', '.', '/'];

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

    for start in 0..n {
        if sigs[start].unsupported {
            continue;
        }
        let max_s = ((n - start) / 3).min(20);
        for group_len in (2..=max_s).rev() {
            if sigs[start..start + group_len].iter().any(|s| s.unsupported) {
                continue;
            }
            let mut max_group_count = 1;
            while start + (max_group_count + 1) * group_len <= n
                && shapes_match(
                    &sigs[start..start + group_len],
                    &sigs[start + max_group_count * group_len
                        ..start + (max_group_count + 1) * group_len],
                )
            {
                max_group_count += 1;
            }
            if max_group_count < 3 {
                continue;
            }
            for group_count in (3..=max_group_count).rev() {
                if let Some((parts, varying_positions)) = extract_single_varying_part(
                    &sigs[start..start + group_count * group_len],
                    group_len,
                    group_count,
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
    }
    None
}

fn shapes_match(a: &[StmtSig<'_>], b: &[StmtSig<'_>]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).all(|(sa, sb)| {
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
    })
}

fn extract_single_varying_part<'a>(
    window: &[StmtSig<'a>],
    group_len: usize,
    group_count: usize,
) -> Option<(Vec<&'a str>, Vec<VaryingPos<'a>>)> {
    let mut expected_parts: Option<Vec<&'a str>> = None;
    let mut varying_positions = Vec::new();
    let mut values = Vec::with_capacity(group_count);

    for stmt_offset in 0..group_len {
        let atom_len = window[stmt_offset].atoms.len();
        for atom_index in 0..atom_len {
            let (is_ident, first_range) = match window[stmt_offset].atoms[atom_index] {
                Atom::Ident(_, r) => (true, r),
                Atom::Str(_, r) => (false, r),
                _ => continue,
            };
            values.clear();
            for g in 0..group_count {
                let (Atom::Ident(text, _) | Atom::Str(text, _)) =
                    window[g * group_len + stmt_offset].atoms[atom_index]
                else {
                    return None;
                };
                values.push(text);
            }
            if values.iter().all(|&v| v == values[0]) {
                continue;
            }
            let (prefix, suffix, parts) = split_by_separators(&values)?;
            if let Some(prev) = &expected_parts {
                if *prev != parts {
                    return None;
                }
            } else {
                expected_parts = Some(parts);
            }
            varying_positions.push(VaryingPos {
                stmt_offset,
                is_ident,
                prefix,
                suffix,
                range: first_range,
            });
        }
    }

    let parts = expected_parts?;
    Some((parts, varying_positions))
}

fn split_by_separators<'a>(values: &[&'a str]) -> Option<(&'a str, &'a str, Vec<&'a str>)> {
    let first = *values.first()?;
    let mut distinct = FxHashSet::default();
    for &v in values {
        if !distinct.insert(v) {
            return None;
        }
    }

    let mut raw_prefix = first.len();
    for &v in &values[1..] {
        raw_prefix = common_prefix_len(first, v).min(raw_prefix);
    }
    let prefix_len = trim_prefix_to_separator(first, raw_prefix);

    let mut raw_suffix = first.len() - prefix_len;
    for &v in &values[1..] {
        let tail_a = &first[prefix_len..];
        let tail_b = &v[prefix_len..];
        raw_suffix = common_suffix_len(tail_a, tail_b).min(raw_suffix);
    }
    let suffix_len = trim_suffix_to_separator(&first[prefix_len..], raw_suffix);

    if prefix_len == 0 && suffix_len == 0 {
        return None;
    }

    let prefix = &first[..prefix_len];
    let suffix = &first[first.len() - suffix_len..];
    let mut parts = Vec::with_capacity(values.len());
    for &v in values {
        if v.len() <= prefix_len + suffix_len {
            return None;
        }
        let part = &v[prefix_len..v.len() - suffix_len];
        if part.is_empty() {
            return None;
        }
        parts.push(part);
    }
    Some((prefix, suffix, parts))
}

fn common_prefix_len(a: &str, b: &str) -> usize {
    a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count()
}

fn common_suffix_len(a: &str, b: &str) -> usize {
    a.bytes()
        .rev()
        .zip(b.bytes().rev())
        .take_while(|(x, y)| x == y)
        .count()
}

fn trim_prefix_to_separator(s: &str, raw_len: usize) -> usize {
    let mut best = 0;
    for (idx, ch) in s.char_indices() {
        let end = idx + ch.len_utf8();
        if end > raw_len {
            break;
        }
        if SEPARATORS.contains(&ch) {
            best = end;
        }
    }
    best
}

fn trim_suffix_to_separator(s: &str, raw_len: usize) -> usize {
    let min_start = s.len().saturating_sub(raw_len);
    for (idx, ch) in s.char_indices() {
        if idx >= min_start && SEPARATORS.contains(&ch) {
            return s.len() - idx;
        }
    }
    0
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
