use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall, ExprName, ExprSubscript, Stmt, helpers::any_over_expr};
use ruff_python_semantic::BindingKind;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/stats-in-column-loop",
    name: "stats-in-column-loop",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compute SciPy statistics for all columns in one call.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, member: &str) {
    if matches!(&*call.func,Expr::Name(n) if n.id.as_str()!=member) {
        return;
    }
    let advice = match member {
        "pearsonr" | "spearmanr" | "kendalltau" | "pointbiserialr" | "chatterjeexi"
        | "weightedtau" => {
            "Compute the coefficients with corrwith or broadcast the target against the full array."
        }
        "ttest_ind"
        | "ttest_rel"
        | "ttest_1samp"
        | "mannwhitneyu"
        | "wilcoxon"
        | "ks_2samp"
        | "kstest"
        | "kruskal"
        | "f_oneway"
        | "levene"
        | "bartlett"
        | "fligner"
        | "brunnermunzel"
        | "ansari"
        | "mood"
        | "cramervonmises_2samp"
        | "shapiro"
        | "normaltest"
        | "skewtest"
        | "kurtosistest"
        | "jarque_bera"
        | "skew"
        | "kurtosis"
        | "describe"
        | "sem"
        | "iqr"
        | "median_abs_deviation"
        | "entropy"
        | "mode"
        | "trim_mean"
        | "variation"
        | "gmean"
        | "hmean"
        | "moment" => "Pass the two-dimensional arrays once with axis=0 for one result per column.",
        _ => return,
    };
    let args = &call.arguments;
    if !args
        .args
        .iter()
        .chain(args.keywords.iter().map(|kw| &kw.value))
        .any(|arg| {
            any_over_expr(
                arg,
                |e| matches!(e,Expr::Subscript(sub) if loop_column(checker,sub)),
            )
        })
    {
        return;
    }
    let fix = batch(checker, call, member);
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!("This loop calls {member} once per column. {advice}"),
        fix,
    );
}

fn full_column<'a>(checker: &Checker<'_>, sub: &'a ExprSubscript) -> Option<&'a ExprName> {
    let [Expr::Slice(slice), Expr::Name(index)] = sub.slice.as_tuple_expr()?.elts.as_slice() else {
        return None;
    };
    (checker.slice(slice) == ":").then_some(index)
}

fn loop_column(checker: &Checker<'_>, sub: &ExprSubscript) -> bool {
    let named = sub.slice.as_name_expr();
    let Some(index) = named.or_else(|| full_column(checker, sub)) else {
        return false;
    };
    let semantic = checker.semantic();
    let Some(id) = semantic.resolve_name(index) else {
        return false;
    };
    let binding = semantic.binding(id);
    if !matches!(binding.kind, BindingKind::LoopVar) {
        return false;
    }
    let binds = |target: &Expr, iter: &Expr| {
        if !target.range().contains_range(binding.range()) {
            return false;
        }
        if !target.is_name_expr() {
            return named.is_none()
                && matches!(iter,Expr::Call(c) if matches!(&*c.func,Expr::Name(n) if n.id.as_str()=="enumerate"));
        }
        named.is_none() || {
            let text = checker.slice(iter).to_ascii_lowercase();
            ["col", "feat", "var", "name", "predictor"]
                .iter()
                .any(|key| text.contains(key))
        }
    };
    semantic
        .current_expressions()
        .take_while(|e| !e.is_lambda_expr())
        .any(|expr| {
            let generators: &[_] = match expr {
                Expr::ListComp(c) => &c.generators,
                Expr::Generator(c) => &c.generators,
                Expr::DictComp(c) => &c.generators,
                _ => return false,
            };
            generators.iter().any(|g| binds(&g.target, &g.iter))
        })
        || semantic
            .current_statements()
            .take_while(|s| !matches!(s, Stmt::FunctionDef(_) | Stmt::ClassDef(_)))
            .any(|s| matches!(s,Stmt::For(f) if binds(&f.target,&f.iter)))
}

fn batch<'a>(checker: &Checker<'a>, call: &'a ExprCall, member: &str) -> Option<Fix> {
    let semantic = checker.semantic();
    let Expr::Attribute(result) = semantic.current_expression_parent()? else {
        return None;
    };
    let comp = semantic.current_expression_grandparent()?;
    let (elt, generators): (&Expr, &[_]) = match comp {
        Expr::DictComp(c) => (&c.value, &c.generators),
        Expr::ListComp(c) => (&c.elt, &c.generators),
        _ => return None,
    };
    let [g] = generators else { return None };
    let field = result.attr.as_str();
    if !matches!(field, "statistic" | "pvalue")
        || result.range() != elt.range()
        || g.is_async
        || !g.ifs.is_empty()
        || super::has_comment(checker, comp)
        || !call.arguments.keywords.is_empty()
    {
        return None;
    }
    let [Expr::Subscript(left), right] = &*call.arguments.args else {
        return None;
    };
    let target = &g.target.as_name_expr()?.id;
    let x = &left.value.as_name_expr()?.id;
    let func = checker.slice(&*call.func);
    if x == target || func.contains(['\n', '\r']) {
        return None;
    }
    if let Expr::DictComp(c) = comp {
        if !super::same(c.key.as_deref()?, &g.target) || !super::same(&left.slice, &g.target) {
            return None;
        }
        let cols = &g.iter.as_name_expr()?.id;
        if let Some(method) = match member {
            "pearsonr" => Some("pearson"),
            "spearmanr" => Some("spearman"),
            "kendalltau" => Some("kendall"),
            _ => None,
        } {
            let y = &right.as_name_expr()?.id;
            if field != "statistic" || y == target {
                return None;
            }
            return Some(Fix::unsafe_edit(super::call_edit(
                checker,
                comp.range(),
                format!("{x}[{cols}].corrwith({y}, method=\"{method}\")"),
            )));
        }
        let other = right.as_subscript_expr()?;
        let y = &other.value.as_name_expr()?.id;
        if !matches!(
            member,
            "ttest_ind" | "ttest_rel" | "mannwhitneyu" | "wilcoxon" | "ks_2samp"
        ) || y == target
            || !super::same(&other.slice, &g.target)
        {
            return None;
        }
        let (pd, import) = super::module_namespace(checker, comp.start(), "pandas", "pd")?;
        let replacement = format!(
            "{pd}.Series({func}({x}[{cols}], {y}[{cols}], axis=0, nan_policy=\"omit\").{field}, index={cols})"
        );
        return Some(Fix::unsafe_edits(
            super::call_edit(checker, comp.range(), replacement),
            import,
        ));
    }
    let y = &right.as_name_expr()?.id;
    let range = g.iter.as_call_expr()?;
    let [Expr::Subscript(size)] = &*range.arguments.args else {
        return None;
    };
    let shape = size.value.as_attribute_expr()?;
    if !matches!(member, "pearsonr" | "kendalltau")
        || &full_column(checker, left)?.id != target
        || y == target
        || semantic.resolve_builtin_symbol(&range.func) != Some("range")
        || !range.arguments.keywords.is_empty()
        || shape.attr.as_str() != "shape"
        || !super::same(&shape.value, &left.value)
        || checker.slice(&*size.slice) != "1"
        || !semantic.has_builtin_binding("list")
    {
        return None;
    }
    Some(Fix::unsafe_edit(super::call_edit(
        checker,
        comp.range(),
        format!("list({func}({x}, {y}[:, None], axis=0).{field})"),
    )))
}
