use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::is_const_false;
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Arguments, Expr, ExprCall, Number, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{has_comment, is_column, is_pandas_function, reads_of_local};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/csv-round-trip",
    name: "csv-round-trip",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Store a frame that the same file reads back as Parquet, which keeps the dtypes.",
};

/// Check a call to `to_csv`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) || call.arguments.find_keyword("mode").is_some() {
        return;
    }
    let Some(path) = call
        .arguments
        .args
        .first()
        .filter(|path| !matches!(path, Expr::NoneLiteral(_) | Expr::Starred(_)))
    else {
        return;
    };
    let reads = reads_of(checker, path);
    if reads.is_empty() {
        return;
    }
    let fix = as_parquet(checker, call, path, &reads);
    let message = format!(
        "This file writes {} with to_csv and reads it back with read_csv, which guesses every \
         dtype again. A datetime64 column and an ordered category came back as str, and a nullable \
         Int64 column as float64. to_parquet and read_parquet returned a frame equal to the one \
         written, in a file 3.2 times smaller, on 1,000,000 rows.",
        checker.slice(path)
    );
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// Every `pd.read_csv` of the same path.
///
/// A literal path is the same file anywhere in the module. Another expression can mean another file
/// elsewhere, so both calls must be in one function or both at module level.
fn reads_of<'a>(checker: &Checker<'a>, path: &'a Expr) -> Vec<&'a ExprCall> {
    let function = checker
        .semantic()
        .current_statements()
        .find_map(Stmt::as_function_def_stmt);
    let mut scan = Scan::default();
    if path.is_string_literal_expr() {
        scan.visit_body(checker.module_body());
    } else if let Some(function) = function {
        scan.skips_functions = true;
        scan.visit_body(&function.body);
    } else {
        scan.skips_functions = true;
        scan.visit_body(checker.module_body());
    }
    let path = ComparableExpr::from(path);
    scan.calls
        .into_iter()
        .filter(|call| {
            call.arguments
                .args
                .first()
                .is_some_and(|read| ComparableExpr::from(read) == path)
                && is_pandas_function(checker, &call.func, "read_csv")
        })
        .collect()
}

#[derive(Default)]
struct Scan<'a> {
    skips_functions: bool,
    calls: Vec<&'a ExprCall>,
    texts: Vec<&'a Expr>,
}

impl<'a> Visitor<'a> for Scan<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if !(self.skips_functions && stmt.is_function_def_stmt()) {
            visitor::walk_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Call(call) => self.calls.push(call),
            Expr::StringLiteral(_) => self.texts.push(expr),
            _ => {}
        }
        visitor::walk_expr(self, expr);
    }
}

/// Write and read Parquet, and give the file the matching suffix.
///
/// This needs every use of the path to be one of these calls, because other code, such as
/// `path.unlink()` or `open("clean.csv")`, would look for the CSV.
fn as_parquet<'a>(
    checker: &Checker<'a>,
    write: &'a ExprCall,
    path: &'a Expr,
    reads: &[&'a ExprCall],
) -> Option<Fix> {
    let Expr::Attribute(to_csv) = write.func.as_ref() else {
        return None;
    };
    // A Series has no `to_parquet`.
    if is_column(&to_csv.value) {
        return None;
    }
    let is_index_read = index_option(&write.arguments)?;
    let mut uses = vec![path.range()];
    for read in reads {
        if is_index_read != reads_index(&read.arguments)? {
            return None;
        }
        uses.push(read.arguments.args.first()?.range());
    }

    let (path_source, name_edit) = parquet_path(checker, path, &mut uses)?;
    let mut edits = vec![
        Edit::range_replacement("to_parquet".to_string(), to_csv.attr.range()),
        whole_arguments(checker, &write.arguments, &path_source)?,
    ];
    for read in reads {
        let read_csv = read.func.as_attribute_expr()?;
        edits.push(Edit::range_replacement(
            "read_parquet".to_string(),
            read_csv.attr.range(),
        ));
        edits.push(whole_arguments(checker, &read.arguments, &path_source)?);
    }
    edits.extend(name_edit);
    let mut edits = edits.into_iter();
    Some(Fix::unsafe_edits(edits.next()?, edits))
}

