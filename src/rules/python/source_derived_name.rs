use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Comprehension, Expr, Parameters, Pattern, Stmt, TypeParam, TypeParams};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::FxHashSet;

use crate::checker::Checker;
use crate::config::CollectedReferences;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/source-derived-name",
    name: "source-derived-name",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Name declarations and Literal options after their purpose, not source references.",
};

const MESSAGE: &str =
    "Rename the declaration or Literal value to describe its purpose and update its uses.";

pub fn check(checker: &mut Checker<'_>) {
    if !checker.is_rule_enabled(&RULE) || !checker.config().matches_name_path(checker.path()) {
        return;
    }
    let refs = checker.config().collected_references();
    if refs.is_empty() {
        return;
    }

    let mut findings = Vec::new();
    let mut visitor = SourceNameVisitor {
        checker,
        refs,
        scopes: vec![FxHashSet::default()],
        findings: &mut findings,
    };
    visitor.visit_body(checker.module_body());

    for range in findings {
        checker.report(&RULE, range, MESSAGE);
    }
}

struct SourceNameVisitor<'a, 'b> {
    checker: &'b Checker<'a>,
    refs: &'b CollectedReferences,
    scopes: Vec<FxHashSet<&'a str>>,
    findings: &'b mut Vec<TextRange>,
}

impl<'a> SourceNameVisitor<'a, '_> {
    fn check_declaration(&mut self, name: &'a str, range: TextRange) {
        if self.refs.matches_name(name) {
            self.findings.push(range);
        }
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name);
        }
    }

    fn check_variable_binding(&mut self, name: &'a str, range: TextRange) {
        if self.scopes.last().is_some_and(|scope| scope.contains(name)) {
            return;
        }
        if self.refs.matches_name(name) {
            self.findings.push(range);
            if let Some(scope) = self.scopes.last_mut() {
                scope.insert(name);
            }
        }
    }

    fn check_target(&mut self, target: &'a Expr) {
        match target {
            Expr::Name(name) => self.check_variable_binding(name.id.as_str(), name.range()),
            Expr::Tuple(tuple) => {
                for elt in &tuple.elts {
                    self.check_target(elt);
                }
            }
            Expr::List(list) => {
                for elt in &list.elts {
                    self.check_target(elt);
                }
            }
            Expr::Starred(starred) => self.check_target(&starred.value),
            _ => {}
        }
    }

    fn check_parameters(&mut self, params: &'a Parameters) {
        for param in params {
            self.check_declaration(param.name().as_str(), param.name().range());
        }
    }

    fn check_type_params(&mut self, type_params: &'a TypeParams) {
        for param in &type_params.type_params {
            let ident = match param {
                TypeParam::TypeVar(tv) => &tv.name,
                TypeParam::TypeVarTuple(tvt) => &tvt.name,
                TypeParam::ParamSpec(ps) => &ps.name,
            };
            self.check_declaration(ident.as_str(), ident.range());
        }
    }

    fn check_literal_slice(&mut self, expr: &'a Expr) {
        match expr {
            Expr::StringLiteral(lit) => {
                if self.refs.matches_name(lit.value.to_str()) {
                    self.findings.push(lit.range());
                }
            }
            Expr::Tuple(tuple) => {
                for elt in &tuple.elts {
                    self.check_literal_slice(elt);
                }
            }
            Expr::Subscript(sub) if is_typing_literal(self.checker, &sub.value) => {
                self.check_literal_slice(&sub.slice);
            }
            _ => {}
        }
    }

    fn visit_comprehension_scope(
        &mut self,
        generators: &'a [Comprehension],
        visit_elts: impl FnOnce(&mut Self),
    ) {
        if let Some(first) = generators.first() {
            self.visit_expr(&first.iter);
        }
        self.scopes.push(FxHashSet::default());
        for (idx, comp) in generators.iter().enumerate() {
            if idx > 0 {
                self.visit_expr(&comp.iter);
            }
            self.check_target(&comp.target);
            self.visit_expr(&comp.target);
            for cond in &comp.ifs {
                self.visit_expr(cond);
            }
        }
        visit_elts(self);
        self.scopes.pop();
    }
}

