use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::is_docstring_stmt;
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::traversal::{EnclosingSuite, suite};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{
    Comprehension, Expr, ExprCall, Parameters, Stmt, StmtClassDef, StmtFunctionDef,
};
use ruff_python_semantic::ScopeId;
use ruff_python_trivia::indentation_at_offset;
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextRange};

use super::{
    append_keyword, is_unseeded_run, numpy_random_member, pymoo_path, statement_separator,
};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/numpy-seed-ignored",
    name: "numpy-seed-ignored",
    pack: Pack::Pymoo,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Seed a run with the seed of minimize, not with NumPy's global generator.",
};

const SEED: &str = "np.random.seed does not fix a pymoo run since 0.6.1.6, because pymoo draws \
                    from its own generator. Two runs after np.random.seed(1) returned different \
                    fronts. Pass seed to minimize.";

const DRAW: &str = "This operator draws from NumPy's global generator, which seed does not \
                    control since pymoo 0.6.1.6. Two runs with seed=1 returned different results. \
                    Add random_state=None to the parameters of _do and draw from random_state, as \
                    in random_state.random(size).";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(member) = numpy_random_member(checker, &call.func) else {
        return;
    };
    if member == "seed" {
        check_seed(checker, call);
    } else if is_global_draw(member)
        && let Some(method) = enclosing_operator_method(checker)
    {
        let fix = draw_from_random_state(checker, call, member, method);
        checker.report_full(&RULE, RULE.severity, call.range(), DRAW, fix);
    }
}

/// Returns `true` for a function of `numpy.random` that draws from the global generator.
fn is_global_draw(member: &str) -> bool {
    // A class, such as `RandomState` or `SeedSequence`, holds its own state.
    !member.starts_with(|first: char| first.is_ascii_uppercase())
        && !matches!(
            member,
            "seed"
                | "default_rng"
                | "get_state"
                | "set_state"
                | "get_bit_generator"
                | "set_bit_generator"
        )
}

fn is_operator(checker: &Checker<'_>, class: &StmtClassDef) -> bool {
    class.bases().iter().any(|base| {
        pymoo_path(checker, base).is_some_and(|path| {
            matches!(
                path.segments(),
                ["pymoo", "core", _, "Sampling" | "Crossover" | "Mutation"]
            )
        })
    })
}

/// The `_do` of an operator, if the current node is in it and in no function inside it.
fn enclosing_operator_method<'a>(checker: &Checker<'a>) -> Option<&'a StmtFunctionDef> {
    let semantic = checker.semantic();
    let method = semantic
        .current_statements()
        .find_map(Stmt::as_function_def_stmt)
        .filter(|function| function.name.as_str() == "_do")?;
    semantic
        .current_statements()
        .filter_map(Stmt::as_class_def_stmt)
        .any(|class| is_operator(checker, class))
        .then_some(method)
}

/// The runs without a seed in a file, functions with their own `np.random.seed`, and whether
/// something else needs the seed of `NumPy`.
struct SeedUses<'c, 'a> {
    checker: &'c Checker<'a>,
    unseeded_runs: Vec<&'a ExprCall>,
    seeded_functions: Vec<TextRange>,
    has_other_draw: bool,
    in_operator: bool,
    in_operator_method: bool,
    enclosing_function: Option<TextRange>,
}

fn body_span(body: &[Stmt]) -> Option<TextRange> {
    Some(TextRange::new(body.first()?.start(), body.last()?.end()))
}

