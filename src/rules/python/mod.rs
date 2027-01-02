pub mod annotations_name_in_body;
pub mod any_eq_to_in;
pub mod catch_warnings_action;
pub mod citation_outside_references;
pub mod comparison_dunder_truth_test;
pub mod comprehension_among_arguments;
pub mod comprehension_merges_dicts;
pub mod comprehension_multi_line;
pub mod comprehension_two_fors;
pub mod context_decorator_on_deferred_function;
pub mod counter_fromkeys;
pub mod counting_loop_without_counter;
pub mod deprecated_without_decorator;
pub mod dict_str_any;
pub mod dual_key_fallback;
pub mod elapsed_without_perf_counter;
pub mod elementtree_truth_value;
pub mod error_message_prefix;
pub mod exception_only_last_line;
pub mod exp_minus_one;
pub mod fallback_on_exception;
pub mod front_insert_in_loop;
pub mod front_pop_in_loop;
pub mod generic_verb_name;
pub mod gzip_fileobj_without_mode;
pub mod hasattr_probe;
pub mod id_without_newtype;
pub mod import_alias;
pub mod import_side_effect;
pub mod instance_annotations_access;
pub mod int_math_sqrt;
pub mod interpolated_key;
pub mod json_unknown_keyword;
pub mod json_without_type;
pub mod list_slice_on_iterator;
pub mod list_wrapped_dict_view;
pub mod memory_stream_truncate_without_seek;
pub mod mock_return_echo;
pub mod module_getattr_shim;
pub mod module_private_name;
pub mod monotone_product_filter;
pub mod multi_line_call_argument;
pub mod parameter_alias;
pub mod parenthesized_string_membership;
pub mod pass_through_function;
pub mod regex_flag_as_position;
pub mod repeated_block;
pub mod setdefault_without_defaultdict;
pub mod slotted_base_without_slots;
pub mod sqlite_connect_keyword_arguments;
pub mod strptime_day_without_year;
pub mod strptime_format_flag;
pub mod strptime_without_fromisoformat;
pub mod symbol_alias;
pub mod temporary_directory_discarded_owner;
pub mod toml_without_tomllib;
pub mod tuple_concat_in_loop;
pub mod unpacked_comprehension;
pub mod userdict_popitem_bypasses_override;
pub mod vague_module_name;

use std::cell::Cell;
use std::fmt::Write;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::{Truthiness, any_over_expr, extract_handled_exceptions};
use ruff_python_ast::stmt_if::if_elif_branches;
use ruff_python_ast::{
    BoolOp, CmpOp, Comprehension, ExceptHandler, Expr, ExprAttribute, ExprCall, ModModule,
    Operator, ParameterWithDefault, Parameters, Stmt, StmtFor, UnaryOp,
};
use ruff_python_semantic::{Binding, BindingId, BindingKind, Modules, ScopeKind};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::{Checker, expr_head_name};
use crate::edits::{has_class_scope_name_collision, is_unconditional_in_scope};
use crate::registry::{FixSafety, RuleMeta};
use crate::rules::{
    ambiguous_class_binding, current_suite, enclosing_suite, int_value, is_integer_literal,
    is_unshadowed_builtin, last_identifier, lists_every_argument, previous_siblings,
};

