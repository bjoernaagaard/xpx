pub mod canonical_api;
pub mod citation_outside_references;
pub mod comprehension_among_arguments;
pub mod comprehension_merges_dicts;
pub mod comprehension_multi_line;
pub mod comprehension_two_fors;
pub mod counting_loop_without_counter;
pub mod deprecated_without_decorator;
pub mod dict_str_any;
pub mod dual_key_fallback;
pub mod elapsed_without_perf_counter;
pub mod error_message_prefix;
pub mod fallback_on_exception;
pub mod float_around_number;
pub mod fraction_to_float;
pub mod front_insert_in_loop;
pub mod generic_verb_name;
pub mod hasattr_probe;
pub mod id_without_newtype;
pub mod import_alias;
pub mod import_side_effect;
pub mod interpolated_key;
pub mod json_without_type;
pub mod mock_return_echo;
pub mod module_getattr_shim;
pub mod module_private_name;
pub mod monotone_product_filter;
pub mod multi_line_call_argument;
pub mod optional_numpy_scalar;
pub mod orjson_loads_decoded;
pub mod parameter_alias;
pub mod pass_through_function;
pub mod record_without_namedtuple;
pub mod repeated_block;
pub mod same_type_conversion;
pub mod setdefault_without_defaultdict;
pub mod slotted_base_without_slots;
pub mod source_derived_name;
pub mod strptime_without_fromisoformat;
pub mod symbol_alias;
pub mod test_rerun;
pub mod test_skip;
pub mod test_suppressed_health_check;
pub mod toml_without_tomllib;
pub mod unpacked_comprehension;
pub mod vague_module_name;
pub mod wildcard_import;

use std::fmt::Write;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Comprehension, Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_python_semantic::ScopeKind;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

#[cfg(feature = "typed")]
pub(crate) fn numeric_file(imported_roots: &rustc_hash::FxHashSet<&str>) -> bool {
    (imported_roots.contains("numpy") || imported_roots.contains("pandas"))
        && !imported_roots.iter().any(|root| {
            matches!(
                *root,
                "torch"
                    | "jax"
                    | "tensorflow"
                    | "xarray"
                    | "cupy"
                    | "dask"
                    | "mlx"
                    | "polars"
                    | "sympy"
            )
        })
}

#[cfg(feature = "typed")]
pub(super) fn check_typed_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Name(func) = &*call.func else {
        return;
    };
    let name = func.id.as_str();
    if !matches!(name, "float" | "int" | "bool" | "str")
        || call.arguments.len() != 1
        || !checker.semantic().match_builtin_expr(&call.func, name)
    {
        return;
    }
    let Some(value) = call.arguments.find_positional(0) else {
        return;
    };
    if name == "float" {
        if float_annotation(checker) {
            return;
        }
        if !value.is_call_expr()
            && !matches!(value, Expr::BinOp(op) if op.op == ruff_python_ast::Operator::Div)
        {
            if checker.numeric_file && checker.is_rule_enabled(&float_around_number::RULE) {
                float_around_number::check(checker, call, value);
            }
            return;
        }
    }
    if checker.is_rule_enabled(&same_type_conversion::RULE) {
        same_type_conversion::check(checker, call, name, value);
    }
}

#[cfg(feature = "typed")]
fn float_annotation(checker: &Checker<'_>) -> bool {
    use ruff_python_ast::helpers::any_over_expr;
    let has_float = |annotation: &Expr| {
        any_over_expr(annotation, |e| match e {
            Expr::Name(name) => name.id == "float",
            Expr::Attribute(attr) => attr.attr.as_str() == "float",
            Expr::StringLiteral(s) => s.value.to_str().contains("float"),
            _ => false,
        })
    };
    let mut returning = false;
    for stmt in checker.semantic().current_statements() {
        match stmt {
            Stmt::Return(_) => returning = true,
            Stmt::AnnAssign(assign) => return has_float(&assign.annotation),
            Stmt::FunctionDef(f) => {
                return returning && f.returns.as_deref().is_some_and(has_float);
            }
            _ => {}
        }
    }
    false
}

