use super::{argument_range, has_comment, numpy_attr};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    ExceptHandler, Expr, ExprAttribute, ExprCall, ExprContext, Number, Stmt,
    helpers::any_over_expr,
    visitor::{self, Visitor},
};
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/deprecated-in-numpy-2",
    name: "deprecated-in-numpy-2",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Replace APIs deprecated in NumPy 2.x.",
};

pub fn check<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if checker
        .semantic()
        .current_statements()
        .any(compat_statement)
    {
        return;
    }
    match stmt {
        Stmt::Import(i) => {
            for a in &i.names {
                if core_path(a.name.as_str()) {
                    checker.report(&RULE, a.name.range(), CORE);
                }
            }
        }
        Stmt::ImportFrom(i) if i.level == 0 => imports(checker, i),
        Stmt::Assign(a) => assignment(checker, a),
        _ => {}
    }
    // Nested statements get their own hook with the correct semantic scope.
    visitor::walk_stmt(
        &mut Expressions {
            checker,
            parent: None,
        },
        stmt,
    );
}

fn compat_expr(expr: &Expr) -> bool {
    any_over_expr(expr, |e| match e {
        Expr::Name(n) => version(n.id.as_str()),
        Expr::Attribute(a) => version(a.attr.as_str()),
        Expr::Call(c) => {
            matches!(&*c.func,Expr::Name(n) if n.id.as_str()=="hasattr")
                && matches!(c.arguments.find_positional(0),Some(Expr::Name(n)) if matches!(n.id.as_str(),"np"|"numpy"))
        }
        _ => false,
    })
}

fn version(name: &str) -> bool {
    name.starts_with("NP_")
        || [
            "__version__",
            "NumpyVersion",
            "NUMPY_",
            "numpy_version",
            "np_version",
        ]
        .iter()
        .any(|part| name.contains(part))
}

fn compat_statement(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::If(branch) => compat_expr(&branch.test),
        Stmt::Try(t) => t.handlers.iter().any(|ExceptHandler::ExceptHandler(h)| {
            h.type_.as_deref().is_some_and(|ty| {
                any_over_expr(ty, |e| {
                    let name = match e {
                        Expr::Name(n) => n.id.as_str(),
                        Expr::Attribute(a) => a.attr.as_str(),
                        _ => return false,
                    };
                    matches!(
                        name,
                        "AttributeError" | "ImportError" | "ModuleNotFoundError"
                    )
                })
            })
        }),
        _ => false,
    }
}

const CORE: &str = "numpy.core is private since NumPy 2.0. Use public NumPy names and numpy.lib.array_utils for axis normalization.";

fn core_path(path: &str) -> bool {
    path == "numpy.core"
        || path.strip_prefix("numpy.core.").is_some_and(|rest| {
            !matches!(
                rest.split('.').next(),
                Some("_multiarray_umath" | "umath_tests")
            )
        })
}

fn public_module(name: &str) -> bool {
    matches!(
        name,
        "multiarray"
            | "numeric"
            | "umath"
            | "fromnumeric"
            | "numerictypes"
            | "shape_base"
            | "function_base"
            | "einsumfunc"
            | "arrayprint"
            | "getlimits"
    )
}

fn public(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && !name.starts_with("normalize_axis_")
}

fn imports(checker: &mut Checker<'_>, i: &ruff_python_ast::StmtImportFrom) {
    let Some(module) = &i.module else { return };
    let path = module.as_str();
    if core_path(path) {
        if i.names
            .iter()
            .any(|a| a.name.as_str() == "_reconstruct" && a.asname.is_none())
        {
            return;
        }
        let fix = ((path == "numpy.core"
            || path.strip_prefix("numpy.core.").is_some_and(public_module))
            && i.names.iter().all(|a| public(a.name.as_str())))
        .then(|| Fix::unsafe_edit(Edit::range_replacement("numpy".into(), module.range())));
        checker.report_full(&RULE, RULE.severity, module.range(), CORE, fix);
    } else {
        for a in &i.names {
            if let Some(message) = deprecated_member(path, a.name.as_str()) {
                checker.report(&RULE, a.name.range(), message);
            }
        }
    }
}