impl<'a> Visitor<'a> for SeedUses<'_, 'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        let outer = (
            self.in_operator,
            self.in_operator_method,
            self.enclosing_function,
        );
        match stmt {
            Stmt::ClassDef(class) => {
                self.in_operator |= is_operator(self.checker, class);
                visitor::walk_stmt(self, stmt);
            }
            Stmt::FunctionDef(function) => {
                // Decorators, parameter defaults, and annotations execute in the enclosing scope.
                for dec in &function.decorator_list {
                    self.visit_decorator(dec);
                }
                if let Some(type_params) = &function.type_params {
                    self.visit_type_params(type_params);
                }
                self.visit_parameters(&function.parameters);
                if let Some(returns) = &function.returns {
                    self.visit_annotation(returns);
                }
                self.in_operator_method = self.in_operator && function.name.as_str() == "_do";
                self.enclosing_function = body_span(&function.body);
                self.visit_body(&function.body);
            }
            _ => visitor::walk_stmt(self, stmt),
        }
        (
            self.in_operator,
            self.in_operator_method,
            self.enclosing_function,
        ) = outer;
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Call(call) = expr {
            if is_unseeded_run(self.checker, call) {
                self.unseeded_runs.push(call);
            }
            let member = numpy_random_member(self.checker, &call.func);
            if member == Some("seed")
                && let Some(func_range) = self.enclosing_function
                && !self.seeded_functions.contains(&func_range)
            {
                self.seeded_functions.push(func_range);
            }
            self.has_other_draw |= !self.in_operator_method && member.is_some_and(is_global_draw);
        }
        visitor::walk_expr(self, expr);
    }
}

fn check_seed<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let mut uses = SeedUses {
        checker,
        unseeded_runs: Vec::new(),
        seeded_functions: Vec::new(),
        has_other_draw: false,
        in_operator: false,
        in_operator_method: false,
        enclosing_function: None,
    };
    uses.visit_body(checker.module_body());
    if uses.unseeded_runs.is_empty() {
        return;
    }
    let fix = seed_runs(checker, call, &uses);
    checker.report_full(&RULE, RULE.severity, call.range(), SEED, fix);
}

/// Give the number to every run in the function or file of the seed, and drop the call(s) that
/// seed `NumPy` if nothing else in the file draws from it.
///
/// When a scope contains multiple fixable `np.random.seed(N)` statements with the same integer
/// literal, only the first one emits an atomic fix covering all unseeded runs and all matching
/// seed deletions in that scope.
fn seed_runs<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    uses: &SeedUses<'_, 'a>,
) -> Option<Fix> {
    let semantic = checker.semantic();
    let stmt = semantic.current_statement();
    let seed_text = fixable_seed_literal(checker, stmt, call)?;
    let keyword = format!("seed={seed_text}");
    let function = semantic
        .current_statements()
        .find_map(Stmt::as_function_def_stmt);
    let (scope_stmt, scope_body) = semantic
        .current_statements()
        .find_map(|s| match s {
            Stmt::FunctionDef(f) => Some((Some(s), f.body.as_slice())),
            Stmt::ClassDef(c) => Some((Some(s), c.body.as_slice())),
            _ => None,
        })
        .unwrap_or((None, checker.module_body()));

    let mut matching_seeds = MatchingSeeds {
        checker,
        seed_text,
        parent_stack: scope_stmt.into_iter().collect(),
        seeds: Vec::new(),
    };
    matching_seeds.visit_body(scope_body);
    let (first_stmt, _) = matching_seeds.seeds.first()?;
    if first_stmt.range() != stmt.range() {
        return None;
    }

    let own_function_range = function.and_then(|f| body_span(&f.body));
    let mut edits = uses
        .unseeded_runs
        .iter()
        .filter(|run| {
            own_function_range.is_none_or(|r| r.contains_range(run.range()))
                && !uses.seeded_functions.iter().any(|&seeded_fn| {
                    Some(seeded_fn) != own_function_range
                        && own_function_range.is_none_or(|outer| outer.contains_range(seeded_fn))
                        && seeded_fn.contains_range(run.range())
                })
        })
        .map(|run| append_keyword(checker, &run.arguments, &keyword))
        .collect::<Option<Vec<Edit>>>()?
        .into_iter();
    let first = edits.next()?;
    let deletions: Vec<Edit> = if uses.has_other_draw {
        Vec::new()
    } else {
        matching_seeds
            .seeds
            .iter()
            .map(|&(seed_stmt, parent)| delete_seed(checker, seed_stmt, parent))
            .collect()
    };
    Some(Fix::unsafe_edits(first, edits.chain(deletions)))
}