#[cfg(feature = "typed")]
fn report_conversion(
    checker: &mut Checker<'_>,
    rule: &'static RuleMeta,
    call: &ExprCall,
    value: &Expr,
    evidence: (&Expr, &'static str),
    safety: FixSafety,
) {
    use crate::diagnostic::{Evidence, Fact};
    use crate::types::TypeEvidence;
    use ruff_python_edits::unwrapped_call_argument;
    let (source, reason) = evidence;
    let mut diagnostic = checker.diagnostic(
        rule,
        call.range(),
        format!(
            "{}: consider dropping the surrounding {}() call.",
            reason,
            checker.slice(&*call.func)
        ),
    );
    diagnostic.evidence.push(Evidence::new(
        source.range(),
        Fact::Type(TypeEvidence::matched_with(
            vec![],
            Some(reason.into()),
            None,
        )),
    ));
    let semantic = checker.semantic();
    let postponed = semantic.in_annotation() && semantic.future_annotations_or_stub();
    if safety != FixSafety::None
        && !checker.indexer().comment_ranges().intersects(call.range())
        && !postponed
        && !crate::edits::in_f_string(checker)
    {
        let replacement =
            unwrapped_call_argument(call, value, None, checker.tokens(), checker.source());
        let edit = Edit::range_replacement(replacement, call.range());
        diagnostic.fix = Some(
            if safety == FixSafety::Safe && !semantic.global_scope().uses_star_imports() {
                Fix::safe_edit(edit)
            } else {
                Fix::unsafe_edit(edit)
            },
        );
    }
    checker.emit(diagnostic);
}

pub const TYPED_RULES: &[&RuleMeta] = &[&float_around_number::RULE, &same_type_conversion::RULE];

pub const RULES: &[&RuleMeta] = &[
    &canonical_api::RULE,
    &citation_outside_references::RULE,
    &comprehension_among_arguments::RULE,
    &comprehension_merges_dicts::RULE,
    &comprehension_multi_line::RULE,
    &comprehension_two_fors::RULE,
    &counting_loop_without_counter::RULE,
    &deprecated_without_decorator::RULE,
    &dict_str_any::RULE,
    &dual_key_fallback::RULE,
    &elapsed_without_perf_counter::RULE,
    &error_message_prefix::RULE,
    &fallback_on_exception::RULE,
    &fraction_to_float::RULE,
    &front_insert_in_loop::RULE,
    &generic_verb_name::RULE,
    &hasattr_probe::RULE,
    &id_without_newtype::RULE,
    &import_alias::RULE,
    &import_side_effect::RULE,
    &interpolated_key::RULE,
    &json_without_type::RULE,
    &mock_return_echo::RULE,
    &module_getattr_shim::RULE,
    &module_private_name::RULE,
    &monotone_product_filter::RULE,
    &multi_line_call_argument::RULE,
    &optional_numpy_scalar::RULE,
    &orjson_loads_decoded::RULE,
    &parameter_alias::RULE,
    &pass_through_function::RULE,
    &record_without_namedtuple::RULE,
    &repeated_block::RULE,
    &setdefault_without_defaultdict::RULE,
    &slotted_base_without_slots::RULE,
    &source_derived_name::RULE,
    &strptime_without_fromisoformat::RULE,
    &symbol_alias::RULE,
    &test_rerun::RULE,
    &test_skip::RULE,
    &test_suppressed_health_check::RULE,
    &toml_without_tomllib::RULE,
    &unpacked_comprehension::RULE,
    &vague_module_name::RULE,
    &wildcard_import::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[
    (
        "python/pass-through-function",
        "The samples use wildcard imports or have no local callers eligible for a direct rewrite. Forwarding and deprecated wrappers with callers are tested in tests/python.rs.",
    ),
    (
        "python/orjson-loads-decoded",
        "The wildcard import in style.py prevents proving that orjson is unambiguous. Tests in tests/python.rs cover explicit imports.",
    ),
    (
        "python/module-private-name",
        "Both golden files contain wildcard imports. Renaming a binding could capture a wildcard export. Explicit binding rewrites are tested in tests/python.rs.",
    ),
    (
        "python/elapsed-without-perf-counter",
        "The star import in style.py prevents proving both time references unambiguous. The two-edit fix is exercised in tests/python.rs.",
    ),
    (
        "python/deprecated-without-decorator",
        "A star import in style.py prevents proving that warnings still names the standard library module. The decorator edit is tested with an explicit unambiguous import.",
    ),
    (
        "python/comprehension-multi-line",
        "Both golden examples contain comments inside the comprehension. Comment-free rewrites are tested in tests/python.rs.",
    ),
    (
        "python/comprehension-merges-dicts",
        "The golden comprehension contains an inline marker comment that expanding the loop would discard. A comment-free rewrite is covered in tests/python.rs.",
    ),
    (
        "python/toml-without-tomllib",
        "The golden sample only exercises bare `import tomli` and `toml.load(...)`, which are diagnostic-only. Autofixes for `from tomli import ...` and `import tomli as ...` are tested in tests/python.rs.",
    ),
    (
        "python/unpacked-comprehension",
        "The golden sample returns the dict literal directly with an inline marker comment; expansion applies to comment-free function-local assignments and is tested in tests/python.rs.",
    ),
    (
        "python/setdefault-without-defaultdict",
        "The star import in style.py prevents proving that the container factory builtin (list/dict/set) is unshadowed. Autofixes for explicit-import files are tested in tests/python.rs.",
    ),
];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[(
    "python/import-alias",
    FixSafety::Mixed,
    "Module-level import aliases may be imported by other modules, so renaming them at module \
     scope is unsafe; redundant `X as X` and local renames remain safe.",
)];

#[inline]
pub fn check_module<'a>(checker: &mut Checker<'a>, module: &'a ModModule) {
    citation_outside_references::check(checker);
    source_derived_name::check_module(checker, module);
    if checker.is_rule_enabled(&module_private_name::RULE) {
        module_private_name::check(checker);
    }
    if checker.is_rule_enabled(&generic_verb_name::RULE) {
        generic_verb_name::check(checker);
    }
    if checker.is_rule_enabled(&vague_module_name::RULE) {
        vague_module_name::check(checker);
    }
    if checker.is_rule_enabled(&import_side_effect::RULE) {
        import_side_effect::check_module(checker);
    }
}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if checker.source_references().is_some() {
        source_derived_name::check_stmt(checker, stmt);
    }
    match stmt {
        Stmt::ClassDef(c) => {
            if !c.decorator_list.is_empty()
                && checker.is_rule_enabled(&record_without_namedtuple::RULE)
            {
                record_without_namedtuple::check(checker, c);
            }
            if !c.decorator_list.is_empty() && checker.is_rule_enabled(&test_rerun::RULE) {
                test_rerun::check_stmt(checker, stmt);
            }
            if !c.decorator_list.is_empty() && checker.is_rule_enabled(&test_skip::RULE) {
                test_skip::check_stmt(checker, stmt);
            }
            if c.arguments.is_some() && checker.is_rule_enabled(&slotted_base_without_slots::RULE) {
                slotted_base_without_slots::check(checker, c);
            }
            if c.decorator_list.is_empty()
                && c.arguments.is_some()
                && checker.is_rule_enabled(&symbol_alias::RULE)
            {
                symbol_alias::check(checker, stmt);
            }
        }
        Stmt::Import(_) | Stmt::ImportFrom(_) => {
            if checker.is_rule_enabled(&import_alias::RULE) {
                import_alias::check(checker, stmt);
            }
            if let Stmt::ImportFrom(import_from) = stmt
                && checker.is_rule_enabled(&wildcard_import::RULE)
            {
                wildcard_import::check(checker, import_from);
            }
            if checker.is_rule_enabled(&test_rerun::RULE) {
                test_rerun::check_stmt(checker, stmt);
            }
            if checker.is_rule_enabled(&toml_without_tomllib::RULE) {
                toml_without_tomllib::check_stmt(checker, stmt);
            }
        }
        Stmt::FunctionDef(func) => {
            if checker.is_rule_enabled(&pass_through_function::RULE) {
                pass_through_function::check(checker, func);
            }
            if func.name.as_str() == "__getattr__"
                && checker.is_rule_enabled(&module_getattr_shim::RULE)
            {
                module_getattr_shim::check(checker, func);
            }
            if checker.is_rule_enabled(&id_without_newtype::RULE) {
                id_without_newtype::check(checker, func);
            }
            if !func.decorator_list.is_empty() && checker.is_rule_enabled(&test_rerun::RULE) {
                test_rerun::check_stmt(checker, stmt);
            }
            if !func.decorator_list.is_empty() && checker.is_rule_enabled(&test_skip::RULE) {
                test_skip::check_stmt(checker, stmt);
            }
            if func.decorator_list.len() == 1 && checker.is_rule_enabled(&symbol_alias::RULE) {
                symbol_alias::check(checker, stmt);
            }
            if checker.is_rule_enabled(&repeated_block::RULE) {
                repeated_block::check(checker, func);
            }
            if checker.is_rule_enabled(&mock_return_echo::RULE) {
                mock_return_echo::check(checker, func);
            }
        }
        Stmt::For(loop_stmt) => {
            if checker.is_rule_enabled(&counting_loop_without_counter::RULE) {
                counting_loop_without_counter::check(checker, loop_stmt);
            }
            if checker.is_rule_enabled(&monotone_product_filter::RULE) {
                monotone_product_filter::check(checker, loop_stmt);
            }
        }
        Stmt::Raise(raise) if checker.is_rule_enabled(&error_message_prefix::RULE) => {
            error_message_prefix::check(checker, raise);
        }
        Stmt::Try(stmt) if checker.is_rule_enabled(&fallback_on_exception::RULE) => {
            fallback_on_exception::check(checker, stmt);
        }
        Stmt::Assign(_) | Stmt::AnnAssign(_) | Stmt::TypeAlias(_)
            if checker.is_rule_enabled(&symbol_alias::RULE) =>
        {
            symbol_alias::check(checker, stmt);
        }
        _ => {}
    }
}

