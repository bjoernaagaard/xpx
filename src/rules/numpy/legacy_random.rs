use super::{argument_range, has_comment, numpy_attr, suite};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    ArgOrKeyword, Expr, ExprCall, Stmt,
    visitor::{self, Visitor},
};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/legacy-random",
    name: "legacy-random",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use a local NumPy Generator instead of the legacy global random state.",
};

pub fn check(checker: &mut Checker<'_>, stmt: &Stmt) {
    if let Stmt::ImportFrom(i) = stmt
        && i.level == 0
        && i.module
            .as_ref()
            .is_some_and(|m| m.as_str() == "numpy.random")
        && i.names.iter().any(|a| {
            matches!(
                a.name.as_str(),
                "seed"
                    | "rand"
                    | "randn"
                    | "randint"
                    | "random"
                    | "random_sample"
                    | "sample"
                    | "ranf"
                    | "choice"
                    | "shuffle"
                    | "permutation"
                    | "normal"
                    | "uniform"
                    | "RandomState"
                    | "beta"
                    | "binomial"
                    | "exponential"
                    | "gamma"
                    | "poisson"
                    | "multivariate_normal"
                    | "standard_normal"
                    | "get_state"
                    | "set_state"
            )
        })
    {
        checker.report(
            &RULE,
            stmt.range(),
            "Import default_rng and draw from a local Generator instead of importing legacy random functions.",
        );
    }
}

fn sklearn(stmt: &Stmt) -> bool {
    let root = |name: &str| name.split('.').next() == Some("sklearn");
    match stmt {
        Stmt::Import(i) => i.names.iter().any(|a| root(a.name.as_str())),
        Stmt::ImportFrom(i) => i.level == 0 && i.module.as_ref().is_some_and(|m| root(m.as_str())),
        _ => false,
    }
}

fn random<'a>(checker: &Checker<'_>, c: &'a ExprCall) -> Option<&'a str> {
    let attr = c.func.as_attribute_expr()?;
    (numpy_attr(checker, &attr.value)?.attr.as_str() == "random").then_some(attr.attr.as_str())
}

fn method(name: &str) -> Option<&str> {
    match name {
        "rand" | "random" | "random_sample" | "sample" | "ranf" => Some("random"),
        "randint" => Some("integers"),
        "randn" => Some("standard_normal"),
        "beta"
        | "binomial"
        | "bytes"
        | "chisquare"
        | "choice"
        | "dirichlet"
        | "exponential"
        | "f"
        | "gamma"
        | "geometric"
        | "gumbel"
        | "hypergeometric"
        | "laplace"
        | "logistic"
        | "lognormal"
        | "logseries"
        | "multinomial"
        | "multivariate_normal"
        | "negative_binomial"
        | "noncentral_chisquare"
        | "noncentral_f"
        | "normal"
        | "pareto"
        | "permutation"
        | "poisson"
        | "power"
        | "rayleigh"
        | "shuffle"
        | "standard_cauchy"
        | "standard_exponential"
        | "standard_gamma"
        | "standard_normal"
        | "standard_t"
        | "triangular"
        | "uniform"
        | "vonmises"
        | "wald"
        | "weibull"
        | "zipf" => Some(name),
        _ => None,
    }
}

pub(super) fn call<'a>(checker: &mut Checker<'a>, c: &'a ExprCall) {
    let Some(name) = random(checker, c) else {
        return;
    };
    match name {
        "seed" => {
            let fix = migrate(checker, c);
            checker.report_full(
                &RULE,
                RULE.severity,
                c.range(),
                "Create a local Generator with numpy.random.default_rng(seed). It produces a different stream from RandomState.",
                fix,
            );
        }
        "RandomState" if !checker.module_body().iter().any(sklearn) => checker.report(
            &RULE,
            c.range(),
            "RandomState is frozen. Use default_rng and the Generator methods.",
        ),
        "get_state" | "set_state" => checker.report(
            &RULE,
            c.range(),
            "Use a Generator and its bit_generator.state instead of global random state.",
        ),
        _ if let Some(new) = method(name) => {
            let no_replace = c
                .arguments
                .find_keyword("replace")
                .is_some_and(|k| matches!(&k.value, Expr::BooleanLiteral(b) if !b.value));
            if no_replace
                && !matches!(
                    name,
                    "choice"
                        | "exponential"
                        | "rand"
                        | "random"
                        | "random_sample"
                        | "sample"
                        | "ranf"
                        | "randint"
                        | "randn"
                )
            {
                return;
            }
            let note = match new {
                "choice" if no_replace => {
                    " Sampling without replacement can avoid permuting the whole population."
                }
                "standard_normal" | "random" => " Pass the shape as one argument.",
                _ => "",
            };
            checker.report(
                &RULE,
                c.range(),
                format!("Create rng with numpy.random.default_rng and call rng.{new} instead of the global RandomState.{note}"),
            );
        }
        _ => {}
    }
}

