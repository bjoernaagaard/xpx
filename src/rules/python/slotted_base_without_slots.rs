use std::fmt::Write;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::is_docstring_stmt;
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::whitespace::indentation;
use ruff_python_ast::{Decorator, Expr, ExprName, Stmt, StmtClassDef};
use ruff_source_file::LineRanges;
use ruff_text_size::Ranged;
use rustc_hash::FxHashSet;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/slotted-base-without-slots",
    name: "slotted-base-without-slots",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Declare __slots__ on subclasses of slotted classes so instances do not gain a __dict__.",
};

pub fn check<'a>(checker: &mut Checker<'a>, cls: &'a StmtClassDef) {
    let Some(base_expr) = single_plain_base(cls) else {
        return;
    };
    if assigns_slots(cls)
        || has_dataclass_or_attrs_decorator(&cls.decorator_list)
        || body_uses_dict_escape(&cls.body)
    {
        return;
    }

    let Some(inherited_slots) = slotted_chain_without_dict(checker, base_expr) else {
        return;
    };

    let base_name = base_expr.id.as_str();
    let span = super::definition_range(checker, cls.range(), &cls.decorator_list, cls.name.start());
    let message = format!(
        "{base_name} has __slots__, but this subclass does not, so its instances get a __dict__ again and the saving of {base_name} is lost. Add __slots__ with the names of the fields this class adds, or __slots__ = () when it adds none."
    );
    let fix = slots_fix(checker, cls, &inherited_slots);
    checker.report_full(&RULE, RULE.severity, span, message, fix);
}

fn single_plain_base(cls: &StmtClassDef) -> Option<&ExprName> {
    let args = cls.arguments.as_deref()?;
    if !args.keywords.is_empty() {
        return None;
    }
    let [Expr::Name(base)] = args.args.as_ref() else {
        return None;
    };
    Some(base)
}

fn slots_assignment_rhs(cls: &StmtClassDef) -> Option<&Expr> {
    for stmt in &cls.body {
        match stmt {
            Stmt::Assign(assign) => {
                if assign
                    .targets
                    .iter()
                    .any(|t| matches!(t, Expr::Name(n) if n.id == "__slots__"))
                {
                    return Some(&assign.value);
                }
            }
            Stmt::AnnAssign(ann) => {
                if matches!(ann.target.as_ref(), Expr::Name(n) if n.id == "__slots__") {
                    return ann.value.as_deref();
                }
            }
            _ => {}
        }
    }
    None
}

fn assigns_slots(cls: &StmtClassDef) -> bool {
    slots_assignment_rhs(cls).is_some()
}

fn slots_without_dict(cls: &StmtClassDef) -> Option<Vec<&str>> {
    let rhs = slots_assignment_rhs(cls)?;
    let mut strings = Vec::new();
    collect_strings(rhs, &mut strings);
    if strings.iter().any(|s| s.contains("__dict__")) {
        return None;
    }
    Some(strings)
}

fn collect_strings<'a>(expr: &'a Expr, out: &mut Vec<&'a str>) {
    struct StringCollector<'a, 'b>(&'b mut Vec<&'a str>);
    impl<'a> Visitor<'a> for StringCollector<'a, '_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if let Expr::StringLiteral(lit) = expr {
                self.0.push(lit.value.to_str());
            } else {
                visitor::walk_expr(self, expr);
            }
        }
    }
    let mut collector = StringCollector(out);
    collector.visit_expr(expr);
}

fn has_dataclass_or_attrs_decorator(decorators: &[Decorator]) -> bool {
    decorators.iter().any(|dec| {
        let target = match &dec.expression {
            Expr::Call(call) => call.func.as_ref(),
            other => other,
        };
        match target {
            Expr::Name(name) => is_dataclass_or_attrs_name(name.id.as_str()),
            Expr::Attribute(attr) => {
                is_dataclass_or_attrs_name(attr.attr.as_str())
                    && matches!(
                        attr.value.as_ref(),
                        Expr::Name(n) if matches!(n.id.as_str(), "dataclasses" | "attr" | "attrs")
                    )
            }
            _ => false,
        }
    })
}

fn is_dataclass_or_attrs_name(name: &str) -> bool {
    matches!(
        name,
        "dataclass" | "define" | "frozen" | "mutable" | "s" | "attrs"
    )
}

fn body_uses_dict_escape(body: &[Stmt]) -> bool {
    struct EscapeFinder(bool);
    impl<'a> Visitor<'a> for EscapeFinder {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.0 {
                return;
            }
            match expr {
                Expr::Name(name)
                    if matches!(name.id.as_str(), "__dict__" | "vars" | "cached_property") =>
                {
                    self.0 = true;
                }
                Expr::Attribute(attr)
                    if matches!(attr.attr.as_str(), "__dict__" | "vars" | "cached_property") =>
                {
                    self.0 = true;
                }
                _ => visitor::walk_expr(self, expr),
            }
        }
    }
    let mut finder = EscapeFinder(false);
    finder.visit_body(body);
    finder.0
}