#[inline]
pub fn check_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    if checker.source_references().is_some() {
        source_derived_name::check_expr(checker, expr);
    }
    match expr {
        Expr::FString(s) if checker.is_rule_enabled(&interpolated_key::RULE) => {
            interpolated_key::check(checker, s);
        }
        Expr::ListComp(_) | Expr::SetComp(_) | Expr::Generator(_) | Expr::DictComp(_) => {
            check_comprehension(checker, expr);
        }
        Expr::Subscript(sub) if checker.is_rule_enabled(&dict_str_any::RULE) => {
            dict_str_any::check(checker, sub);
        }
        Expr::Dict(dict)
            if dict.items.iter().any(|i| i.key.is_none())
                && checker.is_rule_enabled(&unpacked_comprehension::RULE) =>
        {
            unpacked_comprehension::check(checker, dict);
        }
        Expr::Call(call)
            if matches!(call.arguments.len(), 2 | 3)
                && matches!(call.arguments.args.last(), Some(Expr::Call(_)))
                && checker.is_rule_enabled(&dual_key_fallback::RULE) =>
        {
            dual_key_fallback::check(checker, expr);
        }
        Expr::Compare(c)
            if matches!(c.ops.as_ref(), [ruff_python_ast::CmpOp::Is])
                && checker.is_rule_enabled(&parameter_alias::RULE) =>
        {
            parameter_alias::check(checker, expr);
        }
        Expr::If(_) | Expr::BoolOp(_) => {
            if checker.is_rule_enabled(&parameter_alias::RULE) {
                parameter_alias::check(checker, expr);
            }
            if let Expr::If(branch) = expr
                && checker.is_rule_enabled(&optional_numpy_scalar::RULE)
            {
                optional_numpy_scalar::check(checker, branch);
            }
            if checker.is_rule_enabled(&dual_key_fallback::RULE) {
                dual_key_fallback::check(checker, expr);
            }
        }
        Expr::BinOp(sub)
            if sub.op == ruff_python_ast::Operator::Sub
                && checker.is_rule_enabled(&elapsed_without_perf_counter::RULE) =>
        {
            elapsed_without_perf_counter::check(checker, sub);
        }
        Expr::BinOp(div)
            if div.op == ruff_python_ast::Operator::Div
                && checker.is_rule_enabled(&fraction_to_float::RULE) =>
        {
            fraction_to_float::check(checker, div);
        }
        _ => {}
    }
}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_rule_enabled(&multi_line_call_argument::RULE) {
        multi_line_call_argument::check(checker, call);
    }
    if !call.arguments.keywords.is_empty()
        && checker.is_rule_enabled(&test_suppressed_health_check::RULE)
    {
        test_suppressed_health_check::check(checker, call);
    }
    if !call.arguments.keywords.is_empty()
        && leaf_name(&call.func) == Some("xfail")
        && checker.is_rule_enabled(&test_skip::RULE)
    {
        test_skip::check_call(checker, call);
    }
    match call.func.as_ref() {
        Expr::Attribute(a) if matches!(a.attr.as_str(), "load" | "loads") => {
            if a.attr.as_str() == "loads" && checker.is_rule_enabled(&orjson_loads_decoded::RULE) {
                orjson_loads_decoded::check(checker, call);
            }
            if checker.is_rule_enabled(&json_without_type::RULE) {
                json_without_type::check(checker, call);
            }
            if checker.is_rule_enabled(&toml_without_tomllib::RULE) {
                toml_without_tomllib::check_call(checker, call);
            }
        }
        Expr::Name(n) if n.id == "hasattr" && checker.is_rule_enabled(&hasattr_probe::RULE) => {
            hasattr_probe::check(checker, call);
        }
        Expr::Name(n)
            if n.id == "warn" && checker.is_rule_enabled(&deprecated_without_decorator::RULE) =>
        {
            deprecated_without_decorator::check(checker, call);
        }
        Expr::Attribute(a)
            if a.attr.as_str() == "warn"
                && checker.is_rule_enabled(&deprecated_without_decorator::RULE) =>
        {
            deprecated_without_decorator::check(checker, call);
        }
        Expr::Attribute(a)
            if a.attr.as_str() == "insert"
                && checker.is_rule_enabled(&front_insert_in_loop::RULE) =>
        {
            front_insert_in_loop::check(checker, call, a);
        }
        Expr::Attribute(a)
            if matches!(a.attr.as_str(), "date" | "strptime")
                && checker.is_rule_enabled(&strptime_without_fromisoformat::RULE) =>
        {
            strptime_without_fromisoformat::check(checker, call, a);
        }
        Expr::Attribute(a)
            if a.attr.as_str() == "setdefault"
                && checker.is_rule_enabled(&setdefault_without_defaultdict::RULE) =>
        {
            setdefault_without_defaultdict::check(checker, call, a);
        }
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    if attr.attr.as_str() == "flaky" && checker.is_rule_enabled(&test_rerun::RULE) {
        test_rerun::check_attribute(checker, attr);
    }
    if attr.attr.as_str() == "skip" && checker.is_rule_enabled(&test_skip::RULE) {
        test_skip::check_attribute(checker, attr);
    }
}

