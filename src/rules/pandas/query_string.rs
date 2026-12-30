use ruff_python_ast::name::Name;
use ruff_python_ast::{
    AtomicNodeIndex, BoolOp, Expr, ExprBinOp, ExprCall, Number, Operator, UnaryOp,
};
use ruff_python_codegen::Generator;
use ruff_python_parser::parse_expression;
use ruff_text_size::TextRange;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, is_value_comparison, isolated_module_member, receiver_source, report_rewrite,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/query-string",
    name: "query-string",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Write a condition as an expression, such as `df.loc[pd.col(\"a\") > 50]`.",
};

/// Check `df.query("a > 50 and b < 0")`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let ([query @ (Expr::StringLiteral(_) | Expr::FString(_))], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    if is_sql(checker.slice(query)) {
        return;
    }
    let rewrite = selection(checker, call, query);
    report_rewrite(
        checker,
        &RULE,
        call,
        "A query string hides column names from editors, type checkers and xpx. Write the \
         condition as an expression, such as df.loc[(pd.col(\"a\") > 50) & (pd.col(\"b\") < 0)]."
            .to_string(),
        rewrite,
    );
}

/// Returns `true` for a string literal whose text starts like an SQL statement.
fn is_sql(literal: &str) -> bool {
    let text = literal
        .trim_start_matches(|character: char| character.is_ascii_alphabetic())
        .trim_start_matches(['"', '\''])
        .trim_start();
    let word = text
        .split(|character: char| !(character.is_alphanumeric() || character == '_'))
        .next()
        .unwrap_or_default();
    [
        "select", "with", "insert", "update", "delete", "create", "drop",
    ]
    .iter()
    .any(|keyword| word.eq_ignore_ascii_case(keyword))
}

/// `df.loc[(pd.col("a") > 50) & (pd.col("b") < 0)]`.
fn selection<'a>(checker: &Checker<'a>, call: &'a ExprCall, query: &Expr) -> Option<Rewrite> {
    let Expr::StringLiteral(query) = query else {
        return None;
    };
    // The text of the query is not part of the file's own syntax tree.
    let mut condition = parse_expression(query.value.to_str().trim())
        .ok()?
        .into_expr();
    if condition.is_name_expr() {
        return None;
    }
    let (col, import) = isolated_module_member(checker, "pandas", "pd", "col")?;
    condition_on_columns(&mut condition, &col)?;
    Some(Rewrite {
        text: format!(
            "{}.loc[{}]",
            receiver_source(checker, call),
            Generator::from(checker.stylist()).expr(&condition)
        ),
        import,
    })
}

/// Turn a condition of the query language into an expression of `pd.col`, or return `None` for
/// something that differs between the two, such as `@limit`, `1 < a < 5` or `a in [1, 2]`.
fn condition_on_columns(expr: &mut Expr, col: &str) -> Option<()> {
    match expr {
        Expr::BoolOp(bool_op) => {
            let op = match bool_op.op {
                BoolOp::And => Operator::BitAnd,
                BoolOp::Or => Operator::BitOr,
            };
            let mut joined: Option<Expr> = None;
            for mut value in std::mem::take(&mut bool_op.values) {
                condition_on_columns(&mut value, col)?;
                joined = Some(match joined {
                    Some(left) => Expr::BinOp(ExprBinOp {
                        node_index: AtomicNodeIndex::default(),
                        range: TextRange::default(),
                        left: Box::new(left),
                        op,
                        right: Box::new(value),
                    }),
                    None => value,
                });
            }
            *expr = joined?;
            Some(())
        }
        Expr::BinOp(binary) if matches!(binary.op, Operator::BitAnd | Operator::BitOr) => {
            condition_on_columns(&mut binary.left, col)?;
            condition_on_columns(&mut binary.right, col)
        }
        Expr::UnaryOp(unary) if matches!(unary.op, UnaryOp::Not | UnaryOp::Invert) => {
            unary.op = UnaryOp::Invert;
            condition_on_columns(&mut unary.operand, col)
        }
        Expr::Compare(compare) => {
            let is_single = matches!(compare.ops.as_ref(), [op] if is_value_comparison(*op));
            if !is_single {
                return None;
            }
            compare
                .operands
                .iter_mut()
                .try_for_each(|operand| value_on_columns(operand, col))
        }
        Expr::Name(_) => value_on_columns(expr, col),
        _ => None,
    }
}

/// Turn a column, a literal or arithmetic on them into an expression of `pd.col`.
fn value_on_columns(expr: &mut Expr, col: &str) -> Option<()> {
    match expr {
        // In a query these names mean the index.
        Expr::Name(name) if name.id == "index" || name.id.starts_with("ilevel_") => None,
        Expr::Name(name) => {
            // The generator writes a name as it is, and a call binds as tightly as a name.
            name.id = Name::new(format!("{col}(\"{}\")", name.id));
            Some(())
        }
        Expr::StringLiteral(_) | Expr::BooleanLiteral(_) => Some(()),
        Expr::NumberLiteral(number) => {
            (!matches!(number.value, Number::Complex { .. })).then_some(())
        }
        Expr::UnaryOp(unary) if matches!(unary.op, UnaryOp::USub | UnaryOp::UAdd) => {
            value_on_columns(&mut unary.operand, col)
        }
        Expr::BinOp(binary)
            if matches!(
                binary.op,
                Operator::Add
                    | Operator::Sub
                    | Operator::Mult
                    | Operator::Div
                    | Operator::FloorDiv
                    | Operator::Mod
                    | Operator::Pow
            ) =>
        {
            value_on_columns(&mut binary.left, col)?;
            value_on_columns(&mut binary.right, col)
        }
        _ => None,
    }
}
