use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/unchecked-solver-convergence",
    name: "unchecked-solver-convergence",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Check SciPy solver convergence before reading a solution.",
};

#[cfg(feature = "typed")]
pub(crate) use typed::{check, is_solution_field};

#[cfg(feature = "typed")]
mod typed {
    use ruff_db::parsed::parsed_module;
    use ruff_db::source::{line_index, source_text};
    use ruff_python_ast::{Expr, ExprAttribute, Stmt, helpers::any_over_stmt};
    use ruff_text_size::Ranged;
    use rustc_hash::FxHashMap;
    use ty_module_resolver::file_to_module;
    use ty_python_core::definition::{Definition, DefinitionKind};
    use ty_python_semantic::types::{Type, TypeDefinition};

    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::{Evidence, EvidenceOrigin, Fact};
    use crate::types::{FileFacts, TyTypeProvider, TypeEvidence, TypeProvider, TypeUncertainty};

    pub(crate) fn is_solution_field(field: &str) -> bool {
        matches!(field, "x" | "fun" | "root" | "integral" | "y" | "sol")
    }

    pub(crate) fn check<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
        let field = attr.attr.as_str();
        if !attr.ctx.is_load() || !is_solution_field(field) {
            return;
        }
        let Some(facts) = checker.facts() else { return };
        let provider = facts.provider();
        let Some((status, evidence)) = solution_type(provider, &attr.value, field) else {
            return;
        };
        let semantic = checker.semantic();
        let body = match semantic.current_statement_parent() {
            Some(Stmt::FunctionDef(function)) => &function.body[..],
            None => checker.module_body(),
            _ => return,
        };
        let Some(call) = unchecked_call(facts, body, &attr.value) else {
            return;
        };
        let Some(origin) = solver_origin(provider, call, evidence) else {
            return;
        };
        let mut diagnostic = checker.diagnostic(&RULE, attr.range(), format!(
            "Check `.{status}` before reading `.{field}`. SciPy may return a candidate solution even when the solver fails."
        ));
        diagnostic.evidence.push(origin);
        checker.emit(diagnostic);
    }

    // Match the exact nominal instance, not a structural protocol. In particular,
    // CVXPY status and value reads belong solely to cvxpy/unchecked-solver-status.
    fn solution_type(
        provider: &TyTypeProvider<'_>,
        receiver: &Expr,
        field: &str,
    ) -> Option<(&'static str, TypeEvidence)> {
        if !matches!(provider.inferred_type(receiver)?, Type::NominalInstance(_)) {
            return None;
        }
        let (names, TypeUncertainty::None) = provider.nominal_fqns(receiver) else {
            return None;
        };
        let [class] = names.as_slice() else {
            return None;
        };
        let status = match (class.module.as_str(), class.name.as_str(), field) {
            ("scipy.optimize" | "scipy.optimize._optimize", "OptimizeResult", "x" | "fun")
            | ("scipy.integrate" | "scipy.integrate._ivp.ivp", "OdeResult", "y" | "sol")
            | ("scipy.integrate" | "scipy.integrate._bvp", "BVPResult", "x" | "y" | "sol")
            | ("scipy._lib._util", "_RichResult", "integral") => "success",
            ("scipy.optimize" | "scipy.optimize._zeros_py", "RootResults", "root") => "converged",
            _ => return None,
        };
        if provider.is_shadowed("scipy") {
            return None;
        }
        Some((status, TypeEvidence::matched_with(names, None, None)))
    }

    // Follow only ty's unique reaching assignments in the same straight-line
    // suite. Allow plain data reads, but stop on a status check or an escape
    // to any possible guard helper. Skip branches and exception paths.
    fn unchecked_call<'a>(
        facts: &FileFacts<'_, '_, 'a>,
        body: &'a [Stmt],
        read: &'a Expr,
    ) -> Option<&'a Expr> {
        let mut value = read;
        let mut aliases = FxHashMap::default();
        while let Expr::Name(name) = value {
            let definitions = facts.local_definitions(name)?;
            let [definition] = definitions.as_slice() else {
                return None;
            };
            value = facts.definition_value(*definition)?;
            if value.end() >= name.start()
                || aliases.insert(name.id.as_str(), name.range()).is_some()
            {
                return None;
            }
        }
        if !value.is_call_expr()
            || facts.provider().inferred_type(value)? != facts.provider().inferred_type(read)?
        {
            return None;
        }
        let first = body.partition_point(|stmt| stmt.end() <= value.start());
        let end = body.partition_point(|stmt| stmt.start() <= read.start());
        let statements = body.get(first..end)?;
        let last = statements.last()?;
        if !last.range().contains_range(read.range()) {
            return None;
        }
        for stmt in statements {
            match stmt {
                Stmt::Assign(assign) if matches!(assign.targets.as_slice(), [Expr::Name(_)]) => {}
                Stmt::AnnAssign(assign) if assign.target.is_name_expr() => {}
                Stmt::Expr(_) => {}
                Stmt::Return(_) if stmt.range() == last.range() => {}
                _ => return None,
            }
            let mut field_receiver = None;
            if any_over_stmt(stmt, |expr| match expr {
                Expr::Attribute(attr)
                    if attr.ctx.is_load()
                        && (is_solution_field(&attr.attr)
                            || matches!(attr.attr.as_str(), "message" | "nit" | "nfev")) =>
                {
                    field_receiver = Some(attr.value.range());
                    false
                }
                Expr::Name(name) if name.ctx.is_load() && name.start() < read.start() => {
                    field_receiver != Some(name.range())
                        && aliases
                            .get(name.id.as_str())
                            .is_some_and(|&use_site| use_site != name.range())
                }
                Expr::Lambda(_)
                | Expr::Generator(_)
                | Expr::ListComp(_)
                | Expr::DictComp(_)
                | Expr::SetComp(_)
                | Expr::BoolOp(_)
                | Expr::If(_)
                | Expr::Named(_)
                | Expr::Yield(_)
                | Expr::YieldFrom(_)
                | Expr::Await(_) => true,
                _ => false,
            }) {
                return None;
            }
        }
        Some(value)
    }

    fn called_function<'db>(
        provider: &TyTypeProvider<'db>,
        value: &Expr,
    ) -> Option<Definition<'db>> {
        let call = value.as_call_expr()?;
        let db = provider.db();
        let function @ Type::FunctionLiteral(_) = provider.inferred_type(&call.func)? else {
            return None;
        };
        let TypeDefinition::Function(definition) =
            function.definition(db, &db.program_environment())?
        else {
            return None;
        };
        Some(definition)
    }

    fn is_solver(provider: &TyTypeProvider<'_>, definition: Definition<'_>) -> bool {
        let db = provider.db();
        let Some(module) = file_to_module(db, definition.program_file(db).resolver_file(db)) else {
            return false;
        };
        let name = module.name(db).as_str();
        matches!(name, "scipy.optimize" | "scipy.integrate")
            || name.starts_with("scipy.optimize.")
            || name.starts_with("scipy.integrate.")
    }

    // A project helper might return a result it has already validated. Accept
    // one transparent wrapper only, using the same indexed module as inference.
    fn solver_origin(
        provider: &TyTypeProvider<'_>,
        call: &Expr,
        evidence: TypeEvidence,
    ) -> Option<Evidence> {
        let definition = called_function(provider, call)?;
        if is_solver(provider, definition) {
            return Some(Evidence::new(call.range(), Fact::Type(evidence)));
        }
        let db = provider.db();
        let DefinitionKind::Function(function_def) = definition.kind(db) else {
            return None;
        };
        if function_def.has_decorators() {
            return None;
        }
        let parsed = parsed_module(db, definition.python_file(db)).load(db);
        let body = &function_def.node(&parsed).body;
        let [prefix @ .., Stmt::Return(ret)] = body.as_slice() else {
            return None;
        };
        if !prefix.iter().all(|stmt| {
            matches!(
                stmt,
                Stmt::Assign(_)
                    | Stmt::AnnAssign(_)
                    | Stmt::Expr(_)
                    | Stmt::Import(_)
                    | Stmt::ImportFrom(_)
            )
        }) {
            return None;
        }
        let helper = TyTypeProvider::new(db, definition.program_file(db));
        let facts = FileFacts::new(&helper, &parsed);
        let producer = unchecked_call(&facts, body, ret.value.as_deref()?)?;
        if helper.inferred_type(producer)? != provider.inferred_type(call)?
            || !is_solver(&helper, called_function(&helper, producer)?)
        {
            return None;
        }
        let mut evidence = Evidence::new(producer.range(), Fact::Type(evidence));
        let file = definition.file(db);
        if file != provider.program_file().file(db) {
            let source = source_text(db, file);
            if source.is_notebook() {
                return None;
            }
            let index = line_index(db, file);
            evidence = evidence.with_origin(EvidenceOrigin {
                path: file.path(db).as_system_path()?.as_std_path().to_path_buf(),
                location: Some(index.line_column(producer.start(), &source)),
                end_location: Some(index.line_column(producer.end(), &source)),
                cell: None,
                cell_id: None,
            });
        }
        Some(evidence)
    }
}