fn direct_statement<'a>(checker: &Checker<'a>, range: TextRange) -> Option<&'a Stmt> {
    if !matches!(
        checker.semantic().current_scope().kind,
        ScopeKind::Function(_)
    ) {
        return None;
    }
    let stmt = checker.semantic().current_statement();
    let value = match stmt {
        Stmt::Return(r) => r.value.as_deref()?,
        Stmt::Assign(a) => &a.value,
        Stmt::AnnAssign(a) => a.value.as_deref()?,
        Stmt::Expr(e) => &e.value,
        _ => return None,
    };
    (value.range() == range).then_some(stmt)
}

fn free_local(checker: &Checker<'_>, name: &str) -> bool {
    let ScopeKind::Function(func) = checker.semantic().current_scope().kind else {
        return false;
    };
    checker.semantic().is_available(name)
        && !checker.semantic().has_builtin_binding(name)
        && !ruff_python_ast::helpers::any_over_body(
            &func.body,
            |e| matches!(e,Expr::Name(n) if n.id==name),
        )
}

fn plural(item: &Expr) -> Option<String> {
    let word = match item {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(a) => a.attr.as_str(),
        Expr::Subscript(s) => s.slice.as_string_literal_expr()?.value.to_str(),
        Expr::Call(c) => {
            let attr = &c.func.as_attribute_expr()?.attr;
            if attr == "read_parquet" {
                return Some("frames".to_owned());
            }
            return plural(&c.func.as_attribute_expr()?.value);
        }
        _ => return None,
    };
    if !word.starts_with(|c: char| c.is_ascii_alphabetic())
        || !word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return None;
    }
    let name = format!("{word}s");
    (!matches!(name.as_str(), "as" | "is" | "class" | "pass")).then_some(name)
}