pub const RULES: &[&RuleMeta] = &[
    &annotations_name_in_body::RULE,
    &any_eq_to_in::RULE,
    &catch_warnings_action::RULE,
    &citation_outside_references::RULE,
    &comparison_dunder_truth_test::RULE,
    &comprehension_among_arguments::RULE,
    &comprehension_merges_dicts::RULE,
    &comprehension_multi_line::RULE,
    &comprehension_two_fors::RULE,
    &context_decorator_on_deferred_function::RULE,
    &counter_fromkeys::RULE,
    &counting_loop_without_counter::RULE,
    &deprecated_without_decorator::RULE,
    &dict_str_any::RULE,
    &dual_key_fallback::RULE,
    &elapsed_without_perf_counter::RULE,
    &elementtree_truth_value::RULE,
    &error_message_prefix::RULE,
    &exception_only_last_line::RULE,
    &exp_minus_one::RULE,
    &fallback_on_exception::RULE,
    &front_insert_in_loop::RULE,
    &front_pop_in_loop::RULE,
    &generic_verb_name::RULE,
    &gzip_fileobj_without_mode::RULE,
    &hasattr_probe::RULE,
    &id_without_newtype::RULE,
    &import_alias::RULE,
    &import_side_effect::RULE,
    &instance_annotations_access::RULE,
    &int_math_sqrt::RULE,
    &interpolated_key::RULE,
    &json_unknown_keyword::RULE,
    &json_without_type::RULE,
    &list_slice_on_iterator::RULE,
    &list_wrapped_dict_view::RULE,
    &memory_stream_truncate_without_seek::RULE,
    &mock_return_echo::RULE,
    &module_getattr_shim::RULE,
    &module_private_name::RULE,
    &monotone_product_filter::RULE,
    &multi_line_call_argument::RULE,
    &parameter_alias::RULE,
    &parenthesized_string_membership::RULE,
    &pass_through_function::RULE,
    &regex_flag_as_position::RULE,
    &repeated_block::RULE,
    &setdefault_without_defaultdict::RULE,
    &slotted_base_without_slots::RULE,
    &sqlite_connect_keyword_arguments::RULE,
    &strptime_day_without_year::RULE,
    &strptime_format_flag::RULE,
    &strptime_without_fromisoformat::RULE,
    &symbol_alias::RULE,
    &temporary_directory_discarded_owner::RULE,
    &toml_without_tomllib::RULE,
    &tuple_concat_in_loop::RULE,
    &unpacked_comprehension::RULE,
    &userdict_popitem_bypasses_override::RULE,
    &vague_module_name::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[
    (
        "python/pass-through-function",
        "The samples use wildcard imports or have no local callers eligible for a direct rewrite. Forwarding and deprecated wrappers with callers are tested in tests/it/python.rs.",
    ),
    (
        "python/module-private-name",
        "Both golden files contain wildcard imports. Renaming a binding could capture a wildcard export. Explicit binding rewrites are tested in tests/it/python.rs.",
    ),
    (
        "python/elapsed-without-perf-counter",
        "The star import in style.py prevents proving both time references unambiguous. The two-edit fix is exercised in tests/it/python.rs.",
    ),
    (
        "python/comprehension-multi-line",
        "Both golden examples contain comments inside the comprehension. Comment-free rewrites are tested in tests/it/python.rs.",
    ),
    (
        "python/comprehension-merges-dicts",
        "The golden comprehension contains an inline marker comment that expanding the loop would discard. A comment-free rewrite is covered in tests/it/python.rs.",
    ),
    (
        "python/unpacked-comprehension",
        "The golden sample returns the dict literal directly with an inline marker comment; expansion applies to comment-free function-local assignments and is tested in tests/it/python.rs.",
    ),
];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[
    (
        "python/import-alias",
        FixSafety::Mixed,
        "Module-level import aliases may be imported by other modules, so renaming them at module \
         scope is unsafe; local renames remain safe.",
    ),
    (
        "python/hasattr-probe",
        FixSafety::None,
        "Dropping the fallback branch can raise AttributeError when only the legacy attribute exists; advice-only.",
    ),
    (
        "python/deprecated-without-decorator",
        FixSafety::None,
        "Moving warnings.warn to @deprecated can alter warning category, stacklevel, or conditional timing; advice-only.",
    ),
    (
        "python/toml-without-tomllib",
        FixSafety::None,
        "Rewriting tomli imports can break TOML 1.1 on Python 3.13-3.14 or non-tomllib attributes; advice-only.",
    ),
    (
        "python/strptime-without-fromisoformat",
        FixSafety::None,
        "fromisoformat rejects non-zero-padded dates and accepts offsets that strptime rejects; advice-only.",
    ),
    (
        "python/counting-loop-without-counter",
        FixSafety::None,
        "Counter changes missing-key KeyError semantics and omits the post-loop variable; advice-only.",
    ),
    (
        "python/setdefault-without-defaultdict",
        FixSafety::None,
        "defaultdict changes missing-key KeyError semantics on subsequent reads; advice-only.",
    ),
];

#[inline]
pub fn check_module<'a>(checker: &mut Checker<'a>, _module: &'a ModModule) {
    citation_outside_references::check(checker);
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
    if matches!(stmt, Stmt::If(_) | Stmt::While(_) | Stmt::Assert(_))
        && checker.is_rule_enabled(&elementtree_truth_value::RULE)
    {
        elementtree_truth_value::check_stmt(checker, stmt);
    }
    match stmt {
        Stmt::ClassDef(c) => {
            if c.arguments.is_some() && checker.is_rule_enabled(&slotted_base_without_slots::RULE) {
                slotted_base_without_slots::check(checker, c);
            }
            if c.arguments.is_some()
                && checker.semantic().seen_module(Modules::COLLECTIONS)
                && checker.is_rule_enabled(&userdict_popitem_bypasses_override::RULE)
            {
                userdict_popitem_bypasses_override::check(checker, c);
            }
            if c.decorator_list.is_empty()
                && c.arguments.is_some()
                && checker.is_rule_enabled(&symbol_alias::RULE)
            {
                symbol_alias::check(checker, stmt);
            }
        }
        Stmt::Import(_) | Stmt::ImportFrom(_) => check_import(checker, stmt),
        Stmt::FunctionDef(func) => {
            if func.decorator_list.len() == 1
                && checker.is_rule_enabled(&context_decorator_on_deferred_function::RULE)
            {
                context_decorator_on_deferred_function::check(checker, func);
            }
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
        Stmt::Expr(expr)
            if expr.value.is_call_expr()
                && checker.is_rule_enabled(&memory_stream_truncate_without_seek::RULE) =>
        {
            memory_stream_truncate_without_seek::check(checker, &expr.value);
        }
        Stmt::For(loop_stmt) => check_for(checker, loop_stmt),
        Stmt::While(loop_stmt) if checker.is_rule_enabled(&front_pop_in_loop::RULE) => {
            front_pop_in_loop::check(checker, loop_stmt);
        }
        Stmt::With(with_stmt) if checker.is_rule_enabled(&catch_warnings_action::RULE) => {
            catch_warnings_action::check(checker, with_stmt);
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

fn check_import<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if checker.is_rule_enabled(&import_alias::RULE) {
        import_alias::check(checker, stmt);
    }
    if checker.is_rule_enabled(&toml_without_tomllib::RULE) {
        toml_without_tomllib::check_stmt(checker, stmt);
    }
}

fn check_for<'a>(checker: &mut Checker<'a>, loop_stmt: &'a StmtFor) {
    if checker.is_rule_enabled(&counting_loop_without_counter::RULE) {
        counting_loop_without_counter::check(checker, loop_stmt);
    }
    if checker.is_rule_enabled(&monotone_product_filter::RULE) {
        monotone_product_filter::check(checker, loop_stmt);
    }
    if checker.is_rule_enabled(&tuple_concat_in_loop::RULE) {
        tuple_concat_in_loop::check(checker, loop_stmt);
    }
}

#[inline]
pub fn check_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    match expr {
        Expr::Name(name)
            if name.id.as_str() == "__annotations__"
                && checker.is_rule_enabled(&annotations_name_in_body::RULE) =>
        {
            annotations_name_in_body::check_name(checker, name);
        }
        Expr::FString(s) if checker.is_rule_enabled(&interpolated_key::RULE) => {
            interpolated_key::check(checker, s);
        }
        Expr::ListComp(_) | Expr::SetComp(_) | Expr::Generator(_) | Expr::DictComp(_) => {
            check_comprehension(checker, expr);
        }
        Expr::Subscript(sub) => {
            if checker.is_rule_enabled(&dict_str_any::RULE) {
                dict_str_any::check(checker, sub);
            }
            if checker.is_rule_enabled(&exception_only_last_line::RULE) {
                exception_only_last_line::check(checker, sub);
            }
            if checker.is_rule_enabled(&list_slice_on_iterator::RULE) {
                list_slice_on_iterator::check(checker, sub);
            }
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
        Expr::Compare(c) => match c.ops.as_ref() {
            [ruff_python_ast::CmpOp::Is] if checker.is_rule_enabled(&parameter_alias::RULE) => {
                parameter_alias::check(checker, expr);
            }
            [ruff_python_ast::CmpOp::In | ruff_python_ast::CmpOp::NotIn] => {
                if checker.is_rule_enabled(&list_wrapped_dict_view::RULE) {
                    list_wrapped_dict_view::check(checker, c);
                }
                if matches!(c.as_single(), Some((left, _, Expr::StringLiteral(_))) if !left.is_string_literal_expr())
                    && checker.is_rule_enabled(&parenthesized_string_membership::RULE)
                {
                    parenthesized_string_membership::check(checker, c);
                }
            }
            _ => {}
        },
        Expr::UnaryOp(unary)
            if unary.op == UnaryOp::Not
                && checker.is_rule_enabled(&elementtree_truth_value::RULE) =>
        {
            elementtree_truth_value::check(checker, &unary.operand);
        }
        Expr::If(_) | Expr::BoolOp(_) => {
            if checker.is_rule_enabled(&elementtree_truth_value::RULE) {
                elementtree_truth_value::check_branch(checker, expr);
            }
            if checker.is_rule_enabled(&parameter_alias::RULE) {
                parameter_alias::check(checker, expr);
            }
            if checker.is_rule_enabled(&dual_key_fallback::RULE) {
                dual_key_fallback::check(checker, expr);
            }
        }
        Expr::BinOp(sub) if sub.op == ruff_python_ast::Operator::Sub => {
            if checker.is_rule_enabled(&elapsed_without_perf_counter::RULE) {
                elapsed_without_perf_counter::check(checker, sub);
            }
            if checker.is_rule_enabled(&exp_minus_one::RULE) {
                exp_minus_one::check(checker, sub);
            }
        }
        _ => {}
    }
}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if call.arguments.keywords.is_empty()
        && matches!(call.arguments.args.as_ref(), [Expr::Generator(_)])
        && checker.is_rule_enabled(&any_eq_to_in::RULE)
    {
        any_eq_to_in::check(checker, call);
    }
    if let ([arg], []) = (&*call.arguments.args, &*call.arguments.keywords)
        && (last_identifier(&call.func) == Some("bool")
            || call.func.is_name_expr() && checker.semantic().seen_module(Modules::BUILTINS))
        && checker.is_rule_enabled(&elementtree_truth_value::RULE)
        && is_builtin(checker, &call.func, "bool")
    {
        elementtree_truth_value::check(checker, arg);
    }
    if (last_identifier(&call.func) == Some("int")
        || call.func.is_name_expr() && checker.semantic().seen_module(Modules::BUILTINS))
        && checker.is_rule_enabled(&int_math_sqrt::RULE)
    {
        int_math_sqrt::check(checker, call);
    }
    if checker.is_rule_enabled(&multi_line_call_argument::RULE) {
        multi_line_call_argument::check(checker, call);
    }
    if checker.semantic().seen_module(Modules::RE)
        && (matches!(
            last_identifier(&call.func),
            Some(
                "search"
                    | "match"
                    | "fullmatch"
                    | "findall"
                    | "finditer"
                    | "sub"
                    | "subn"
                    | "split"
            )
        ) || call.func.is_name_expr() && !call.arguments.keywords.is_empty())
        && checker.is_rule_enabled(&regex_flag_as_position::RULE)
    {
        regex_flag_as_position::check(checker, call);
    }
    if (call.arguments.args.len() >= 4 || !call.arguments.keywords.is_empty())
        && (call.func.is_name_expr() || last_identifier(&call.func) == Some("GzipFile"))
        && checker.is_rule_enabled(&gzip_fileobj_without_mode::RULE)
    {
        gzip_fileobj_without_mode::check(checker, call);
    }
    if matches!(last_identifier(&call.func), Some("connect" | "Connection"))
        && checker.is_rule_enabled(&sqlite_connect_keyword_arguments::RULE)
    {
        sqlite_connect_keyword_arguments::check(checker, call);
    }
    if matches!(
        call.arguments.args.as_ref(),
        [first, Expr::StringLiteral(_), ..] if !first.is_starred_expr()
    ) && (call.func.is_name_expr() || last_identifier(&call.func) == Some("strptime"))
        && checker.is_rule_enabled(&strptime_day_without_year::RULE)
    {
        strptime_day_without_year::check(checker, call);
    }
    if call.arguments.keywords.is_empty()
        && matches!(
            call.arguments.args.as_ref(),
            [first, Expr::StringLiteral(_)] if !first.is_starred_expr()
        )
        && (call.func.is_name_expr() || last_identifier(&call.func) == Some("strptime"))
        && checker.is_rule_enabled(&strptime_format_flag::RULE)
    {
        strptime_format_flag::check(checker, call);
    }
    check_call_target(checker, call);
}

fn check_call_target<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if matches!(call.arguments.args.as_ref(), [Expr::Name(n), Expr::StringLiteral(_), ..] if n.id == "self")
        && checker.is_rule_enabled(&instance_annotations_access::RULE)
    {
        instance_annotations_access::check_call(checker, call);
    }
    if !call.arguments.keywords.is_empty()
        && (call.func.is_name_expr()
            || matches!(
                last_identifier(&call.func),
                Some("load" | "loads" | "dump" | "dumps")
            ))
        && checker.is_rule_enabled(&json_unknown_keyword::RULE)
    {
        json_unknown_keyword::check(checker, call);
    }
    match call.func.as_ref() {
        Expr::Attribute(a) if matches!(a.attr.as_str(), "load" | "loads") => {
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
            if a.attr.as_str() == "popitem"
                && call.arguments.is_empty()
                && checker.semantic().seen_module(Modules::COLLECTIONS)
                && checker.is_rule_enabled(&userdict_popitem_bypasses_override::RULE) =>
        {
            userdict_popitem_bypasses_override::check_call(checker, call, a);
        }
        Expr::Attribute(a)
            if a.attr.as_str() == "fromkeys"
                && checker.is_rule_enabled(&counter_fromkeys::RULE) =>
        {
            counter_fromkeys::check(checker, call, a);
        }
        Expr::Attribute(a)
            if a.attr.as_str() == "get"
                && checker.is_rule_enabled(&annotations_name_in_body::RULE) =>
        {
            annotations_name_in_body::check_call(checker, call, a);
        }
        Expr::Attribute(a)
            if a.attr.as_str() == "setdefault"
                && checker.is_rule_enabled(&setdefault_without_defaultdict::RULE) =>
        {
            setdefault_without_defaultdict::check(checker, call, a);
        }
        Expr::Attribute(a)
            if a.attr.starts_with("__")
                && checker.is_rule_enabled(&comparison_dunder_truth_test::RULE) =>
        {
            comparison_dunder_truth_test::check(checker, call, a);
        }
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    if attr.attr.as_str() == "__annotations__"
        && attr.ctx.is_load()
        && let Expr::Name(receiver) = attr.value.as_ref()
        && checker.is_rule_enabled(&instance_annotations_access::RULE)
    {
        instance_annotations_access::check(checker, receiver, attr.range(), None);
    }
    if attr.attr.as_str() == "name"
        && checker.is_rule_enabled(&temporary_directory_discarded_owner::RULE)
    {
        temporary_directory_discarded_owner::check(checker, attr);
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
    if checker.is_rule_enabled(&elementtree_truth_value::RULE) {
        elementtree_truth_value::check_comprehension(checker, expr);
    }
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
        if !lists_every_argument(&call.arguments)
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
    if let Some(key) = key
        && !is_pure_atom(key)
        && !is_pure_atom(item)
    {
        return None;
    }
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

pub(super) fn is_pure_atom(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Name(_)
            | Expr::NumberLiteral(_)
            | Expr::StringLiteral(_)
            | Expr::BytesLiteral(_)
            | Expr::BooleanLiteral(_)
            | Expr::NoneLiteral(_)
            | Expr::EllipsisLiteral(_)
    )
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
        last_identifier(expr),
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

// Bindings already carry the identifier offset. Avoid rescanning every parameter per use.
fn bound_parameter<'a>(
    params: &'a Parameters,
    binding: &Binding<'_>,
) -> Option<&'a ParameterWithDefault> {
    [&params.posonlyargs, &params.args, &params.kwonlyargs]
        .into_iter()
        .find_map(|group| {
            let index = group
                .binary_search_by_key(&binding.start(), |p| p.name().start())
                .ok()?;
            Some(&group[index])
        })
}

fn imported(checker: &Checker<'_>, expr: &Expr, module: &str) -> bool {
    let Some(id) = sole_binding(checker, expr) else {
        return false;
    };
    let binding = checker.semantic().binding(id);
    checker.resolves_unambiguously_to_module(expr, module)
        && binding.statement(checker.semantic()).is_some_and(|stmt| {
            (binding.scope != checker.semantic().scope_id || stmt.end() <= expr.start())
                && is_unconditional_in_scope(checker, binding.scope, stmt)
        })
}

fn is_builtin(checker: &Checker<'_>, expr: &Expr, name: &str) -> bool {
    is_builtin_any(checker, expr, &[name])
}

fn is_builtin_any(checker: &Checker<'_>, expr: &Expr, names: &[&str]) -> bool {
    let Some(qualified) = checker.semantic().resolve_qualified_name(expr) else {
        return false;
    };
    match qualified.segments() {
        ["", member] if names.contains(member) => {
            is_unshadowed_builtin(checker, member) && !ambiguous_class_binding(checker, expr)
        }
        ["builtins", member] if names.contains(member) => imported(checker, expr, "builtins"),
        _ => false,
    }
}

fn is_int_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let args = &call.arguments;
    args.len() <= 2
        && (args.keywords.is_empty() || args.args.len() == 1 && args.find_keyword("base").is_some())
        && lists_every_argument(args)
        && is_builtin(checker, &call.func, "int")
}

// Check only the immediate shape, even when many uses share the same initializer.
fn contradicts_int(checker: &Checker<'_>, value: &Expr) -> bool {
    match value {
        Expr::BinOp(op) => {
            op.op == Operator::Div
                || (op.op == Operator::Pow
                    && matches!(&*op.right, Expr::UnaryOp(u) if u.op == UnaryOp::USub))
        }
        Expr::UnaryOp(op) => op.operand.is_literal_expr() && !is_integer_literal(&op.operand),
        Expr::Call(call) => is_builtin(checker, &call.func, "float"),
        Expr::FString(_) | Expr::TString(_) => true,
        _ => value.is_literal_expr() && !is_integer_literal(value),
    }
}

fn sole_binding(checker: &Checker<'_>, expr: &Expr) -> Option<BindingId> {
    let head = expr_head_name(expr)?;
    let name = &head.id;
    let sem = checker.semantic();
    let id = sem.resolve_name(head)?;
    let binding = sem.binding(id);
    let scope = &sem.scopes[binding.scope];
    // A preloaded builtin or a bare declaration is not a competing assignment.
    if let Some(previous) = scope.shadowed_binding(id) {
        match sem.binding(previous).kind {
            BindingKind::Builtin => {}
            BindingKind::Annotation
                if matches!(binding.statement(sem), Some(Stmt::Assign(_)))
                    && scope.shadowed_binding(previous).is_none() => {}
            _ => return None,
        }
    }
    (sem.lookup_symbol(name).binding_id() == Some(id)
        && sem.rebinding_scopes(id).is_none()
        && !checker.externally_rebound(binding.scope, name)
        && !checker.is_shadowed_by_active_type_param(name, Some(binding.scope))
        && !has_class_scope_name_collision(sem, name)
        && !ambiguous_class_binding(checker, expr))
    .then_some(id)
}

fn elementtree_member<'a, 'src: 'a>(checker: &Checker<'src>, expr: &'a Expr) -> Option<&'a str> {
    let qualified = checker.semantic().resolve_qualified_name(expr)?;
    let ["xml", "etree", "ElementTree" | "cElementTree", member] = qualified.segments() else {
        return None;
    };
    let head = expr_head_name(expr)?;
    // Deferred method annotations can see class bindings declared after the method.
    let scope_id = checker.evaluation_scope();
    let scope = &checker.semantic().scopes[scope_id];
    let unambiguous = if scope.kind.is_class() && scope.has(&head.id) {
        checker
            .unconditional_module_import_end(expr, "xml")
            .is_some_and(|(owner, end)| owner == scope_id && end <= expr.start())
    } else {
        checker.resolves_unambiguously_to_module(expr, "xml")
    };
    (unambiguous
        && !checker
            .is_shadowed_by_active_type_param(&head.id, checker.eager_head_binding_scope(expr))
        && !ambiguous_class_binding(checker, expr))
    .then_some(*member)
}

fn elementtree_parameter(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Some(id) = sole_binding(checker, expr) else {
        return false;
    };
    let sem = checker.semantic();
    let binding = sem.binding(id);
    let ScopeKind::Function(func) = sem.scopes[binding.scope].kind else {
        return false;
    };
    let Some(annotation) =
        bound_parameter(&func.parameters, binding).and_then(ParameterWithDefault::annotation)
    else {
        return false;
    };
    let element = match annotation {
        Expr::BinOp(op) if op.op == Operator::BitOr && op.right.is_none_literal_expr() => &op.left,
        Expr::BinOp(op) if op.op == Operator::BitOr && op.left.is_none_literal_expr() => &op.right,
        _ => annotation,
    };
    let Some(parent) = sem.scopes.ancestor_ids(binding.scope).nth(1) else {
        return false;
    };
    checker.with_eval_scope(parent, || {
        elementtree_member(checker, element) == Some("Element")
    })
}

fn default_xml_parser(call: &ExprCall) -> bool {
    // XMLParser targets can return an arbitrary object from close().
    lists_every_argument(&call.arguments)
        && call
            .arguments
            .find_argument_value("parser", 1)
            .is_none_or(Expr::is_none_literal_expr)
}

#[derive(Clone, Copy)]
enum XmlOrigin {
    Element,
    Tree,
}

fn is_elementtree_element(checker: &Checker<'_>, expr: &Expr) -> bool {
    // Bound the entire proof, not just its depth: each assignment may branch again.
    xml_origin(checker, expr, XmlOrigin::Element, &Cell::new(12))
}

fn xml_origin(
    checker: &Checker<'_>,
    expr: &Expr,
    expected: XmlOrigin,
    remaining: &Cell<u8>,
) -> bool {
    let Some(next) = remaining.get().checked_sub(1) else {
        return false;
    };
    remaining.set(next);
    if let Expr::Name(name) = expr {
        let sem = checker.semantic();
        let Some(id) = sem.resolve_name(name) else {
            return false;
        };
        let binding = sem.binding(id);
        return match binding.kind {
            BindingKind::Argument => {
                matches!(expected, XmlOrigin::Element) && elementtree_parameter(checker, expr)
            }
            BindingKind::Assignment => {
                !ambiguous_class_binding(checker, expr)
                    && !sem.scopes[binding.scope].uses_star_imports()
                    && !checker.is_shadowed_by_active_type_param(&name.id, Some(binding.scope))
                    && checker.all_assignments_match(expr, |rhs| {
                        xml_origin(checker, rhs, expected, remaining)
                    })
            }
            _ => false,
        };
    }
    let Expr::Call(call) = expr else { return false };
    if matches!(expected, XmlOrigin::Element)
        && let Expr::Attribute(attr) = call.func.as_ref()
    {
        match attr.attr.as_str() {
            "find" => return xml_origin(checker, &attr.value, XmlOrigin::Element, remaining),
            "getroot" => return xml_origin(checker, &attr.value, XmlOrigin::Tree, remaining),
            _ => {}
        }
    }
    match (expected, elementtree_member(checker, &call.func)) {
        (XmlOrigin::Element, Some("Element" | "SubElement")) => true,
        (XmlOrigin::Element, Some("fromstring" | "XML")) | (XmlOrigin::Tree, Some("parse")) => {
            default_xml_parser(call)
        }
        (XmlOrigin::Tree, Some("ElementTree")) => {
            // A falsy file leaves the supplied root (even a foreign object) unchanged.
            let args = &call.arguments;
            if let Some(root) = args.find_argument_value("element", 0)
                && !root.is_none_literal_expr()
            {
                return xml_origin(checker, root, XmlOrigin::Element, remaining);
            }
            lists_every_argument(args)
                && args.find_argument_value("file", 1).is_some_and(|file| {
                    Truthiness::from_expr(file, |_| false).into_bool() != Some(false)
                })
        }
        _ => false,
    }
}

fn range_iter<'a>(checker: &Checker<'a>, binding: &Binding<'a>) -> Option<&'a Expr> {
    let sem = checker.semantic();
    let generators: &[Comprehension] = match sem.expression(binding.source?) {
        Some(Expr::ListComp(c)) => &c.generators,
        Some(Expr::SetComp(c)) => &c.generators,
        Some(Expr::DictComp(c)) => &c.generators,
        Some(Expr::Generator(c)) => &c.generators,
        _ => {
            let Stmt::For(stmt) = binding.statement(sem)? else {
                return None;
            };
            return (!stmt.is_async && stmt.target.range() == binding.range())
                .then_some(&stmt.iter);
        }
    };
    let index = generators
        .binary_search_by_key(&binding.start(), |g| g.target.start())
        .ok()?;
    let generator = &generators[index];
    (!generator.is_async && generator.target.range() == binding.range()).then_some(&generator.iter)
}

fn range_bounds<'a>(checker: &Checker<'_>, expr: &'a Expr) -> Option<(&'a Expr, Option<&'a Expr>)> {
    let call = expr.as_call_expr()?;
    let bounds = match call.arguments.args.as_ref() {
        [stop] => (stop, None),
        [start, stop] | [start, stop, _] => (stop, Some(start)),
        _ => return None,
    };
    (call.arguments.keywords.is_empty()
        && lists_every_argument(&call.arguments)
        && is_builtin(checker, &call.func, "range"))
    .then_some(bounds)
}