fn bases_without_dict(cls: &StmtClassDef) -> bool {
    let Some(args) = cls.arguments.as_deref() else {
        return true;
    };
    if !args.keywords.is_empty() {
        return false;
    }
    args.args.iter().all(is_dictless_base_expr)
}

fn is_dictless_base_expr(expr: &Expr) -> bool {
    match expr {
        Expr::Name(name) => matches!(name.id.as_str(), "object" | "ABC"),
        Expr::Attribute(attr) => {
            attr.attr.as_str() == "ABC"
                && matches!(attr.value.as_ref(), Expr::Name(n) if n.id == "abc")
        }
        Expr::Subscript(sub) => match sub.value.as_ref() {
            Expr::Name(name) => name.id == "Generic",
            Expr::Attribute(attr) => {
                attr.attr.as_str() == "Generic"
                    && matches!(attr.value.as_ref(), Expr::Name(n) if n.id == "typing")
            }
            _ => false,
        },
        _ => false,
    }
}

fn slotted_chain_without_dict<'a>(
    checker: &Checker<'a>,
    base_expr: &'a ExprName,
) -> Option<FxHashSet<&'a str>> {
    let sem = checker.semantic();
    let mut inherited = FxHashSet::default();
    let mut visited = FxHashSet::default();
    let mut current_binding_id = sem.resolve_name(base_expr)?;
    let mut current_name = base_expr.id.as_str();

    while visited.insert(current_binding_id) {
        let binding = sem.binding(current_binding_id);
        if sem.scopes[binding.scope].get_all(current_name).count() != 1
            || sem.rebinding_scopes(current_binding_id).is_some()
        {
            return None;
        }
        let Some(Stmt::ClassDef(base_cls)) = binding.statement(sem) else {
            return None;
        };
        let slots = slots_without_dict(base_cls)?;
        inherited.extend(slots);
        if bases_without_dict(base_cls) {
            return Some(inherited);
        }
        let next_base = single_plain_base(base_cls)?;
        current_name = next_base.id.as_str();
        current_binding_id = sem
            .lookup_symbol_in_scope(current_name, binding.scope, false)
            .binding_id()?;
    }
    None
}

fn slots_fix(
    checker: &Checker<'_>,
    cls: &StmtClassDef,
    inherited_slots: &FxHashSet<&str>,
) -> Option<Fix> {
    let first_stmt = cls.body.first()?;
    let source = checker.source();

    let new_fields = collect_new_self_fields(cls, inherited_slots)?;
    let slots_stmt = format_slots_assignment(&new_fields);

    // Handle `class Sub(Base): pass` (either single-line or multi-line with pass-only body).
    if let [Stmt::Pass(pass_stmt)] = cls.body.as_slice() {
        return Some(Fix::unsafe_edit(Edit::range_replacement(
            slots_stmt,
            pass_stmt.range(),
        )));
    }

    // Refuse single-line multi-statement class bodies.
    if first_stmt.start() < source.line_end(cls.start()) {
        return None;
    }

    let anchor_idx = usize::from(is_docstring_stmt(first_stmt));
    let indent = indentation(source, first_stmt)?;
    let nl = checker.stylist().line_ending().as_str();

    if let Some(target_stmt) = cls.body.get(anchor_idx) {
        let target_start = source.line_start(target_stmt.start());
        let extra_blank = if matches!(target_stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            nl
        } else {
            ""
        };
        let insertion = format!("{indent}{slots_stmt}{nl}{extra_blank}");
        Some(Fix::unsafe_edit(Edit::insertion(insertion, target_start)))
    } else {
        // Docstring-only body.
        let insert_at = source.full_line_end(first_stmt.end());
        let needs_nl = !source[..usize::from(insert_at)].ends_with('\n');
        let prefix = if needs_nl { nl } else { "" };
        let insertion = format!("{prefix}{indent}{slots_stmt}{nl}");
        Some(Fix::unsafe_edit(Edit::insertion(insertion, insert_at)))
    }
}