fn check_comprehension(checker: &mut Checker<'_>, expr: &Expr) {
    if checker.is_rule_enabled(&comprehension_among_arguments::RULE) {
        comprehension_among_arguments::check(checker, expr);
    }
    if checker.is_rule_enabled(&comprehension_merges_dicts::RULE) {
        comprehension_merges_dicts::check(checker, expr);
    }
    if checker.is_rule_enabled(&comprehension_multi_line::RULE) {
        comprehension_multi_line::check(checker, expr);
    }
    if checker.is_rule_enabled(&comprehension_two_fors::RULE) {
        comprehension_two_fors::check(checker, expr);
    }
}

fn render(checker: &Checker<'_>, expr: &Expr) -> String {
    let rendered = ruff_python_codegen::Generator::from(checker.stylist()).expr(expr);
    if matches!(expr, Expr::Tuple(t) if !t.is_empty())
        || matches!(expr, Expr::Yield(_) | Expr::YieldFrom(_))
    {
        format!("({rendered})")
    } else {
        rendered
    }
}

fn expand_loop(
    checker: &Checker<'_>,
    expr: &Expr,
    name: &str,
    write_item: fn(&Checker<'_>, &mut String, &str, &Expr) -> Option<String>,
) -> Option<Fix> {
    let (generators, empty, key, value) = match expr {
        Expr::ListComp(c) if !c.elt.is_starred_expr() => {
            (c.generators.as_slice(), "[]", None, c.elt.as_ref())
        }
        Expr::DictComp(c) => (
            c.generators.as_ref(),
            "{}",
            Some(c.key.as_deref()?),
            c.value.as_ref(),
        ),
        _ => return None,
    };
    let stmt = direct_statement(checker, expr.range()).or_else(|| {
        let Expr::Call(call) = checker.semantic().current_expression_parent()? else {
            return None;
        };
        if call
            .arguments
            .iter_source_order()
            .any(ruff_python_ast::ArgOrKeyword::is_variadic)
            || call.arguments.iter_source_order().next()?.value().range() != expr.range()
        {
            return None;
        }
        direct_statement(checker, call.range())
    })?;
    if ruff_python_ast::helpers::any_over_expr(expr, Expr::is_named_expr) {
        return None;
    }
    if checker.indexer().comment_ranges().intersects(expr.range()) || !free_local(checker, name) {
        return None;
    }
    let indent = ruff_python_ast::whitespace::indentation(checker.source(), stmt)?;
    let nl = checker.stylist().line_ending().as_str();
    let mut prefix = format!("{nl}{indent}");
    let mut out = format!("{name} = {empty}");
    let flatten = key.is_none() && can_extend(generators, value);
    let (loops, item) = if flatten {
        let (last, rest) = generators.split_last()?;
        (rest, &last.iter)
    } else {
        (generators, value)
    };
    for generator in loops {
        write_generator(checker, &mut out, &mut prefix, generator, expr.range())?;
    }
    out.push_str(&prefix);
    let item = write_item(checker, &mut out, &prefix, item)?;
    if let Some(key) = key {
        write!(out, "{name}[{}] = ", render(checker, key)).ok()?;
    } else {
        let method = if flatten { "extend" } else { "append" };
        write!(out, "{name}.{method}(").ok()?;
    }
    out.push_str(&item);
    if key.is_none() {
        out.push(')');
    }
    write!(out, "{nl}{indent}").ok()?;
    Some(Fix::unsafe_edits(
        Edit::insertion(out, stmt.start()),
        [Edit::range_replacement(name.to_owned(), expr.range())],
    ))
}

fn write_generator(
    checker: &Checker<'_>,
    out: &mut String,
    prefix: &mut String,
    generator: &Comprehension,
    comprehension: TextRange,
) -> Option<()> {
    let ScopeKind::Function(func) = checker.semantic().current_scope().kind else {
        return None;
    };
    // A comprehension has its own scope. A for statement leaks its targets
    // into the function, including into reads before this statement.
    if ruff_python_ast::helpers::any_over_expr(&generator.target, |e| {
        let Expr::Name(target) = e else { return false };
        !checker.semantic().is_available(&target.id)
            || ruff_python_ast::helpers::any_over_body(
                &func.body,
                |node| matches!(node, Expr::Name(n) if n.id == target.id && !comprehension.contains_range(n.range())),
            )
    }) {
        return None;
    }
    let indent = checker.stylist().indentation().as_str();
    let raw_target = checker.slice(&generator.target);
    let target = if raw_target.contains(['\n', '\r']) {
        ruff_python_codegen::Generator::from(checker.stylist()).expr(&generator.target)
    } else {
        raw_target.to_owned()
    };
    if !generator.is_async
        && let Expr::List(list) = &generator.iter
        && let [value] = list.elts.as_slice()
        && !value.is_starred_expr()
    {
        write!(out, "{prefix}{target} = {}", render(checker, value)).ok()?;
    } else {
        let iter = render(checker, &generator.iter);
        let qualifier = if generator.is_async { "async " } else { "" };
        write!(out, "{prefix}{qualifier}for {target} in {iter}:").ok()?;
        prefix.push_str(indent);
    }
    for condition in &generator.ifs {
        write!(out, "{prefix}if {}:", render(checker, condition)).ok()?;
        prefix.push_str(indent);
    }
    Some(())
}

fn collection_loop(checker: &Checker<'_>, expr: &Expr) -> Option<Fix> {
    let name = match expr {
        Expr::ListComp(comp) if !can_extend(&comp.generators, &comp.elt) => plural(&comp.elt),
        _ => None,
    };
    expand_loop(
        checker,
        expr,
        name.as_deref().unwrap_or("found"),
        |checker, _, _, value| Some(render(checker, value)),
    )
}

fn can_extend(generators: &[Comprehension], value: &Expr) -> bool {
    let [_, .., last] = generators else {
        return false;
    };
    !last.is_async
        && last.ifs.is_empty()
        && matches!((&last.target,value),(Expr::Name(a),Expr::Name(b)) if a.id==b.id)
}

fn current_suite<'a>(
    checker: &Checker<'a>,
) -> Option<ruff_python_ast::traversal::EnclosingSuite<'a>> {
    let sem = checker.semantic();
    let stmt = sem.current_statement();
    if let Some(parent) = sem.current_statement_parent() {
        ruff_python_ast::traversal::suite(stmt, parent)
    } else {
        ruff_python_ast::traversal::EnclosingSuite::new(checker.module_body(), stmt.into())
    }
}

