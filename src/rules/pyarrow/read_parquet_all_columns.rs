use ruff_python_ast::{Expr, ExprAttribute, ExprCall};
use ruff_text_size::Ranged;
use rustc_hash::FxHashSet;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;

use super::resolves_to_pyarrow;

pub static RULE: RuleMeta = RuleMeta {
    id: "pyarrow/read-parquet-all-columns",
    name: "read-parquet-all-columns",
    pack: Pack::PyArrow,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "If you only need some columns, pass their names as a list in columns= to read_table to avoid decoding columns you discard.",
};

const MESSAGE: &str = "If you only need some columns, pass their names as a list in columns= to read_table to avoid decoding columns you discard.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, attr: &ExprAttribute) {
    if !call.arguments.keywords.is_empty() {
        return;
    }
    let [selector] = call.arguments.args.as_ref() else {
        return;
    };
    let Expr::Call(reader_call) = attr.value.as_ref() else {
        return;
    };
    if reader_call.arguments.len() != 1
        || !lists_every_argument(&reader_call.arguments)
        || reader_call
            .arguments
            .find_argument_value("source", 0)
            .is_none()
    {
        return;
    }
    let elts = match selector {
        Expr::List(list) => list.elts.as_slice(),
        Expr::Tuple(tuple) => tuple.elts.as_slice(),
        _ => return,
    };
    if !has_valid_literal_column_names(elts) {
        return;
    }
    if !checker
        .semantic()
        .matches_qualified_name(&reader_call.func, &["pyarrow", "parquet", "read_table"])
        || !resolves_to_pyarrow(checker, &reader_call.func)
    {
        return;
    }
    checker.report(&RULE, call.range(), MESSAGE);
}

fn has_valid_literal_column_names(elts: &[Expr]) -> bool {
    match elts {
        [] => false,
        [Expr::StringLiteral(literal)] => is_valid_column_name(literal.value.to_str()),
        [_] => false,
        _ => {
            let mut seen = FxHashSet::default();
            elts.iter().all(|elt| {
                let Expr::StringLiteral(literal) = elt else {
                    return false;
                };
                let name = literal.value.to_str();
                is_valid_column_name(name) && seen.insert(name)
            })
        }
    }
}

fn is_valid_column_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('.')
}