fn strptime_format_literal<'a>(
    checker: &Checker<'_>,
    call: &'a ExprCall,
) -> Option<&'a ruff_python_ast::ExprStringLiteral> {
    let [first, Expr::StringLiteral(fmt_lit), ..] = call.arguments.args.as_ref() else {
        return None;
    };
    if first.is_starred_expr() || !fmt_lit.value.to_str().contains('%') {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(&call.func)?;
    let root = match qualified.segments() {
        ["datetime", "datetime" | "date" | "time", "strptime"] => "datetime",
        ["time", "strptime"] => "time",
        _ => return None,
    };
    let head = expr_head_name(&call.func)?;
    let binding_scope = checker
        .semantic()
        .resolve_name(head)
        .map(|id| checker.semantic().binding(id).scope);
    (checker.resolves_unambiguously_to_module(&call.func, root)
        && !checker.is_shadowed_by_active_type_param(head.id.as_str(), binding_scope)
        && !ambiguous_class_binding(checker, &call.func))
    .then_some(fmt_lit)
}

struct StrptimeDirective<'a> {
    flags: &'a str,
    body: &'a str,
}

/// Yield `CPython` `strptime` directives split into their flag/width run (`[-_0^#]*[0-9]*`)
/// and body (`[OE]?:?.?`), skipping literal `%%`.
fn strptime_directives(fmt: &str) -> impl Iterator<Item = StrptimeDirective<'_>> {
    let bytes = fmt.as_bytes();
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < bytes.len() {
            if bytes[i] != b'%' {
                i += 1;
                continue;
            }
            if i + 1 >= bytes.len() {
                i = bytes.len();
                return None;
            }
            if bytes[i + 1] == b'%' {
                i += 2;
                continue;
            }
            i += 1;
            let flags_start = i;
            while i < bytes.len() && matches!(bytes[i], b'-' | b'_' | b'0' | b'^' | b'#') {
                i += 1;
            }
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let body_start = i;
            if i < bytes.len() && matches!(bytes[i], b'E' | b'O') {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b':' {
                i += 1;
            }
            if let Some(ch) = fmt[i..].chars().next() {
                i += ch.len_utf8();
            }
            return Some(StrptimeDirective {
                flags: &fmt[flags_start..body_start],
                body: &fmt[body_start..i],
            });
        }
        None
    })
}