fn assignment(stmt: &Stmt) -> Option<(&str, &Expr)> {
    let (target, value) = match stmt {
        Stmt::Assign(a) if a.targets.len() == 1 => (&a.targets[0], a.value.as_ref()),
        Stmt::AnnAssign(a) => (a.target.as_ref(), a.value.as_deref()?),
        _ => return None,
    };
    Some((&target.as_name_expr()?.id, value))
}

fn integer(expr: &Expr, expected: u8) -> bool {
    matches!(expr,Expr::NumberLiteral(n) if matches!(&n.value,ruff_python_ast::Number::Int(i) if i.as_u8()==Some(expected)))
}

fn test_path(path: &std::path::Path) -> bool {
    path.components().any(|c| c.as_os_str() == "tests")
        || path
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .is_some_and(|s| {
                s == "conftest.py"
                    || s.ends_with("_test.py")
                    || s.starts_with("test_") && path.extension().is_some_and(|ext| ext == "py")
            })
}

fn is_direct_decorator_target(checker: &Checker<'_>, range: TextRange) -> bool {
    let decorators = match checker.semantic().current_statement() {
        Stmt::FunctionDef(func) => func.decorator_list.as_slice(),
        Stmt::ClassDef(cls) => cls.decorator_list.as_slice(),
        _ => return false,
    };
    decorators.iter().any(|dec| {
        dec.expression.range() == range
            || matches!(&dec.expression, Expr::Call(c) if c.func.range() == range)
    })
}