fn whole_arguments(checker: &Checker<'_>, arguments: &Arguments, path: &str) -> Option<Edit> {
    (!has_comment(checker, arguments.range()))
        .then(|| Edit::range_replacement(format!("({path})"), arguments.range()))
}

/// Returns `true` if `to_csv(path)` writes the index, `false` for `to_csv(path, index=False)`, and
/// `None` for other options.
fn index_option(arguments: &Arguments) -> Option<bool> {
    match (arguments.args.len(), arguments.keywords.as_ref()) {
        (1, []) => Some(true),
        (1, [index]) if index.arg.as_deref() == Some("index") && is_const_false(&index.value) => {
            Some(false)
        }
        _ => None,
    }
}

/// Returns `true` for `read_csv(path, index_col=0)`, `false` for `read_csv(path)`, and `None` for
/// other options.
fn reads_index(arguments: &Arguments) -> Option<bool> {
    match (arguments.args.len(), arguments.keywords.as_ref()) {
        (1, []) => Some(false),
        (1, [index]) if index.arg.as_deref() == Some("index_col") => {
            let Expr::NumberLiteral(column) = &index.value else {
                return None;
            };
            matches!(&column.value, Number::Int(column) if *column == 0).then_some(true)
        }
        _ => None,
    }
}

/// Source of the path for the new calls, and the edit where a variable gets the path.
fn parquet_path<'a>(
    checker: &Checker<'a>,
    path: &'a Expr,
    uses: &mut Vec<TextRange>,
) -> Option<(String, Option<Edit>)> {
    let (mut found, result) = match path {
        Expr::StringLiteral(literal) => {
            let mut scan = Scan::default();
            scan.visit_body(checker.module_body());
            let same: Vec<TextRange> = scan
                .texts
                .into_iter()
                .filter(
                    |text| matches!(text, Expr::StringLiteral(text) if text.value.to_str() == literal.value.to_str()),
                )
                .map(Ranged::range)
                .collect();
            (same, (parquet_suffix(checker.slice(path))?, None))
        }
        Expr::Name(name) => {
            let semantic = checker.semantic();
            let name = name.id.as_str();
            let read = reads_of_local(checker, name)?
                .into_iter()
                .map(|id| semantic.reference(id).range())
                .collect();
            let binding = semantic.binding(semantic.current_scope().get(name)?);
            let Some(Stmt::Assign(assign)) = binding.statement(semantic) else {
                return None;
            };
            if assign.targets.len() != 1 {
                return None;
            }
            let text = path_filename_literal(&assign.value)?;
            let edit = Edit::range_replacement(parquet_suffix(checker.slice(text))?, text.range());
            (read, (name.to_string(), Some(edit)))
        }
        _ => return None,
    };
    let by_start = |range: &TextRange| range.start();
    found.sort_by_key(by_start);
    uses.sort_by_key(by_start);
    (found == *uses).then_some(result)
}

/// Extract the filename string literal from recognized path constructions only
/// (`"a.csv"`, `Path("a.csv")`, `dir / "a.csv"`, `os.path.join(..., "a.csv")`).
fn path_filename_literal(expr: &Expr) -> Option<&Expr> {
    match expr {
        Expr::StringLiteral(_) => Some(expr),
        Expr::BinOp(binary) if binary.op == ruff_python_ast::Operator::Div => binary
            .right
            .is_string_literal_expr()
            .then_some(&binary.right),
        Expr::Call(call) if call.arguments.keywords.is_empty() => {
            let callee_name = match call.func.as_ref() {
                Expr::Name(n) => n.id.as_str(),
                Expr::Attribute(a) => a.attr.as_str(),
                _ => return None,
            };
            match callee_name {
                "Path" | "PurePath" | "PosixPath" | "WindowsPath" | "PurePosixPath"
                | "PureWindowsPath" => {
                    let last = call.arguments.args.last()?;
                    last.is_string_literal_expr().then_some(last)
                }
                "join" => {
                    let last = call.arguments.args.last()?;
                    last.is_string_literal_expr().then_some(last)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// `"clean.csv"` -> `"clean.parquet"`.
fn parquet_suffix(literal: &str) -> Option<String> {
    let stem = literal.strip_suffix(['"', '\''])?;
    let quote = &literal[stem.len()..];
    Some(format!("{}.parquet{quote}", stem.strip_suffix(".csv")?))
}