fn deprecated_member(module: &str, name: &str) -> Option<&'static str> {
    match (module, name) {
        ("numpy", "core") => Some(CORE),
        ("numpy.char", "array" | "chararray" | "asarray") => Some(
            "NumPy 2.5 deprecates character array constructors. Use numpy.array or numpy.asarray with a str or bytes dtype.",
        ),
        ("numpy.testing", "assert_warns") => {
            Some("NumPy 2.4 deprecates assert_warns. Use pytest.warns or warnings.catch_warnings.")
        }
        ("numpy.testing", "suppress_warnings") => Some(
            "NumPy 2.4 deprecates suppress_warnings. Use warnings.catch_warnings with warnings.filterwarnings.",
        ),
        _ => None,
    }
}

struct Expressions<'c, 'a> {
    checker: &'c mut Checker<'a>,
    parent: Option<&'a Expr>,
}
impl<'a> Visitor<'a> for Expressions<'_, 'a> {
    fn visit_stmt(&mut self, _: &'a Stmt) {}
    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::If(_) if compat_expr(expr) => return,
            Expr::Call(c) => call(self.checker, c),
            Expr::Attribute(a) => attribute(self.checker, a, self.parent),
            _ => {}
        }
        let old = self.parent.replace(expr);
        visitor::walk_expr(self, expr);
        self.parent = old;
    }
}

fn attribute(checker: &mut Checker<'_>, a: &ExprAttribute, parent: Option<&Expr>) {
    if a.ctx != ExprContext::Load {
        return;
    }
    let name = a.attr.as_str();
    if let Some(module) = numpy_attr(checker, &a.value) {
        match module.attr.as_str() {
            "core" => core_attribute(checker, a, module, parent),
            "ma" if name == "round_" => rename(checker, a, "round"),
            "char" | "testing" => {
                let path = if module.attr.as_str() == "char" {
                    "numpy.char"
                } else {
                    "numpy.testing"
                };
                if let Some(message) = deprecated_member(path, name) {
                    checker.report(&RULE, a.range(), message);
                }
            }
            _ => {}
        }
    } else if matches!(name, "fix" | "typename")
        && super::resolves_to(checker, &a.value, "numpy")
        && checker
            .semantic()
            .matches_qualified_name(&a.value, &["numpy"])
    {
        if name == "typename" {
            checker.report(
                &RULE,
                a.range(),
                "NumPy 2.5 deprecates typename. Use numpy.dtype(code).name.",
            );
        } else if !matches!(parent,Some(Expr::Call(c)) if c.func.range()==a.range() && !c.arguments.keywords.is_empty())
        {
            rename(checker, a, "trunc");
        }
    }
}

fn rename(checker: &mut Checker<'_>, a: &ExprAttribute, new: &str) {
    checker.report_with_fix(
        &RULE,
        a.range(),
        format!("NumPy 2.5 deprecates {}. Use {new}.", a.attr),
        Fix::safe_edit(Edit::range_replacement(new.to_owned(), a.attr.range())),
    );
}

fn core_attribute(
    checker: &mut Checker<'_>,
    a: &ExprAttribute,
    core: &ExprAttribute,
    parent: Option<&Expr>,
) {
    let name = a.attr.as_str();
    let (range, new) = match name {
        "records" => (a.range(), "rec"),
        "defchararray" => (a.range(), "char"),
        "overrides" => (a.range(), ""),
        n if public_module(n) => match parent {
            Some(Expr::Attribute(p)) if p.ctx == ExprContext::Load && public(p.attr.as_str()) => {
                (p.range(), p.attr.as_str())
            }
            _ => (a.range(), ""),
        },
        "umath_tests" => return,
        n if n.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) => (a.range(), n),
        _ => return,
    };
    let fix = (!new.is_empty() && !has_comment(checker, range)).then(|| {
        Fix::unsafe_edit(Edit::range_replacement(
            format!("{}.{new}", checker.slice(&*core.value)),
            range,
        ))
    });
    checker.report_full(&RULE, RULE.severity, range, CORE, fix);
}