fn delete_decorator(checker: &Checker<'_>, dec: &ruff_python_ast::Decorator) -> Option<Fix> {
    use ruff_source_file::LineRanges;
    let source = checker.source();
    let line_start = source.line_start(dec.start());
    let line_end = source.line_end(dec.end());
    let full_end = source.full_line_end(dec.end());
    let before = &source[usize::from(line_start)..usize::from(dec.start())];
    let after = &source[usize::from(dec.end())..usize::from(line_end)];
    if !before.bytes().all(|b| matches!(b, b' ' | b'\t')) {
        return None;
    }
    if after.bytes().all(|b| matches!(b, b' ' | b'\t')) {
        Some(Fix::unsafe_edit(Edit::range_deletion(TextRange::new(
            line_start, full_end,
        ))))
    } else if after.trim_start().starts_with('#') {
        Some(Fix::unsafe_edit(Edit::range_deletion(dec.range())))
    } else {
        None
    }
}

fn definition_range(
    checker: &Checker<'_>,
    range: TextRange,
    decorators: &[ruff_python_ast::Decorator],
    name_start: ruff_text_size::TextSize,
) -> TextRange {
    use ruff_python_ast::token::TokenKind;
    if let Some(last) = decorators.last()
        && let Some(token) = checker
            .tokens()
            .in_range(TextRange::new(last.end(), name_start))
            .iter()
            .find(|t| {
                matches!(
                    t.kind(),
                    TokenKind::Def | TokenKind::Async | TokenKind::Class
                )
            })
    {
        TextRange::new(token.start(), range.end())
    } else {
        range
    }
}

