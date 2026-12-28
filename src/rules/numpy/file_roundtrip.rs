use super::{argument_range, has_comment, numpy_attr, same};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, helpers::any_over_body};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/file-roundtrip",
    name: "file-roundtrip",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Store arrays with numpy.save and numpy.load to preserve shape and dtype.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let Some(reader) = numpy_attr(checker, &call.func) else {
        return;
    };
    let Some(path) = call.arguments.find_positional(0) else {
        return;
    };
    let binary = name == "fromfile";
    if binary && !matches!(path, Expr::StringLiteral(_) | Expr::Name(_)) {
        return;
    }
    let mut matched = false;
    let mut edits = Vec::new();
    let mut complete = true;
    // A writer may have several readers. Migrate them together or leave the file alone.
    any_over_body(checker.module_body(), |e| {
        let Expr::Call(c) = e else { return false };
        let Expr::Attribute(attr) = &*c.func else {
            return false;
        };
        let op = attr.attr.as_str();
        if !matches!(
            (binary, op),
            (true, "fromfile" | "tofile") | (false, "loadtxt" | "genfromtxt" | "savetxt")
        ) || !c
            .arguments
            .find_positional(0)
            .is_some_and(|p| same(p, path))
        {
            return false;
        }
        if op != "tofile"
            && (numpy_attr(checker, &c.func).is_none() || !same(&attr.value, &reader.value))
        {
            return false;
        }
        let writer = matches!(op, "savetxt" | "tofile");
        matched |= writer;
        // Only the first reader owns the group of edits.
        if !writer && c.start() < call.start() {
            complete = false;
        }
        if !complete {
            return matched;
        }
        if let Some(edit) = migration(checker, c, op, checker.slice(&*reader.value)) {
            edits.push(edit);
        } else {
            complete = false;
        }
        false
    });
    if !matched {
        return;
    }
    edits.sort_unstable_by_key(Ranged::start);
    let fix = if complete
        && edits
            .windows(2)
            .all(|pair| pair[0].end() <= pair[1].start())
    {
        edits.pop().map(|edit| Fix::unsafe_edits(edit, edits))
    } else {
        None
    };
    let message = if binary {
        "Raw files lose dtype, shape and byte order. Use numpy.save and numpy.load together."
    } else {
        "Parsing text written by savetxt is slow and can lose dtype and shape. Use numpy.save and numpy.load together."
    };
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn migration(checker: &Checker<'_>, c: &ExprCall, op: &str, np: &str) -> Option<Edit> {
    let args = &c.arguments;
    if has_comment(checker, c) {
        return None;
    }
    let path = match args.find_positional(0)? {
        Expr::Name(n) => format!("f\"{{{}}}.npy\"", n.id),
        Expr::StringLiteral(s) => {
            let path = std::path::Path::new(s.value.to_str()).with_extension("npy");
            serde_json::to_string(path.to_str()?).ok()?
        }
        _ => return None,
    };
    let text = match op {
        "savetxt" if args.len() == 2 => {
            let data = args.find_positional(1)?;
            format!(
                "{np}.save({path}, {})",
                checker.slice(argument_range(checker, data, args))
            )
        }
        "tofile" if args.len() == 1 => {
            let data = &*c.func.as_attribute_expr()?.value;
            if !matches!(data, Expr::Name(_) | Expr::Attribute(_)) {
                return None;
            }
            format!("{np}.save({path}, {})", checker.slice(data))
        }
        "fromfile" if args.len() == 2 && args.find_argument_value("dtype", 1).is_some() => {
            format!("{np}.load({path})")
        }
        "loadtxt" | "genfromtxt" | "fromfile" if args.len() == 1 => format!("{np}.load({path})"),
        _ => return None,
    };
    Some(Edit::range_replacement(text, c.range()))
}