fn fixable_seed_literal<'a>(
    checker: &Checker<'a>,
    stmt: &Stmt,
    call: &ExprCall,
) -> Option<&'a str> {
    if !matches!(stmt, Stmt::Expr(statement) if statement.value.range() == call.range())
        || call.arguments.len() != 1
    {
        return None;
    }
    let seed = call
        .arguments
        .find_argument_value("seed", 0)
        .filter(|seed| matches!(seed, Expr::NumberLiteral(number) if number.value.is_int()))?;
    Some(checker.slice(seed))
}

struct MatchingSeeds<'c, 'a> {
    checker: &'c Checker<'a>,
    seed_text: &'a str,
    parent_stack: Vec<&'a Stmt>,
    seeds: Vec<(&'a Stmt, Option<&'a Stmt>)>,
}

impl<'a> StatementVisitor<'a> for MatchingSeeds<'_, 'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            return;
        }
        if let Stmt::Expr(expr_stmt) = stmt
            && let Expr::Call(call) = &*expr_stmt.value
            && numpy_random_member(self.checker, &call.func) == Some("seed")
            && fixable_seed_literal(self.checker, stmt, call) == Some(self.seed_text)
        {
            self.seeds.push((stmt, self.parent_stack.last().copied()));
            return;
        }
        self.parent_stack.push(stmt);
        walk_stmt(self, stmt);
        self.parent_stack.pop();
    }
}

/// Delete the statement, or write `pass` where a block or a line needs a statement.
fn delete_seed(checker: &Checker<'_>, stmt: &Stmt, parent: Option<&Stmt>) -> Edit {
    let source = checker.source();
    let block = match parent {
        Some(parent) => suite(stmt, parent),
        None => EnclosingSuite::new(checker.module_body(), stmt.into()),
    };
    // One pass can delete every seed of a block.
    let empties_block = block.is_none_or(|block| {
        block.iter().all(|sibling| {
            matches!(
                sibling,
                Stmt::Expr(statement) if matches!(
                    &*statement.value,
                    Expr::Call(call) if numpy_random_member(checker, &call.func) == Some("seed")
                )
            )
        })
    });
    if empties_block
        || indentation_at_offset(stmt.start(), source).is_none()
        || checker.indexer().in_multi_statement_line(stmt, source)
    {
        return Edit::range_replacement("pass".to_owned(), stmt.range());
    }
    let line = source.full_lines_range(stmt.range());
    // A comment after the statement stays on its line.
    Edit::range_deletion(if checker.indexer().comment_ranges().intersects(line) {
        stmt.range()
    } else {
        line
    })
}

/// Draw from the generator that pymoo passes to `_do`, or from a new one on a pymoo release that
/// passes none.
///
/// When `_do` contains multiple fixable draws, the first fixable draw emits one atomic fix that
/// introduces `random_state` / `rng` once and rewrites every fixable draw in the method.
fn draw_from_random_state<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    member: &str,
    method: &'a StmtFunctionDef,
) -> Option<Fix> {
    let first_statement = method.body.iter().find(|stmt| !is_docstring_stmt(stmt))?;
    let method_scope = checker.scope_id_for_range(method.range())?;
    // Ruff's `is_available` treats deleted or exception-bound names as available, so also reject
    // any existing `rng` binding in the method or active scope.
    if !checker.semantic().is_available("rng")
        || checker.semantic().scopes[method_scope].has("rng")
        || checker.semantic().scopes[checker.semantic().scope_id].has("rng")
    {
        return None;
    }
    let param_edit = if method.parameters.includes("random_state") {
        None
    } else {
        if has_global_or_nonlocal(method, "random_state") {
            return None;
        }
        Some(add_random_state(&method.parameters)?)
    };

    // Confirm this call is itself fixable before scanning the enclosing method.
    draw_call_edits(checker, call, member, method, first_statement)?;

    let mut collector = MethodDraws {
        checker,
        method,
        first_statement,
        target_range: call.range(),
        found_earlier: false,
        scope_id: method_scope,
        draws: Vec::new(),
    };
    collector.visit_body(&method.body);

    if collector.found_earlier {
        return None;
    }
    let (first_range, module, _) = collector.draws.first()?;
    if *first_range != call.range() {
        return None;
    }

    let init_rng = Edit::insertion(
        format!(
            "rng = {module}.default_rng() if random_state is None else random_state{}",
            statement_separator(checker, first_statement)
        ),
        first_statement.start(),
    );
    let mut rest: Vec<Edit> = Vec::new();
    if let Some(edit) = param_edit {
        rest.push(edit);
    }
    for (_, _, call_edits) in collector.draws {
        rest.extend(call_edits);
    }
    Some(Fix::unsafe_edits(init_rng, rest))
}

