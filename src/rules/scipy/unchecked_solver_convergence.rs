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
    use ruff_db::source::source_text;
    use ruff_python_ast::{
        Expr, ExprAttribute, Stmt,
        helpers::{any_over_expr, any_over_stmt},
        traversal::suite,
    };
    use ruff_text_size::Ranged;
    use rustc_hash::FxHashSet;
    use ty_module_resolver::file_to_module;
    use ty_python_core::definition::{Definition, DefinitionKind};
    use ty_python_semantic::types::{Type, TypeDefinition};

    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::{Evidence, Fact};
    use crate::types::provider::evidence_origin;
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
        if semantic
            .current_statements()
            .take_while(|stmt| !stmt.is_function_def_stmt())
            .any(Stmt::is_try_stmt)
        {
            return;
        }
        let enclosing;
        let body = match semantic.current_statement_parent() {
            Some(parent @ (Stmt::FunctionDef(_) | Stmt::With(_) | Stmt::For(_) | Stmt::If(_))) => {
                let Some(found) = suite(semantic.current_statement(), parent) else {
                    return;
                };
                enclosing = found;
                &enclosing[..]
            }
            None => checker.module_body(),
            _ => return,
        };
        let Some(following) = enclosing_continuations(checker) else {
            return;
        };
        let Some(call) = unchecked_call(facts, body, &following, &attr.value) else {
            return;
        };
        let Some(origin) = solver_origin(provider, call, field, evidence) else {
            return;
        };
        let mut diagnostic = checker.diagnostic(&RULE, attr.range(), format!(
            "Check `.{status}` before reading `.{field}`. SciPy may return a candidate solution even when the solver fails."
        ));
        diagnostic.evidence.push(origin);
        checker.emit(diagnostic);
    }

    // A check after a with, loop or branch still sees the same locals. Follow
    // only the statements after each enclosing block, never its other arms.
    fn enclosing_continuations<'a>(checker: &Checker<'a>) -> Option<Vec<&'a [Stmt]>> {
        let mut following = Vec::new();
        let mut parents = checker.semantic().current_statements().skip(1);
        let mut block = parents.next();
        while let Some(stmt @ (Stmt::With(_) | Stmt::If(_) | Stmt::For(_) | Stmt::While(_))) = block
        {
            block = parents.next();
            let siblings = if let Some(parent) = block {
                suite(stmt, parent)?.next_siblings()
            } else {
                let module = checker.module_body();
                &module[module.partition_point(|s| s.start() <= stmt.start())..]
            };
            following.push(siblings);
        }
        Some(following)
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
        let module = class.module.as_str();
        let optimize = module == "scipy.optimize" || module.starts_with("scipy.optimize.");
        let integrate = module == "scipy.integrate" || module.starts_with("scipy.integrate.");
        let status = match (class.name.as_str(), field) {
            (
                "OptimizeResult"
                | "_OptimizeResult"
                | "_MinimizeScalarResult"
                | "_OptimizeResultHighs"
                | "_CobylaResult",
                "x" | "fun",
            ) if optimize => "success",
            ("RootResults", "root") if optimize => "converged",
            ("OdeResult", "y" | "sol")
            | ("BVPResult", "x" | "y" | "sol")
            | ("_TanhSinhResult", "integral")
                if integrate =>
            {
                "success"
            }
            ("_RichResult", "integral") if module == "scipy._lib._util" => "success",
            _ => return None,
        };
        if provider.is_shadowed("scipy") {
            return None;
        }
        Some((status, TypeEvidence::matched_with(names, None, None)))
    }

    // Ty determines the exact producer; scan forward from that assignment to
    // see all aliases, including those not used to spell the solution read.
    fn unchecked_call<'a>(
        facts: &FileFacts<'_, '_, 'a>,
        body: &[Stmt],
        following: &[&[Stmt]],
        read: &'a Expr,
    ) -> Option<&'a Expr> {
        let mut value = read;
        while let Expr::Name(name) = value {
            let definitions = facts.local_definitions(name)?;
            let [definition] = definitions.as_slice() else {
                return None;
            };
            value = facts.definition_value(*definition)?;
            if value.end() >= name.start() {
                return None;
            }
        }
        if !value.is_call_expr()
            || facts.provider().inferred_type(value)? != facts.provider().inferred_type(read)?
        {
            return None;
        }
        let first = body.partition_point(|stmt| stmt.end() <= value.start());
        let statements = body.get(first..)?;
        let producer = statements.first()?;
        if !producer.range().contains_range(value.range()) {
            return None;
        }
        let mut aliases = FxHashSet::default();
        if value.range() != read.range() {
            let (target, rhs) = assignment(producer)?;
            if rhs.range() != value.range() {
                return None;
            }
            aliases.insert(target);
        }

        // Include the whole consuming statement and subsequent checks: callers
        // often unpack the solution before returning it alongside its status.
        for stmt in statements
            .iter()
            .chain(following.iter().flat_map(|suite| suite.iter()))
        {
            if stmt.start() <= read.start()
                && !matches!(
                    stmt,
                    Stmt::Assign(_)
                        | Stmt::AnnAssign(_)
                        | Stmt::AugAssign(_)
                        | Stmt::Expr(_)
                        | Stmt::Return(_)
                )
            {
                return None;
            }
            if stmt.start() > producer.start()
                && let Some((target, rhs)) = assignment(stmt)
                && rhs
                    .as_name_expr()
                    .is_some_and(|name| aliases.contains(name.id.as_str()))
            {
                aliases.insert(target);
                continue;
            }
            if guarded_or_escaped(stmt, value, read, &aliases) {
                return None;
            }
            if stmt.start() > producer.start()
                && let Some((target, _)) = assignment(stmt)
            {
                aliases.remove(target);
            }
            if matches!(stmt, Stmt::Return(_) | Stmt::Raise(_)) {
                return (stmt.end() >= read.end()).then_some(value);
            }
            if aliases.is_empty() {
                break;
            }
        }
        Some(value)
    }

    fn assignment(stmt: &Stmt) -> Option<(&str, &Expr)> {
        let (target, value) = match stmt {
            Stmt::Assign(assign) => {
                let [target] = assign.targets.as_slice() else {
                    return None;
                };
                (target, &*assign.value)
            }
            Stmt::AnnAssign(assign) => (&*assign.target, assign.value.as_deref()?),
            _ => return None,
        };
        Some((target.as_name_expr()?.id.as_str(), value))
    }

    fn is_data_field(field: &str) -> bool {
        is_solution_field(field)
            || matches!(
                field,
                "message"
                    | "nit"
                    | "nfev"
                    | "njev"
                    | "nhev"
                    | "nlu"
                    | "jac"
                    | "hess"
                    | "hess_inv"
                    | "grad"
                    | "cost"
                    | "active_mask"
                    | "t"
                    | "t_events"
                    | "y_events"
                    | "yp"
                    | "p"
                    | "iterations"
                    | "function_calls"
                    | "method"
            )
    }

    // Only simple data attributes are known not to check convergence. Passing
    // the whole object anywhere (including a return) may delegate validation.
    fn guarded_or_escaped(
        stmt: &Stmt,
        producer: &Expr,
        read: &Expr,
        aliases: &FxHashSet<&str>,
    ) -> bool {
        let mut data_receiver = None;
        any_over_stmt(stmt, |expr| {
            if producer.range().contains_range(expr.range()) {
                return false;
            }
            match expr {
                Expr::Attribute(attr) if attr.ctx.is_load() && is_data_field(&attr.attr) => {
                    data_receiver = Some(attr.value.range());
                    false
                }
                Expr::Name(name) => {
                    name.ctx.is_load()
                        && name.range() != read.range()
                        && data_receiver != Some(name.range())
                        && aliases.contains(name.id.as_str())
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
                | Expr::Await(_) => {
                    expr.range().contains_range(read.range())
                        || any_over_expr(expr, |nested| {
                            nested
                                .as_name_expr()
                                .is_some_and(|name| aliases.contains(name.id.as_str()))
                        })
                }
                _ => false,
            }
        })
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
        // OptimizeResult is also used for non-iterative APIs such as
        // isotonic_regression and quadratic_assignment, which have no success.
        let Some(function) = definition.name(db) else {
            return false;
        };
        if name == "scipy.optimize" || name.starts_with("scipy.optimize.") {
            matches!(
                function.as_str(),
                "minimize"
                    | "minimize_scalar"
                    | "root"
                    | "root_scalar"
                    | "least_squares"
                    | "lsq_linear"
                    | "linprog"
                    | "milp"
                    | "differential_evolution"
                    | "dual_annealing"
                    | "shgo"
                    | "direct"
                    | "basinhopping"
            )
        } else {
            (name == "scipy.integrate" || name.starts_with("scipy.integrate."))
                && matches!(function.as_str(), "solve_ivp" | "solve_bvp" | "tanhsinh")
        }
    }

    // A project helper might return a result it has already validated. Accept
    // one transparent wrapper only, using the same indexed module as inference.
    fn solver_origin(
        provider: &TyTypeProvider<'_>,
        call: &Expr,
        field: &str,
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
        let producer = unchecked_call(&facts, body, &[], ret.value.as_deref()?)?;
        // Installed SciPy stubs specialize OptimizeResult per solver. Require
        // a known nominal result before checking the wrapper's wider annotation.
        let (_, evidence) = solution_type(&helper, producer, field)?;
        if !is_solver(&helper, called_function(&helper, producer)?)
            || !helper.inferred_type(producer)?.is_assignable_to(
                db,
                &db.program_environment(),
                provider.inferred_type(call)?,
            )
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
            evidence = evidence.with_origin(evidence_origin(db, file, producer.range())?);
        }
        Some(evidence)
    }
}
