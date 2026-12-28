use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("dspy/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

#[test]
fn cache_disabled_in_module_variants_and_negatives() {
    let source = r"import dspy
from dspy import Module, configure_cache, context

dspy.configure_cache(enable_disk_cache=False)
with dspy.context(cache=False):
    pass

class NotDspyModule:
    def forward(self):
        dspy.configure_cache(enable_disk_cache=False)
        with dspy.context(cache=False):
            pass

class MyModule(Module):
    def forward(self, question: str):
        configure_cache(enable_memory_cache=False)
        with dspy.context(adapter=dspy.JSONAdapter(), cache=False):
            return question
        with context(cache=True):
            return question
";
    let diags = check("cache-disabled-in-module", source);
    assert_eq!(diags.len(), 2);
    assert!(diags[0].fix.is_none());
    assert!(diags[1].fix.is_some());

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("with dspy.context(adapter=dspy.JSONAdapter()):"));
    assert_eq!(check("cache-disabled-in-module", &fixed).len(), 1);
}

#[test]
fn configure_in_forward_wraps_following_statements_and_imports_dspy() {
    let example = r"import dspy

class M(dspy.Module):
    def forward(self, question: str) -> dspy.Prediction:
        dspy.configure(adapter=dspy.JSONAdapter())
        return self.predict(question=question)
";
    let diags = check("configure-in-forward", example);
    assert_eq!(diags.len(), 1);
    let (fixed, count) = apply_fixes(example, &diags, true);
    assert_eq!(count, 1);
    assert_eq!(
        fixed,
        r"import dspy

class M(dspy.Module):
    def forward(self, question: str) -> dspy.Prediction:
        with dspy.context(adapter=dspy.JSONAdapter()):
            return self.predict(question=question)
"
    );
    assert!(check("configure-in-forward", &fixed).is_empty());

    let direct = r"from dspy import configure

def forward(x):
    configure(adapter=None)
    return x

def forward_last():
    configure(adapter=None)

def not_forward():
    configure(adapter=None)
";
    let diags2 = check("configure-in-forward", direct);
    assert_eq!(diags2.len(), 1);
    let (fixed2, count2) = apply_fixes(direct, &diags2, true);
    assert_eq!(count2, 1);
    assert!(fixed2.contains("import dspy\n"));
    assert!(fixed2.contains("    with dspy.context(adapter=None):\n        return x\n"));

    let tail_only = "from dspy import configure\ndef forward():\n    configure(adapter=None)\n";
    let diags3 = check("configure-in-forward", tail_only);
    assert_eq!(diags3.len(), 1);
    assert!(diags3[0].fix.is_none());

    // Multiple configure() calls in the same block emit only the first wrapping fix per pass.
    let repeated = r"import dspy

def forward(x):
    dspy.configure(adapter=None)
    dspy.configure(lm=None)
    return x
";
    let diags4 = check("configure-in-forward", repeated);
    assert_eq!(diags4.len(), 2);
    assert!(diags4[0].fix.is_some());
    assert!(diags4[1].fix.is_none());
}

#[test]
fn deprecated_field_args_withholds_safe_fix_for_side_effects() {
    let source = r#"import dspy

class Sig(dspy.Signature):
    a: str = dspy.OutputField(prefix=register(), desc="Side effect")
    b: str = dspy.InputField(parser=(p := make_parser()), desc="Walrus")
"#;
    let diags = check("deprecated-field-args", source);
    assert_eq!(diags.len(), 2);
    assert!(diags[0].fix.is_none());
    assert!(diags[1].fix.is_none());
}