struct MethodDraws<'c, 'a> {
    checker: &'c Checker<'a>,
    method: &'a StmtFunctionDef,
    first_statement: &'a Stmt,
    target_range: TextRange,
    found_earlier: bool,
    scope_id: ScopeId,
    draws: Vec<(TextRange, &'a str, Vec<Edit>)>,
}

impl<'a> MethodDraws<'_, 'a> {
    fn visit_in_child_scope(&mut self, range: TextRange, f: impl FnOnce(&mut Self)) {
        let Some(child_scope) = self.checker.scope_id_for_range(range) else {
            return;
        };
        let prev_scope = self.scope_id;
        self.scope_id = child_scope;
        f(self);
        self.scope_id = prev_scope;
    }

    fn visit_comprehension(
        &mut self,
        range: TextRange,
        generators: &'a [Comprehension],
        body: impl FnOnce(&mut Self),
    ) {
        let Some((first, rest)) = generators.split_first() else {
            return;
        };
        // Python evaluates the outermost comprehension iterable in the enclosing scope.
        self.visit_expr(&first.iter);
        if self.found_earlier {
            return;
        }
        self.visit_in_child_scope(range, |this| {
            this.visit_expr(&first.target);
            for cond in &first.ifs {
                this.visit_expr(cond);
            }
            for generator in rest {
                this.visit_expr(&generator.iter);
                this.visit_expr(&generator.target);
                for cond in &generator.ifs {
                    this.visit_expr(cond);
                }
            }
            body(this);
        });
    }
}

impl<'a> Visitor<'a> for MethodDraws<'_, 'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.found_earlier {
            return;
        }
        match stmt {
            Stmt::FunctionDef(_) => {}
            Stmt::ClassDef(cls) => {
                for dec in &cls.decorator_list {
                    self.visit_decorator(dec);
                }
                if let Some(type_params) = &cls.type_params {
                    self.visit_type_params(type_params);
                }
                if let Some(args) = &cls.arguments {
                    self.visit_arguments(args);
                }
                self.visit_in_child_scope(cls.range(), |this| this.visit_body(&cls.body));
            }
            _ => visitor::walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.found_earlier {
            return;
        }
        match expr {
            Expr::Lambda(lambda) => {
                if let Some(params) = &lambda.parameters {
                    // Lambda parameter defaults evaluate in the enclosing scope.
                    for param in params {
                        if let Some(default) = param.default() {
                            self.visit_expr(default);
                        }
                    }
                    if self.found_earlier {
                        return;
                    }
                }
                self.visit_in_child_scope(lambda.range(), |this| this.visit_expr(&lambda.body));
                return;
            }
            Expr::ListComp(comp) => {
                self.visit_comprehension(comp.range(), &comp.generators, |this| {
                    this.visit_expr(&comp.elt);
                });
                return;
            }
            Expr::SetComp(comp) => {
                self.visit_comprehension(comp.range(), &comp.generators, |this| {
                    this.visit_expr(&comp.elt);
                });
                return;
            }
            Expr::Generator(gen_expr) => {
                self.visit_comprehension(gen_expr.range(), &gen_expr.generators, |this| {
                    this.visit_expr(&gen_expr.elt);
                });
                return;
            }
            Expr::DictComp(comp) => {
                self.visit_comprehension(comp.range(), &comp.generators, |this| {
                    if let Some(key) = &comp.key {
                        this.visit_expr(key);
                    }
                    this.visit_expr(&comp.value);
                });
                return;
            }
            Expr::Call(call)
                if self
                    .checker
                    .semantic()
                    .is_available_in_scope("rng", self.scope_id)
                    && !self.checker.semantic().scopes[self.scope_id].has("rng")
                    && let Some(member) = self.checker.with_eval_scope(self.scope_id, || {
                        numpy_random_member(self.checker, &call.func)
                    })
                    && is_global_draw(member)
                    && let Some((module, edits)) =
                        self.checker.with_eval_scope(self.scope_id, || {
                            draw_call_edits(
                                self.checker,
                                call,
                                member,
                                self.method,
                                self.first_statement,
                            )
                        }) =>
            {
                if self.draws.is_empty() && call.range() != self.target_range {
                    self.found_earlier = true;
                    return;
                }
                self.draws.push((call.range(), module, edits));
            }
            _ => {}
        }
        visitor::walk_expr(self, expr);
    }
}