fn assignment<'a>(checker: &mut Checker<'a>, a: &'a ruff_python_ast::StmtAssign) {
    let [Expr::Attribute(target)] = a.targets.as_slice() else {
        return;
    };
    let method = match target.attr.as_str() {
        "shape" => "reshape",
        "dtype" => "view",
        "strides" => "",
        _ => return,
    };
    let Expr::Name(x) = &*target.value else {
        return;
    };
    let semantic = checker.semantic();
    if !matches!(
        semantic.current_scope().kind,
        ruff_python_semantic::ScopeKind::Function(_)
    ) || semantic.current_scope().get(x.id.as_str()).is_none()
        || !checker.all_assignments_match(&target.value, |e| {
            let func = if let Expr::Call(c) = e { &*c.func } else { e };
            super::resolves_to(checker, func, "numpy")
                && semantic
                    .resolve_qualified_name(func)
                    .is_some_and(|q| q.segments().first() == Some(&"numpy"))
        })
    {
        return;
    }
    let fix = (!method.is_empty() && !has_comment(checker, a)).then(|| {
        let name = x.id.as_str();
        let value = checker.slice(&*a.value);
        let arg = if matches!(&*a.value,Expr::Tuple(t) if !t.parenthesized) {
            format!("({value})")
        } else {
            value.to_owned()
        };
        Fix::unsafe_edit(Edit::range_replacement(
            format!("{name} = {name}.{method}({arg})"),
            a.range(),
        ))
    });
    let message = if method.is_empty() {
        "Setting strides is deprecated since NumPy 2.4. Use a sliding window view.".to_owned()
    } else {
        format!(
            "Setting {} is deprecated since NumPy 2.5. Use {method}.",
            target.attr
        )
    };
    checker.report_full(&RULE, RULE.severity, a.range(), message, fix);
}

fn call(checker: &mut Checker<'_>, c: &ExprCall) {
    let args = &c.arguments;
    let attr = c.func.as_attribute_expr();
    let name = attr.map_or("", |a| a.attr.as_str());
    let numpy = matches!(
        name,
        "dtype" | "maximum" | "minimum" | "datetime64" | "timedelta64"
    ) && numpy_attr(checker, &c.func).is_some();
    if let Some(dtype) = args.find_keyword("dtype").map(|k| &k.value).or_else(|| {
        (name == "astype" || numpy && name == "dtype")
            .then(|| args.find_positional(0))
            .flatten()
    }) && literal(dtype).is_some_and(|s| {
        matches!(
            s.strip_prefix(['<', '>', '=']).unwrap_or(s),
            "m8" | "timedelta64"
        )
    }) {
        checker.report(&RULE, dtype.range(), UNIT);
    }
    match name {
        "maximum" | "minimum"
            if numpy
                && args.len() == 3
                && let Some(out) = args.find_positional(2) =>
        {
            let range = argument_range(checker, out, args);
            let fix = (!out.is_named_expr() || range != out.range())
                .then(|| Fix::safe_edit(Edit::insertion("out=".into(), range.start())));
            checker.report_full(
                &RULE,
                RULE.severity,
                c.range(),
                "NumPy 2.4 deprecates positional output arrays. Pass out= explicitly.",
                fix,
            );
        }
        "random_integers" if let Some(a) = attr => {
            let fix = random_fix(checker, c, a);
            checker.report_full(
                &RULE,
                RULE.severity,
                c.range(),
                "random_integers is deprecated. Use randint with an exclusive upper bound.",
                fix,
            );
        }
        "timedelta64"
            if numpy
                && (args.is_empty()
                    || args.len() == 1
                        && args.find_positional(0).is_some_and(|v| {
                            integer(v)
                                || matches!(v,Expr::UnaryOp(u) if integer(&u.operand))
                                || literal(v) == Some("NaT")
                        })) =>
        {
            checker.report(&RULE, c.range(), UNIT);
        }
        "datetime64" if numpy && let Some(v) = args.find_positional(0) => datetime(checker, v),
        "fftn" | "ifftn" | "rfftn" | "irfftn"
            if let Some(a) = attr
                && numpy_attr(checker, &a.value).is_some_and(|m| m.attr.as_str() == "fft") =>
        {
            fft(checker, c);
        }
        _ => {}
    }
}

fn integer(e: &Expr) -> bool {
    matches!(e,Expr::NumberLiteral(n) if matches!(n.value,Number::Int(_)))
}