// Only a standalone seed owns a migration. Individual draw diagnostics have no fix.
fn migrate<'a>(checker: &Checker<'a>, seed: &'a ExprCall) -> Option<Fix> {
    let semantic = checker.semantic();
    let stmt = semantic.current_statement();
    if !matches!(stmt, Stmt::Expr(e) if e.value.range() == seed.range())
        || has_comment(checker, stmt)
        || seed.arguments.len() > 1
        || seed
            .arguments
            .iter_source_order()
            .any(ArgOrKeyword::is_variadic)
    {
        return None;
    }
    let rng = ["rng", "local_rng"]
        .into_iter()
        .find(|name| semantic.is_available(name))?;
    let namespace = checker.slice(&*seed.func.as_attribute_expr()?.value);
    let start = Edit::range_replacement(
        format!(
            "{rng} = {namespace}.default_rng{}",
            checker.slice(&seed.arguments)
        ),
        stmt.range(),
    );
    let mut collector = LegacyDrawCollector {
        checker,
        rng,
        draws: Vec::new(),
        unsupported: false,
    };
    for sibling in suite(checker, stmt, semantic.current_statement_parent())?.next_siblings() {
        if matches!(sibling, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            continue;
        }
        collector.visit_stmt(sibling);
        if collector.unsupported {
            return None;
        }
    }
    let mut draws = collector.draws;
    draws.sort_unstable_by_key(Ranged::start);
    if draws.is_empty() || draws.windows(2).any(|p| p[0].end() > p[1].start()) {
        return None;
    }
    Some(Fix::unsafe_edits(start, draws))
}

struct LegacyDrawCollector<'c, 'a> {
    checker: &'c Checker<'a>,
    rng: &'static str,
    draws: Vec<Edit>,
    unsupported: bool,
}

impl<'a> Visitor<'a> for LegacyDrawCollector<'_, 'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.unsupported {
            return;
        }
        if matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            if ruff_python_ast::helpers::any_over_stmt(
                stmt,
                |e| matches!(e, Expr::Call(c) if random(self.checker, c).is_some()),
            ) {
                self.unsupported = true;
            }
            return;
        }
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.unsupported {
            return;
        }
        if matches!(expr, Expr::Lambda(_)) {
            if ruff_python_ast::helpers::any_over_expr(
                expr,
                |e| matches!(e, Expr::Call(c) if random(self.checker, c).is_some()),
            ) {
                self.unsupported = true;
            }
            return;
        }
        if matches!(expr, Expr::Name(n) if n.id.as_str() == self.rng) {
            self.unsupported = true;
            return;
        }
        if let Expr::Call(c) = expr
            && let Some(name) = random(self.checker, c)
        {
            if matches!(name, "seed" | "get_state" | "set_state" | "random_integers") {
                self.unsupported = true;
                return;
            }
            let Some(new) = method(name) else {
                return;
            };
            let Some(edit) = draw(self.checker, c, self.rng, name, new) else {
                self.unsupported = true;
                return;
            };
            self.draws.push(edit);
        }
        visitor::walk_expr(self, expr);
    }
}

fn draw(checker: &Checker<'_>, c: &ExprCall, rng: &str, name: &str, new: &str) -> Option<Edit> {
    let args = &c.arguments;
    if has_comment(checker, &*c.func) {
        return None;
    }
    if matches!(name, "rand" | "randn") {
        if !args.keywords.is_empty() || args.args.iter().any(Expr::is_starred_expr) {
            return None;
        }
        if args.len() > 1 {
            let first = argument_range(checker, args.args.first()?, args);
            let last = argument_range(checker, args.args.last()?, args);
            let shape = checker.slice(ruff_text_size::TextRange::new(first.start(), last.end()));
            if has_comment(checker, c) {
                return None;
            }
            return Some(Edit::range_replacement(
                format!("{rng}.{new}(({shape}))"),
                c.range(),
            ));
        }
    }
    Some(Edit::range_replacement(
        format!("{rng}.{new}"),
        c.func.range(),
    ))
}