fn in_try_body(checker: &Checker<'_>, range: TextRange, error: &str) -> bool {
    let sem = checker.semantic();
    let contains = |body: &[Stmt]| body.iter().any(|s| s.range().contains_range(range));
    // A handler surrounding a definition does not protect its deferred body.
    if sem.current_expressions().any(|e| match e {
        Expr::Lambda(l) => l.body.range().contains_range(range),
        Expr::Generator(g) => g
            .generators
            .first()
            .is_some_and(|c| !c.iter.range().contains_range(range)),
        _ => false,
    }) {
        return false;
    }
    sem.current_statements()
        .take_while(|stmt| !matches!(stmt, Stmt::FunctionDef(f) if contains(&f.body)))
        .any(|stmt| {
            let Stmt::Try(t) = stmt else { return false };
            contains(&t.body)
                && extract_handled_exceptions(&t.handlers)
                    .into_iter()
                    .any(|ty| is_builtin(checker, ty, error))
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VersionGuard {
    // Class/module body reads opt out of any version-dependent branch.
    Any,
    Before314,
    From315,
}

fn version_guarded(checker: &Checker<'_>, range: TextRange, guard: VersionGuard) -> bool {
    let sem = checker.semantic();
    let test = |expr: &Expr, truth| guard.matches(checker, expr, truth);
    let filtered = |generators: &[Comprehension]| {
        generators
            .iter()
            .take_while(|g| !g.iter.range().contains_range(range))
            .flat_map(|g| &g.ifs)
            .take_while(|e| !e.range().contains_range(range))
            .any(|e| test(e, true))
    };
    if sem.current_expressions().any(|e| match e {
        Expr::If(i) if !i.test.range().contains_range(range) => {
            test(&i.test, i.body.range().contains_range(range))
        }
        Expr::BoolOp(op) => op
            .values
            .iter()
            .take_while(|v| v.end() <= range.start())
            .any(|v| test(v, op.op == BoolOp::And)),
        Expr::ListComp(c) => filtered(&c.generators),
        Expr::SetComp(c) => filtered(&c.generators),
        Expr::Generator(c) => filtered(&c.generators),
        Expr::DictComp(c) => filtered(&c.generators),
        _ => false,
    }) {
        return true;
    }
    let contains = |body: &[Stmt]| body.iter().any(|s| s.range().contains_range(range));
    if sem.current_statements().any(|stmt| {
        checker.with_eval_scope(checker.guard_scope(stmt), || match stmt {
            // Reaching a later clause implies every earlier test failed.
            Stmt::If(branch) => if_elif_branches(branch)
                .take_while(|arm| arm.test.end() <= range.start())
                .any(|arm| test(arm.test, contains(arm.body))),
            Stmt::While(w) if !w.test.range().contains_range(range) => {
                test(&w.test, contains(&w.body))
            }
            Stmt::Match(m) => {
                (guard == VersionGuard::Any
                    && !m.subject.range().contains_range(range)
                    && test(&m.subject, true))
                    || m.cases.iter().any(|case| {
                        contains(&case.body) && case.guard.as_deref().is_some_and(|e| test(e, true))
                    })
            }
            _ => false,
        })
    }) {
        return true;
    }
    // A closure cannot be created if its enclosing function already exited.
    guard != VersionGuard::Any
        && sem.current_statement_ids().any(|id| {
            let Some(suite) = enclosing_suite(checker, sem.statement(id), sem.parent_statement(id))
            else {
                return false;
            };
            previous_siblings(&suite).iter().any(|stmt| {
                let Stmt::If(branch) = stmt else { return false };
                checker.with_eval_scope(checker.guard_scope(stmt), || {
                    guard.after_branch(checker, branch)
                })
            })
        })
}

fn exits(body: &[Stmt]) -> bool {
    match body.last() {
        Some(Stmt::Return(_) | Stmt::Raise(_) | Stmt::Break(_) | Stmt::Continue(_)) => true,
        Some(Stmt::With(w)) => exits(&w.body),
        Some(Stmt::If(i)) => {
            i.elif_else_clauses.last().is_some_and(|c| c.test.is_none())
                && exits(&i.body)
                && i.elif_else_clauses.iter().all(|c| exits(&c.body))
        }
        Some(Stmt::Try(t)) => {
            exits(&t.finalbody)
                || ((exits(&t.body) || exits(&t.orelse))
                    && t.handlers
                        .iter()
                        .all(|ExceptHandler::ExceptHandler(h)| exits(&h.body)))
        }
        _ => false,
    }
}

impl VersionGuard {
    fn after_branch(self, checker: &Checker<'_>, branch: &ruff_python_ast::StmtIf) -> bool {
        for arm in if_elif_branches(branch) {
            // Every path that can fall through must be safe, not just the final elif.
            if exits(arm.body) {
                if self.matches(checker, arm.test, false) {
                    return true;
                }
            } else if !self.matches(checker, arm.test, true) {
                return false;
            }
        }
        branch
            .elif_else_clauses
            .last()
            .is_some_and(|c| c.test.is_none() && exits(&c.body))
    }

    fn matches(self, checker: &Checker<'_>, expr: &Expr, truth: bool) -> bool {
        let version = |e: &Expr| is_version_info(checker, e);
        let mentions_version = |e: &Expr| {
            any_over_expr(e, |sub| {
                version(sub)
                    || checker.all_assignments_match(sub, |rhs| any_over_expr(rhs, version))
            })
        };
        if self == Self::Any {
            return mentions_version(expr);
        }
        let comparison = |e: &Expr| {
            self.comparison(checker, e, truth)
                .unwrap_or_else(|| mentions_version(e))
        };
        match expr {
            Expr::BoolOp(op) => {
                truth == (op.op == BoolOp::And)
                    && op.values.iter().any(|v| self.matches(checker, v, truth))
            }
            Expr::UnaryOp(op) if op.op == UnaryOp::Not => {
                self.matches(checker, &op.operand, !truth)
            }
            Expr::Name(_) => {
                checker.all_assignments_match(expr, |rhs| !rhs.is_bool_op_expr() && comparison(rhs))
            }
            _ => comparison(expr),
        }
    }

    // None means an unfamiliar test, not a decoded comparison in the wrong direction.
    fn comparison(self, checker: &Checker<'_>, expr: &Expr, truth: bool) -> Option<bool> {
        let (left, op, right) = expr.as_compare_expr()?.as_single()?;
        let op = if truth { *op } else { op.negate() };
        let (version, tuple, reversed) = match (left, right) {
            (v, Expr::Tuple(t)) => (v, t, false),
            (Expr::Tuple(t), v) => (v, t, true),
            _ => return None,
        };
        let width = version_width(checker, version)?;
        let [major, minor, rest @ ..] = tuple.elts.as_slice() else {
            return None;
        };
        let (major, minor) = (int_value(major)?, int_value(minor)?);
        let increasing = (self == Self::From315) != reversed;
        if !matches!(
            (op, increasing),
            (CmpOp::Gt | CmpOp::GtE, true) | (CmpOp::Lt | CmpOp::LtE, false) | (CmpOp::Eq, _)
        ) {
            return Some(false);
        }
        let strict = matches!(op, CmpOp::Gt | CmpOp::Lt);
        // A full version exceeds its (major, minor) prefix, unlike [:2].
        Some(match self {
            Self::From315 => {
                (major, minor) >= (3, 15) || (strict && width == 2 && (major, minor) == (3, 14))
            }
            Self::Before314 if (major, minor) == (3, 14) => {
                let zero_patch =
                    rest.is_empty() || matches!(rest, [patch] if int_value(patch) == Some(0));
                zero_patch && (width > tuple.elts.len() || (strict && width == tuple.elts.len()))
            }
            Self::Before314 => (major, minor) < (3, 14),
            Self::Any => false,
        })
    }
}

fn version_width(checker: &Checker<'_>, version: &Expr) -> Option<usize> {
    let (base, width) = match version {
        Expr::Subscript(sub) => {
            let slice = sub.slice.as_slice_expr()?;
            let lower = slice.lower.as_deref();
            let width = usize::try_from(int_value(slice.upper.as_deref()?)?).ok()?;
            if slice.step.is_some()
                || lower.is_some_and(|e| int_value(e) != Some(0))
                || !matches!(width, 2 | 3)
            {
                return None;
            }
            (&*sub.value, width)
        }
        _ => (version, 5),
    };
    (is_version_info(checker, base)
        || checker.all_assignments_match(base, |rhs| is_version_info(checker, rhs)))
    .then_some(width)
}

fn is_version_info(checker: &Checker<'_>, expr: &Expr) -> bool {
    checker
        .semantic()
        .matches_qualified_name(expr, &["sys", "version_info"])
        && imported(checker, expr, "sys")
}