fn imports_hamilton(stmt: &Stmt) -> bool {
    let hamilton = |s: &str| s == "hamilton" || s.starts_with("hamilton.");
    match stmt {
        Stmt::Import(i) => i.names.iter().any(|alias| hamilton(alias.name.as_str())),
        Stmt::ImportFrom(i) => i.level == 0 && i.module.as_deref().is_some_and(hamilton),
        _ => false,
    }
}

fn leaf_name(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(n) => Some(&n.id),
        Expr::Attribute(a) => Some(&a.attr),
        _ => None,
    }
}

// Some pure rules also cover isolated snippets with an unbound module
// name. Keep the literal diagnostic in files with a wildcard import, but
// require an unambiguous binding to recognize a differently named import.
fn module_member(checker: &Checker<'_>, func: &Expr, module: &str, member: &str) -> bool {
    let sem = checker.semantic();
    let Expr::Attribute(attr) = func else {
        return false;
    };
    if attr.attr.as_str() != member {
        return false;
    }
    let literal = matches!(attr.value.as_ref(), Expr::Name(n) if n.id == module);
    if let Expr::Name(n) = attr.value.as_ref()
        && literal
        && sem.resolve_name(n).is_none()
    {
        return true;
    }
    sem.matches_qualified_name(func, &[module, member])
        && (checker.resolves_unambiguously_to_module(func, module)
            || literal
                && sem
                    .current_scopes()
                    .any(ruff_python_semantic::Scope::uses_star_imports))
}

fn deprecation_category(expr: &Expr) -> bool {
    matches!(
        leaf_name(expr),
        Some("DeprecationWarning" | "PendingDeprecationWarning")
    )
}

fn rename_references(
    checker: &Checker<'_>,
    old: &str,
    old_range: TextRange,
    name: &str,
) -> Option<Vec<Edit>> {
    let sem = checker.semantic();
    let id = sem.current_scope().get(old)?;
    let binding = sem.binding(id);
    if binding.range() != old_range
        || !crate::edits::rename_allowed(checker, id, old, name, None, true)
    {
        return None;
    }
    Some(
        binding
            .references()
            .map(|r| Edit::range_replacement(name.to_owned(), sem.reference(r).range()))
            .collect(),
    )
}