fn random_fix(checker: &Checker<'_>, c: &ExprCall, a: &ExprAttribute) -> Option<Fix> {
    let args = &c.arguments;
    let (high, prefix) = match (args.args.as_ref(), args.keywords.as_ref()) {
        ([h], []) => (h, "1, "),
        ([_, h], [] | [_]) | ([_, h, _], []) => (h, ""),
        _ => return None,
    };
    if args
        .iter_source_order()
        .any(ruff_python_ast::ArgOrKeyword::is_variadic)
        || high.is_generator_expr()
    {
        return None;
    }
    let range = argument_range(checker, high, args);
    let text = checker.slice(range);
    let bound = if integer(high)
        || matches!(
            high,
            Expr::Name(_) | Expr::Attribute(_) | Expr::Call(_) | Expr::Subscript(_)
        ) {
        format!("{prefix}{text} + 1")
    } else {
        format!("{prefix}({text}) + 1")
    };
    Some(Fix::unsafe_edits(
        Edit::range_replacement("randint".into(), a.attr.range()),
        [Edit::range_replacement(bound, range)],
    ))
}

const UNIT: &str =
    "NumPy 2.5 deprecates timedelta64 without a unit. Specify a unit such as seconds.";

fn literal(e: &Expr) -> Option<&str> {
    match e {
        Expr::StringLiteral(s) if !s.value.is_implicit_concatenated() => Some(s.value.to_str()),
        Expr::BytesLiteral(b) => std::str::from_utf8(&b.value.iter().next()?.value).ok(),
        _ => None,
    }
}

fn datetime(checker: &mut Checker<'_>, v: &Expr) {
    let Expr::StringLiteral(s) = v else { return };
    let Some((date, time)) = s.value.to_str().split_once('T') else {
        return;
    };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let mut parts = date.split('-');
    if ![4, 2, 2].into_iter().all(|len| {
        parts
            .next()
            .is_some_and(|part| part.len() == len && digits(part))
    }) || parts.next().is_some()
    {
        return;
    }
    let (clock, fix) = if let Some(clock) = time.strip_suffix('Z') {
        let text = checker.slice(v);
        let fix = text
            .strip_suffix(['\'', '"'])
            .and_then(|body| body.strip_suffix('Z'))
            .map(|_| {
                Fix::safe_edit(Edit::range_deletion(TextRange::new(
                    v.end() - ruff_text_size::TextSize::new(2),
                    v.end() - ruff_text_size::TextSize::new(1),
                )))
            });
        (clock, fix)
    } else if let Some((clock, zone)) = time.split_once(['+', '-'])
        && (zone.len() == 4 && digits(zone)
            || zone
                .split_once(':')
                .is_some_and(|(h, m)| h.len() == 2 && m.len() == 2 && digits(h) && digits(m)))
    {
        (clock, None)
    } else {
        return;
    };
    if !clock.is_empty()
        && clock
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b':' | b'.'))
    {
        checker.report_full(
            &RULE,
            RULE.severity,
            v.range(),
            "datetime64 stores no time zone. Convert to UTC and drop the offset.",
            fix,
        );
    }
}

fn fft(checker: &mut Checker<'_>, c: &ExprCall) {
    let args = &c.arguments;
    let Some(s) = args.find_argument_value("s", 1) else {
        return;
    };
    if args.find_argument_value("axes", 2).is_some()
        || args
            .iter_source_order()
            .any(ruff_python_ast::ArgOrKeyword::is_variadic)
    {
        return;
    }
    let fix = if any_over_expr(s, Expr::is_call_expr)
        || has_comment(checker, s)
        || !["range", "len"]
            .iter()
            .all(|name| checker.semantic().has_builtin_binding(name))
    {
        None
    } else {
        let last = args.iter_source_order().last().map(|arg| match arg {
            ruff_python_ast::ArgOrKeyword::Arg(e) => argument_range(checker, e, args).end(),
            ruff_python_ast::ArgOrKeyword::Keyword(k) => k.end(),
        });
        last.map(|pos| {
            Fix::unsafe_edit(Edit::insertion(
                format!(", axes=range(-len({}), 0)", checker.slice(s)),
                pos,
            ))
        })
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        c.range(),
        "NumPy 2.0 deprecates passing s without axes. Specify the last len(s) axes.",
        fix,
    );
}