impl<'a> Visitor<'a> for SourceNameVisitor<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(func) => {
                self.check_declaration(func.name.as_str(), func.name.range());
                for dec in &func.decorator_list {
                    self.visit_decorator(dec);
                }
                self.scopes.push(FxHashSet::default());
                if let Some(type_params) = &func.type_params {
                    self.check_type_params(type_params);
                    self.visit_type_params(type_params);
                }
                self.check_parameters(&func.parameters);
                self.visit_parameters(&func.parameters);
                if let Some(returns) = &func.returns {
                    self.visit_annotation(returns);
                }
                self.visit_body(&func.body);
                self.scopes.pop();
            }
            Stmt::ClassDef(cls) => {
                self.check_declaration(cls.name.as_str(), cls.name.range());
                for dec in &cls.decorator_list {
                    self.visit_decorator(dec);
                }
                if let Some(args) = &cls.arguments {
                    self.visit_arguments(args);
                }
                self.scopes.push(FxHashSet::default());
                if let Some(type_params) = &cls.type_params {
                    self.check_type_params(type_params);
                    self.visit_type_params(type_params);
                }
                self.visit_body(&cls.body);
                self.scopes.pop();
            }
            Stmt::Assign(assign) => {
                for target in &assign.targets {
                    self.check_target(target);
                }
                visitor::walk_stmt(self, stmt);
            }
            Stmt::AnnAssign(ann) => {
                self.check_target(&ann.target);
                visitor::walk_stmt(self, stmt);
            }
            Stmt::For(for_stmt) => {
                self.check_target(&for_stmt.target);
                visitor::walk_stmt(self, stmt);
            }
            Stmt::With(with_stmt) => {
                for item in &with_stmt.items {
                    if let Some(vars) = &item.optional_vars {
                        self.check_target(vars);
                    }
                }
                visitor::walk_stmt(self, stmt);
            }
            Stmt::Try(try_stmt) => {
                for handler in &try_stmt.handlers {
                    let ruff_python_ast::ExceptHandler::ExceptHandler(h) = handler;
                    if let Some(name) = &h.name {
                        self.check_variable_binding(name.as_str(), name.range());
                    }
                }
                visitor::walk_stmt(self, stmt);
            }
            Stmt::TypeAlias(alias) => {
                if let Expr::Name(name) = alias.name.as_ref() {
                    self.check_declaration(name.id.as_str(), name.range());
                }
                if let Some(type_params) = &alias.type_params {
                    self.scopes.push(FxHashSet::default());
                    self.check_type_params(type_params);
                    self.visit_type_params(type_params);
                    self.visit_expr(&alias.value);
                    self.scopes.pop();
                } else {
                    self.visit_expr(&alias.value);
                }
            }
            _ => visitor::walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Subscript(sub) => {
                if is_typing_literal(self.checker, &sub.value) {
                    self.check_literal_slice(&sub.slice);
                    return;
                }
                visitor::walk_expr(self, expr);
            }
            Expr::Named(named) => {
                self.check_target(&named.target);
                visitor::walk_expr(self, expr);
            }
            Expr::Lambda(lambda) => {
                self.scopes.push(FxHashSet::default());
                if let Some(params) = &lambda.parameters {
                    self.check_parameters(params);
                    self.visit_parameters(params);
                }
                self.visit_expr(&lambda.body);
                self.scopes.pop();
            }
            Expr::ListComp(comp) => {
                self.visit_comprehension_scope(&comp.generators, |v| v.visit_expr(&comp.elt));
            }
            Expr::SetComp(comp) => {
                self.visit_comprehension_scope(&comp.generators, |v| v.visit_expr(&comp.elt));
            }
            Expr::DictComp(comp) => {
                self.visit_comprehension_scope(&comp.generators, |v| {
                    if let Some(key) = &comp.key {
                        v.visit_expr(key);
                    }
                    v.visit_expr(&comp.value);
                });
            }
            Expr::Generator(comp) => {
                self.visit_comprehension_scope(&comp.generators, |v| v.visit_expr(&comp.elt));
            }
            _ => visitor::walk_expr(self, expr),
        }
    }

    fn visit_pattern(&mut self, pattern: &'a Pattern) {
        match pattern {
            Pattern::MatchAs(p) => {
                if let Some(name) = &p.name {
                    self.check_variable_binding(name.as_str(), name.range());
                }
            }
            Pattern::MatchStar(p) => {
                if let Some(name) = &p.name {
                    self.check_variable_binding(name.as_str(), name.range());
                }
            }
            Pattern::MatchMapping(p) => {
                if let Some(rest) = p.rest() {
                    self.check_variable_binding(rest.as_str(), rest.range());
                }
            }
            _ => {}
        }
        visitor::walk_pattern(self, pattern);
    }
}

fn is_typing_literal(checker: &Checker<'_>, expr: &Expr) -> bool {
    if checker.semantic().match_typing_expr(expr, "Literal") {
        return true;
    }
    match expr {
        Expr::Name(name) if name.id == "Literal" => checker.semantic().resolve_name(name).is_none(),
        Expr::Attribute(attr) if attr.attr.as_str() == "Literal" => {
            matches!(attr.value.as_ref(), Expr::Name(n) if matches!(n.id.as_str(), "typing" | "typing_extensions") && checker.semantic().resolve_name(n).is_none())
        }
        _ => false,
    }
}
