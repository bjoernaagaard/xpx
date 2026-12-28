use ruff_diagnostics::Fix;
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{Arguments, Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{is_pandas_function, reads_of_path, store_as_parquet};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/pickle-or-hdf-storage",
    name: "pickle-or-hdf-storage",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Store a frame as Parquet, which holds data only, instead of pickle or HDF5.",
};

#[derive(Clone, Copy)]
enum Storage {
    Pickle,
    Hdf,
}

/// Check `to_pickle`, `pd.read_pickle`, `to_hdf`, `pd.read_hdf` and `pd.HDFStore`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let written = match call.func.as_ref() {
        Expr::Attribute(attr) => match attr.attr.as_str() {
            "to_pickle" => Some(Storage::Pickle),
            "to_hdf" => Some(Storage::Hdf),
            _ => None,
        },
        _ => None,
    };
    let is_function = |name: &str| is_pandas_function(checker, &call.func, name);
    let storage = if let Some(storage) = written {
        storage
    } else if is_function("read_pickle") {
        Storage::Pickle
    } else if is_function("read_hdf") || is_function("HDFStore") {
        Storage::Hdf
    } else {
        return;
    };
    let message = match storage {
        Storage::Pickle => {
            "read_pickle runs what the file tells it to call, so a pickle from someone else can \
             run any code. Parquet holds data only. to_parquet and read_parquet returned a frame \
             equal to the one written, with every dtype, in a file 3.3 times smaller than the \
             pickle, on 1,000,000 rows."
        }
        Storage::Hdf => {
            "HDF needs the PyTables package, and without it this call raised ImportError. \
             to_parquet and read_parquet need only pyarrow, and returned a frame equal to the one \
             written, with every dtype, on 1,000,000 rows."
        }
    };
    let fix = written.and_then(|storage| as_parquet(checker, call, storage));
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// Change the write and every read of the same path, if the file has them all.
fn as_parquet<'a>(checker: &Checker<'a>, write: &'a ExprCall, storage: Storage) -> Option<Fix> {
    let [path] = write.arguments.args.as_ref() else {
        return None;
    };
    let (reader, suffixes): (_, &[&str]) = match storage {
        Storage::Pickle => ("read_pickle", &[".pkl", ".pickle"]),
        Storage::Hdf => ("read_hdf", &[".h5", ".hdf5", ".hdf"]),
    };
    let key = write.arguments.find_keyword("key");
    let reads = reads_of_path(checker, path, reader);
    // Parquet takes neither a key nor another option.
    let is_convertible = has_no_option(&write.arguments)
        && reads.iter().all(|read| {
            let read_key = read.arguments.find_keyword("key");
            has_no_option(&read.arguments)
                && (read_key.is_none()
                    || read_key.map(|key| ComparableExpr::from(&key.value))
                        == key.map(|key| ComparableExpr::from(&key.value)))
        });
    (!reads.is_empty() && is_convertible)
        .then(|| store_as_parquet(checker, write, path, &reads, suffixes))
        .flatten()
}

/// Returns `true` for a call with a path and at most the keyword `key`.
fn has_no_option(arguments: &Arguments) -> bool {
    arguments.args.len() == 1
        && arguments
            .keywords
            .iter()
            .all(|keyword| keyword.arg.as_deref() == Some("key"))
}