#[test]
fn deprecated_field_args_removes_all_three_safely() {
    let source = r#"import dspy

class Sig(dspy.Signature):
    a: str = dspy.OutputField(prefix="Answer:", desc="Short factual answer")
    b: str = dspy.InputField(prefix="Q:", format=str, parser=str, desc="All three")
    c: str = dspy.OutputField(desc="Clean")
"#;
    let diags = check("deprecated-field-args", source);
    assert_eq!(diags.len(), 2);

    let mut current = source.to_string();
    for _ in 0..5 {
        let d = check("deprecated-field-args", &current);
        let (next, applied) = apply_fixes(&current, &d, false);
        if applied == 0 {
            break;
        }
        current = next;
    }
    assert!(current.contains(r#"a: str = dspy.OutputField(desc="Short factual answer")"#));
    assert!(current.contains(r#"b: str = dspy.InputField(desc="All three")"#));
    assert!(check("deprecated-field-args", &current).is_empty());
}

#[test]
fn deprecated_react_v2_attr_safe_and_direct_diagnostic_only() {
    let source = r#"import dspy as ds
from dspy import ReActV2

a = ds.ReActV2("question -> answer", tools=[search])
b = ReActV2("question -> answer", tools=[search])
"#;
    let diags = check("deprecated-react-v2", source);
    assert_eq!(diags.len(), 2);
    assert!(diags[0].fix.is_some());
    assert!(diags[1].fix.is_none());

    let (fixed, count) = apply_fixes(source, &diags, false);
    assert_eq!(count, 1);
    assert!(fixed.contains(r#"a = ds.ReAct("question -> answer", tools=[search])"#));
}

#[test]
fn deprecated_signature_optimizer_adds_import_when_needed() {
    let source = r"from dspy import SignatureOptimizer

optimizer = SignatureOptimizer(metric=exact_match)

def shadowed(dspy):
    return SignatureOptimizer(metric=exact_match)
";
    let diags = check("deprecated-signature-optimizer", source);
    assert_eq!(diags.len(), 2);
    assert!(diags[0].fix.is_some());
    assert!(diags[1].fix.is_none());

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("import dspy\n"));
    assert!(fixed.contains("optimizer = dspy.COPRO(metric=exact_match)"));
}

#[test]
fn deprecated_two_step_adapter_handles_positional_kwarg_and_splats() {
    let source = r"from dspy import TwoStepAdapter

a = TwoStepAdapter(extraction_lm)
b = TwoStepAdapter(extraction_lm, callbacks=[cb])
c = TwoStepAdapter(extraction_model=extraction_lm, callbacks=[cb])
d = TwoStepAdapter()
e = TwoStepAdapter(*args)
f = TwoStepAdapter(**kwargs)
g = TwoStepAdapter((extraction_lm))
";
    let diags = check("deprecated-two-step-adapter", source);
    assert_eq!(diags.len(), 7);
    assert!(diags[4].fix.is_none());
    assert!(diags[5].fix.is_none());
    assert!(diags[6].fix.is_none());

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 4);
    assert!(fixed.contains("import dspy\n"));
    assert!(fixed.contains("a = dspy.JSONAdapter()\n"));
    assert!(fixed.contains("b = dspy.JSONAdapter(callbacks=[cb])\n"));
    assert!(fixed.contains("c = dspy.JSONAdapter(callbacks=[cb])\n"));
    assert!(fixed.contains("d = dspy.JSONAdapter()\n"));
}

#[test]
fn direct_forward_call_distinguishes_dspy_and_helper_receivers() {
    let source = r#"import dspy

class MyMod(dspy.Module):
    def __init__(self):
        self.respond = dspy.Predict("q -> a")
        self.runtime = BridgeRuntime()

    def __call__(self, q):
        return self.forward(question=q)

    def forward(self, question):
        a = self.respond.forward(question=question)
        b = self.respond.forward(question)
        c = self.runtime.forward(question=question)
        d = super().forward(question=question)
        e = (self.respond).forward(question=question)
        return a, b, c, d, e
"#;
    let diags = check("direct-forward-call", source);
    assert_eq!(diags.len(), 3);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 3);
    assert!(fixed.contains("a = self.respond(question=question)"));
    assert!(fixed.contains("b = self.respond(question)"));
    assert!(fixed.contains("c = self.runtime.forward(question=question)"));
    assert!(fixed.contains("d = super().forward(question=question)"));
    assert!(fixed.contains("e = (self.respond)(question=question)"));
    assert!(check("direct-forward-call", &fixed).is_empty());
}

#[test]
fn gepa_mipro_eval_and_react_rules_and_fixes() {
    let gepa = r#"import dspy
a = dspy.GEPA(metric=m, auto="light", track_best_outputs=True)
b = dspy.GEPA(metric=m, track_stats=False, track_best_outputs=True)
c = dspy.GEPA(metric=m, track_stats=True, track_best_outputs=True)
"#;
    let (gepa_fixed, gepa_count) = apply_fixes(
        gepa,
        &check("gepa-track-best-outputs-without-stats", gepa),
        true,
    );
    assert_eq!(gepa_count, 2);
    assert!(gepa_fixed.contains(
        r#"a = dspy.GEPA(metric=m, auto="light", track_best_outputs=True, track_stats=True)"#
    ));
    assert!(
        gepa_fixed.contains("b = dspy.GEPA(metric=m, track_stats=True, track_best_outputs=True)")
    );
    assert!(check("gepa-track-best-outputs-without-stats", &gepa_fixed).is_empty());

    let mipro = r#"import dspy
a = dspy.MIPROv2(metric=score, auto="fast")
b = dspy.MIPROv2(metric=score, auto="light")
c = dspy.MIPROv2(metric=score, auto=None)
"#;
    let (mipro_fixed, mipro_count) =
        apply_fixes(mipro, &check("mipro-v2-invalid-auto", mipro), true);
    assert_eq!(mipro_count, 1);
    assert!(mipro_fixed.contains(r#"a = dspy.MIPROv2(metric=score, auto="medium")"#));
    assert!(check("mipro-v2-invalid-auto", &mipro_fixed).is_empty());

    let eval_src = r"import dspy
a = dspy.Evaluate(devset=devset, metric=metric)
b = dspy.Evaluate(devset=devset, **opts)
c = dspy.Evaluate(devset=devset, num_threads=4)
";
    let (eval_fixed, eval_count) =
        apply_fixes(eval_src, &check("single-threaded-eval", eval_src), true);
    assert_eq!(eval_count, 1);
    assert!(eval_fixed.contains("a = dspy.Evaluate(devset=devset, metric=metric, num_threads=8)"));
    assert!(check("single-threaded-eval", &eval_fixed).is_empty());

    let react_src = r#"import dspy
a = dspy.ReAct("question -> answer", tools=[search_tool])
b = dspy.ReAct("question -> answer", **opts)
c = dspy.ReAct("question -> answer", tools=[search_tool], max_iters=6)
"#;
    let (react_fixed, react_count) =
        apply_fixes(react_src, &check("unbounded-react-iters", react_src), true);
    assert_eq!(react_count, 1);
    assert!(
        react_fixed
            .contains(r#"a = dspy.ReAct("question -> answer", tools=[search_tool], max_iters=10)"#)
    );
    assert!(check("unbounded-react-iters", &react_fixed).is_empty());
}