fn collect_class_bindings(body: &[Stmt]) -> FxHashSet<&str> {
    fn record_names<'a>(target: &'a Expr, out: &mut FxHashSet<&'a str>) {
        match target {
            Expr::Name(n) => {
                out.insert(n.id.as_str());
            }
            Expr::Tuple(t) => {
                for elt in &t.elts {
                    record_names(elt, out);
                }
            }
            Expr::List(l) => {
                for elt in &l.elts {
                    record_names(elt, out);
                }
            }
            Expr::Starred(s) => record_names(&s.value, out),
            _ => {}
        }
    }

    let mut bindings = FxHashSet::default();
    for stmt in body {
        match stmt {
            Stmt::FunctionDef(f) => {
                bindings.insert(f.name.as_str());
            }
            Stmt::ClassDef(c) => {
                bindings.insert(c.name.as_str());
            }
            Stmt::Assign(a) => {
                for target in &a.targets {
                    record_names(target, &mut bindings);
                }
            }
            Stmt::AnnAssign(a) if a.value.is_some() => {
                record_names(&a.target, &mut bindings);
            }
            Stmt::AugAssign(a) => {
                record_names(&a.target, &mut bindings);
            }
            Stmt::Import(imp) => {
                for alias in &imp.names {
                    let bound = alias.asname.as_ref().map_or_else(
                        || alias.name.as_str().split('.').next().unwrap_or(""),
                        |a| a.as_str(),
                    );
                    if !bound.is_empty() {
                        bindings.insert(bound);
                    }
                }
            }
            Stmt::ImportFrom(imp) => {
                for alias in &imp.names {
                    if alias.name.as_str() != "*" {
                        let bound = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
                        bindings.insert(bound);
                    }
                }
            }
            _ => {}
        }
    }
    bindings
}

fn collect_new_self_fields<'a>(
    cls: &'a StmtClassDef,
    inherited: &FxHashSet<&str>,
) -> Option<Vec<&'a str>> {
    let class_bindings = collect_class_bindings(&cls.body);

    let mut fields = Vec::new();
    let mut seen = FxHashSet::default();
    for stmt in &cls.body {
        let Stmt::FunctionDef(method) = stmt else {
            continue;
        };
        let Some(first_param) = method
            .parameters
            .posonlyargs
            .first()
            .or_else(|| method.parameters.args.first())
        else {
            continue;
        };
        let self_name = first_param.parameter.name.as_str();
        if collect_self_attr_assigns(
            &method.body,
            self_name,
            inherited,
            &class_bindings,
            &mut seen,
            &mut fields,
        ) {
            return None;
        }
    }
    Some(fields)
}

fn collect_self_attr_assigns<'a>(
    body: &'a [Stmt],
    self_name: &str,
    inherited: &FxHashSet<&str>,
    class_bindings: &FxHashSet<&str>,
    seen: &mut FxHashSet<&'a str>,
    out: &mut Vec<&'a str>,
) -> bool {
    struct SelfAttrFinder<'a, 'b> {
        self_name: &'b str,
        inherited: &'b FxHashSet<&'b str>,
        class_bindings: &'b FxHashSet<&'b str>,
        seen: &'b mut FxHashSet<&'a str>,
        out: &'b mut Vec<&'a str>,
        conflict: bool,
    }

    impl<'a> SelfAttrFinder<'a, '_> {
        fn record_target(&mut self, target: &'a Expr) {
            if self.conflict {
                return;
            }
            match target {
                Expr::Attribute(attr) if matches!(attr.value.as_ref(), Expr::Name(n) if n.id.as_str() == self.self_name) =>
                {
                    let name = attr.attr.as_str();
                    let is_dunder = name.starts_with("__") && name.ends_with("__");
                    if is_dunder || self.inherited.contains(name) {
                        return;
                    }
                    if self.class_bindings.contains(name) {
                        self.conflict = true;
                        return;
                    }
                    if self.seen.insert(name) {
                        self.out.push(name);
                    }
                }
                Expr::Tuple(t) => {
                    for elt in &t.elts {
                        self.record_target(elt);
                    }
                }
                Expr::List(l) => {
                    for elt in &l.elts {
                        self.record_target(elt);
                    }
                }
                _ => {}
            }
        }
    }

    impl<'a> StatementVisitor<'a> for SelfAttrFinder<'a, '_> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            if self.conflict {
                return;
            }
            match stmt {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                Stmt::Assign(assign) => {
                    for target in &assign.targets {
                        self.record_target(target);
                    }
                }
                Stmt::AnnAssign(ann) => self.record_target(&ann.target),
                Stmt::AugAssign(aug) => self.record_target(&aug.target),
                _ => walk_stmt(self, stmt),
            }
        }
    }

    let mut finder = SelfAttrFinder {
        self_name,
        inherited,
        class_bindings,
        seen,
        out,
        conflict: false,
    };
    finder.visit_body(body);
    finder.conflict
}

fn format_slots_assignment(fields: &[&str]) -> String {
    match fields {
        [] => "__slots__ = ()".to_owned(),
        [only] => format!("__slots__ = (\"{only}\",)"),
        many => {
            let mut out = String::from("__slots__ = (");
            for (idx, field) in many.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                let _ = write!(out, "\"{field}\"");
            }
            out.push(')');
            out
        }
    }
}