fn draw_call_edits<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    member: &str,
    method: &StmtFunctionDef,
    first_statement: &Stmt,
) -> Option<(&'a str, Vec<Edit>)> {
    let Expr::Attribute(function) = &*call.func else {
        return None;
    };
    let module = checker.slice(&*function.value);
    if module.contains(['\n', '\r'])
        || call.start() < first_statement.start()
        || root_bound_inside_method(checker, &function.value, method)
    {
        return None;
    }
    let takes_dimensions = matches!(member, "rand" | "randn") && !call.arguments.is_empty();
    if takes_dimensions
        && (!call.arguments.keywords.is_empty()
            || call.arguments.args.iter().any(Expr::is_starred_expr))
    {
        return None;
    }
    let mut replacement = format!("rng.{}", generator_method(member)?);
    if checker
        .tokens()
        .before(function.start())
        .last()
        .is_some_and(|t| t.end() == function.start() && t.kind().is_keyword())
    {
        replacement.insert(0, ' ');
    }
    let mut edits = vec![Edit::range_replacement(replacement, function.range())];
    if takes_dimensions {
        // These two take each dimension as an argument, and a generator takes one shape.
        let dimensions = call.arguments.inner_range();
        edits.push(Edit::insertion("(".to_owned(), dimensions.start()));
        edits.push(Edit::insertion(")".to_owned(), dimensions.end()));
    }
    Some((module, edits))
}

fn root_bound_inside_method(
    checker: &Checker<'_>,
    mut expr: &Expr,
    method: &StmtFunctionDef,
) -> bool {
    while let Expr::Attribute(attr) = expr {
        expr = &attr.value;
    }
    let Some(name) = expr.as_name_expr() else {
        return true;
    };
    let semantic = checker.semantic();
    semantic
        .resolve_name(name)
        .is_some_and(|id| method.range().contains_range(semantic.binding(id).range))
}

fn has_global_or_nonlocal(method: &StmtFunctionDef, target: &str) -> bool {
    struct ScopeDeclFinder<'a> {
        target: &'a str,
        found: bool,
    }
    impl<'a> StatementVisitor<'a> for ScopeDeclFinder<'_> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            if self.found {
                return;
            }
            match stmt {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                Stmt::Global(g) if g.names.iter().any(|n| n.as_str() == self.target) => {
                    self.found = true;
                }
                Stmt::Nonlocal(n) if n.names.iter().any(|n| n.as_str() == self.target) => {
                    self.found = true;
                }
                _ => walk_stmt(self, stmt),
            }
        }
    }
    let mut finder = ScopeDeclFinder {
        target,
        found: false,
    };
    finder.visit_body(&method.body);
    finder.found
}

/// The method of `numpy.random.Generator` that draws what the global function draws.
fn generator_method(member: &str) -> Option<&str> {
    match member {
        "rand" | "random_sample" | "ranf" | "sample" => Some("random"),
        "randn" => Some("standard_normal"),
        "randint" => Some("integers"),
        "random_integers" => None,
        _ => Some(member),
    }
}

fn add_random_state(parameters: &Parameters) -> Option<Edit> {
    if let Some(kwarg) = &parameters.kwarg {
        return Some(Edit::insertion(
            "random_state=None, ".to_owned(),
            kwarg.start(),
        ));
    }
    // A parameter before `/` has no name for the caller.
    if parameters.args.is_empty() && parameters.vararg.is_none() && parameters.kwonlyargs.is_empty()
    {
        return None;
    }
    let last = parameters.iter().last()?;
    Some(Edit::insertion(
        ", random_state=None".to_owned(),
        last.end(),
    ))
}
