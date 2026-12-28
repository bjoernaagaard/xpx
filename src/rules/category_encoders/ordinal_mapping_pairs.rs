use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{DictItem, Expr, ExprDict, ExprList};
use ruff_python_codegen::Generator;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/ordinal-mapping-pairs",
    name: "ordinal-mapping-pairs",
    pack: Pack::CategoryEncoders,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use a dictionary for ordinal category codes.",
};

pub fn check(checker: &mut Checker<'_>, dict: &ExprDict) {
    if !dict.items.iter().any(|item| key_is(item, "col")) {
        return;
    }
    for item in &dict.items {
        let Expr::List(pairs) = &item.value else {
            continue;
        };
        if !key_is(item, "mapping")
            || !pairs.elts.iter().any(Expr::is_tuple_expr)
            || pairs.elts.iter().any(|e| {
                matches!(
                    e,
                    Expr::Starred(_) | Expr::ListComp(_) | Expr::Name(_) | Expr::Call(_)
                )
            })
        {
            continue;
        }
        checker.report_full(&RULE,RULE.severity,item.range(),
            "A list of pairs maps every category to -1 on category_encoders 2.11.2. Write the mapping as a dictionary.", dictionary_fix(checker,pairs));
    }
}

fn key_is(item: &DictItem, key: &str) -> bool {
    matches!(&item.key,Some(Expr::StringLiteral(lit)) if lit.value.to_str()==key)
}

fn dictionary_fix(checker: &Checker<'_>, pairs: &ExprList) -> Option<Fix> {
    if checker.indexer().comment_ranges().intersects(pairs.range()) {
        return None;
    }
    let mut items = Vec::with_capacity(pairs.elts.len());
    for pair in &pairs.elts {
        let [key, value] = pair.as_tuple_expr()?.elts.as_slice() else {
            return None;
        };
        if key.is_starred_expr() || value.is_starred_expr() {
            return None;
        }
        items.push(DictItem {
            key: Some(key.clone()),
            value: value.clone(),
        });
    }
    let dict = Expr::Dict(ExprDict {
        node_index: ruff_python_ast::AtomicNodeIndex::default(),
        range: pairs.range(),
        items,
    });
    let replacement = Generator::from(checker.stylist()).expr(&dict);
    Some(Fix::unsafe_edit(Edit::range_replacement(
        replacement,
        pairs.range(),
    )))
}
