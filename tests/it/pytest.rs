use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::{FixSafety, Pack, RuleSet, Severity};

const EXPECTED_MESSAGE: &str = "pytest deprecates this scope on an instance method. Use function scope for instance state, or a class or static method for shared setup.";

fn rules(rule: &str) -> RuleSet {
    RuleSet::from_selectors(&[format!("pytest/{rule}")], &[]).unwrap()
}

fn run(source: &str) -> Vec<Diagnostic> {
    let result = xpx::check_source(
        source,
        Path::new("example.py"),
        &rules("wide-scope-instance-fixture"),
    );
    assert!(
        result.syntax_error.is_none(),
        "{source}\n{:?}",
        result.syntax_error
    );
    result.diagnostics
}

#[track_caller]
fn assert_hits(source: &str, expected_spans: &[&str]) -> Vec<Diagnostic> {
    let diags = run(source);
    let actual: Vec<&str> = diags.iter().map(|d| &source[d.range]).collect();
    assert_eq!(actual, expected_spans, "{source}\n{diags:?}");
    for diag in &diags {
        assert_eq!(diag.rule.id, "pytest/wide-scope-instance-fixture");
        assert_eq!(diag.severity, Severity::Warning);
        assert_eq!(diag.rule.fix_safety, FixSafety::None);
        assert_eq!(diag.message, EXPECTED_MESSAGE);
        assert!(diag.fix.is_none(), "rule must be diagnostic-only");
    }
    diags
}

#[track_caller]
fn assert_clean(source: &str) {
    let diags = run(source);
    assert!(
        diags.is_empty(),
        "expected clean:\n{source}\ngot: {diags:?}"
    );
}

#[test]
fn golden_fixture_spans_metadata_and_pack_registration() {
    assert_eq!(
        Pack::Pytest.meta().import_roots,
        &["pytest", "unittest", "flaky", "hypothesis"]
    );
    assert!(!Pack::Pytest.meta().every_file);
    assert!(RuleSet::from_selectors(&["pytest".to_string()], &[]).is_ok());

    let source = include_str!("../fixtures/curated/samples/pytest/wide_scope_instance_fixture.py");
    let diags = assert_hits(
        source,
        &["\"class\"", "\"module\"", "\"package\"", "\"session\""],
    );
    let lines: Vec<usize> = diags.iter().map(|d| d.location.line.get()).collect();
    assert_eq!(lines, [7, 14, 18, 22]);
}

#[test]
fn distinct_literal_multiline_control_flow_and_arg_forms() {
    let diags = assert_hits(
        r#"
from pytest import fixture
from pytest import fixture as _fx

class ExtraForms:
    @fixture(scope='module')
    def single_quoted(other):
        return 1

    @_fx(
        autouse=False,
        scope="session",
    )
    async def multiline_async(self):
        return 2

    @fixture(scope="cla" "ss")
    def concat_scope(self):
        return 3
"#,
        &["'module'", "\"session\"", "\"cla\" \"ss\""],
    );
    assert_eq!(diags[1].location.line.get(), 12);

    for source in [
        // Conditional method inside class (parent is Stmt::If, not Stmt::ClassDef)
        "import pytest\nCOND = True\nclass C:\n    if COND:\n        @pytest.fixture(scope='class')\n        def conditional(self):\n            return 1\n",
        // Case-sensitive scope, f-string, bytes literal
        "import pytest\nclass C:\n    @pytest.fixture(scope='CLASS')\n    def f(self): return 1\n",
        "import pytest\nclass C:\n    @pytest.fixture(scope=f'class')\n    def f(self): return 1\n",
        "import pytest\nclass C:\n    @pytest.fixture(scope=b'class')\n    def f(self): return 1\n",
        // Star unpacking and positional-plus-keyword forms
        "import pytest\nARGS = ()\nclass C:\n    @pytest.fixture(*ARGS, scope='class')\n    def f(self): return 1\n",
        "import pytest\nclass C:\n    @pytest.fixture(None, scope='class')\n    def f(self): return 1\n",
    ] {
        assert_clean(source);
    }
}

#[test]
fn respects_origin_shadowing_mangling_pep695_and_class_scoping() {
    // Valid hits: duplicate identical import, enclosing class shadowing skipped, own PEP 695 TP,
    // unconditional class-local import before method, function-local import before class.
    assert_hits(
        r#"
import pytest
import pytest

class Outer:
    pytest = None

    class Inner:
        @pytest.fixture(scope="class")
        def nested_cls(self):
            return 1

class OwnTypeParam:
    @pytest.fixture(scope="module")
    def method[pytest](self):
        return 1

class LocalImport:
    from pytest import fixture as local_fx

    @local_fx(scope="package")
    def state(self):
        return 1

def factory():
    from pytest import fixture as scoped_fx

    class Generated:
        @scoped_fx(scope="session")
        def state(self):
            return 1

    return Generated
"#,
        &["\"class\"", "\"module\"", "\"package\"", "\"session\""],
    );

    for source in [
        // No pytest import / relative import / other library / local function
        "class C:\n    @pytest.fixture(scope='class')\n    def f(self): return 1\n",
        "from . import pytest\nclass C:\n    @pytest.fixture(scope='class')\n    def f(self): return 1\n",
        "from .pytest import fixture\nclass C:\n    @fixture(scope='class')\n    def f(self): return 1\n",
        "import pytest\nfrom other import fixture\nclass C:\n    @fixture(scope='class')\n    def f(self): return 1\n",
        "import pytest\ndef fixture(scope='function'):\n    return lambda fn: fn\nclass C:\n    @fixture(scope='class')\n    def f(self): return 1\n",
        // Rebound alias, global/nonlocal rebind, wildcard import, late import
        "from pytest import fixture as fx\nfx = other\nclass C:\n    @fx(scope='class')\n    def f(self): return 1\n",
        "from pytest import fixture as fx\ndef swap():\n    global fx\n    fx = other\nclass C:\n    @fx(scope='class')\n    def f(self): return 1\n",
        "def outer():\n    from pytest import fixture as fx\n    def swap():\n        nonlocal fx\n        fx = other\n    class C:\n        @fx(scope='class')\n        def f(self): return 1\n",
        "from compat import *\nimport pytest\nclass C:\n    @pytest.fixture(scope='class')\n    def f(self): return 1\n",
        "class C:\n    @pytest.fixture(scope='class')\n    def f(self): return 1\nimport pytest\n",
        // Enclosing function later assignment, class-body later assignment, conditional class import
        "from pytest import fixture\ndef outer():\n    class C:\n        @fixture(scope='class')\n        def f(self): return 1\n    fixture = custom\n",
        "from pytest import fixture\nclass C:\n    @fixture(scope='class')\n    def f(self): return 1\n    fixture = custom\n",
        "import pytest\nclass C:\n    if False:\n        from pytest import fixture as fx\n    @fx(scope='class')\n    def f(self): return 1\n",
        "from pytest import fixture\nclass C:\n    def fixture(self, scope='function'):\n        return lambda fn: fn\n    @fixture(scope='class')\n    def f(self): return 1\n",
        // Class name mangling and PEP 695 shadowing
        "from pytest import fixture as __fx\n_C__fx = custom\nclass C:\n    @__fx(scope='class')\n    def f(self): return 1\n",
        "import pytest\nclass C[pytest]:\n    @pytest.fixture(scope='class')\n    def f(self): return 1\n",
        "import pytest\ndef outer[pytest]():\n    class C:\n        @pytest.fixture(scope='class')\n        def f(self): return 1\n",
    ] {
        assert_clean(source);
    }
}

#[test]
fn test_suppressed_health_check() {
    let rule_set = rules("test-suppressed-health-check");
    let path = Path::new("tests/test_sample.py");
    let source = "import hypothesis as h
from hypothesis import HealthCheck as HC, settings as cfg
@cfg(deadline=None, suppress_health_check=[HC.function_scoped_fixture], max_examples=10)
def test_a(): pass
h.settings(suppress_health_check=(h.HealthCheck.differing_executors,))
cfg(suppress_health_check={HC.differing_executors, HC.function_scoped_fixture})
cfg(suppress_health_check=[HC.function_scoped_fixture, HC.too_slow])
";
    let result = xpx::check_source(source, path, &rule_set);
    assert_eq!(result.diagnostics.len(), 4);
    let range = result.diagnostics[0].range;
    assert_eq!(
        &source[usize::from(range.start())..usize::from(range.end())],
        "suppress_health_check=[HC.function_scoped_fixture]"
    );
    assert_eq!(
        apply_fixes(source, &result.diagnostics, false),
        (source.to_owned(), 0)
    );
    let (out, applied) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(applied, 3);
    assert_eq!(
        out,
        "import hypothesis as h
from hypothesis import HealthCheck as HC, settings as cfg
@cfg(deadline=None, max_examples=10)
def test_a(): pass
h.settings()
cfg()
cfg(suppress_health_check=[HC.function_scoped_fixture, HC.too_slow])
"
    );
    let remaining = xpx::check_source(&out, path, &rule_set);
    assert_eq!(remaining.diagnostics.len(), 1);
    assert_eq!(apply_fixes(&out, &remaining.diagnostics, true).1, 0);
    assert!(
        xpx::check_source(source, Path::new("app.py"), &rule_set)
            .diagnostics
            .is_empty()
    );
}

#[test]
fn suppressed_health_check_warns_without_removing_other_checks() {
    let rule_set = rules("test-suppressed-health-check");
    for args in [
        "suppress_health_check=list(HC)",
        "suppress_health_check=HC.all()",
        "suppress_health_check=[HC.differing_executors, *others]",
        "suppress_health_check=(unknown, HC.function_scoped_fixture)",
        "suppress_health_check=[HC.function_scoped_fixture, # reason\n]",
        "*args, suppress_health_check=[HC.function_scoped_fixture]",
        "suppress_health_check=[HC.function_scoped_fixture], **kwargs",
    ] {
        let source =
            format!("from hypothesis import HealthCheck as HC, settings\nsettings({args})\n");
        let result = xpx::check_source(&source, Path::new("test_config.py"), &rule_set);
        assert_eq!(result.diagnostics.len(), 1, "{source}");
        assert!(result.diagnostics[0].fix.is_none(), "{source}");
    }
}

#[test]
fn suppressed_health_check_ignores_unrelated_and_ambiguous_calls() {
    let rule_set = rules("test-suppressed-health-check");
    for body in [
        "configure(suppress_health_check=[HealthCheck.differing_executors])",
        "class HealthCheck: function_scoped_fixture = 'custom'\nsettings(suppress_health_check=[HealthCheck.function_scoped_fixture])",
        "def f(settings): settings(suppress_health_check=[HealthCheck.differing_executors])",
        "settings = configure\nsettings(suppress_health_check=[HealthCheck.differing_executors])",
        "from compat import *\nsettings(suppress_health_check=list(HealthCheck))",
        "def f(list): settings(suppress_health_check=list(HealthCheck))",
        "def change():\n    global list\n    list = custom\ndef test(): settings(suppress_health_check=list(HealthCheck))",
        "from compat import *\ndef test():\n    from hypothesis import HealthCheck, settings\n    settings(suppress_health_check=list(HealthCheck))",
        "settings(suppress_health_check=[HealthCheck.too_slow, HealthCheck.filter_too_much])",
        "settings(suppress_health_check=checks)",
        "settings(suppress_health_check=[HealthCheck.differing_executors] if flag else [])",
        "settings(suppress_health_check=frozenset({HealthCheck.differing_executors}))",
        "settings(suppress_health_check={HealthCheck.differing_executors: True})",
        "settings(suppress_health_check=[HealthCheck.differing_executors | mask])",
        "settings(suppress_health_check=[HealthCheck.all()])",
        "settings(suppress_health_check=HealthCheck.all(1))",
        "settings(suppress_health_check=list(*HealthCheck))",
    ] {
        let source = format!("from hypothesis import HealthCheck, settings\n{body}\n");
        let result = xpx::check_source(&source, Path::new("test_config.py"), &rule_set);
        assert!(result.syntax_error.is_none(), "{source}");
        assert!(result.diagnostics.is_empty(), "{source}");
    }
}

#[test]
fn test_rerun() {
    let rule_set = rules("test-rerun");
    let test_file = Path::new("test_worker.py");
    let before = "import pytest\n@pytest.mark.flaky(reruns=3)\ndef test_worker():\n    pass\n";
    let res = xpx::check_source(before, test_file, &rule_set);
    assert_eq!(res.diagnostics.len(), 1);
    let (out, applied) = apply_fixes(before, &res.diagnostics, true);
    assert_eq!(applied, 1);
    assert_eq!(out, "import pytest\ndef test_worker():\n    pass\n");

    for src in [
        "from pytest import mark\n@mark.flaky\ndef test_a(): pass\n",
        "import pytest\npytestmark = pytest.mark.flaky(reruns=2)\n",
        "import flaky\n",
        "import flaky.flaky_decorator\n",
        "from flaky import flaky\n",
        "from flaky.utils import helper\n",
    ] {
        let res = xpx::check_source(src, test_file, &rule_set);
        assert_eq!(res.diagnostics.len(), 1, "{src}");
    }

    // Files that import no test library, and non-test files, are ignored.
    assert!(
        xpx::check_source(
            "@pytest.mark.flaky\ndef test_a(): pass\n",
            test_file,
            &rule_set
        )
        .diagnostics
        .is_empty()
    );
    assert!(
        xpx::check_source(before, Path::new("worker.py"), &rule_set)
            .diagnostics
            .is_empty()
    );
}

#[test]
fn test_skip() {
    let rule_set = rules("test-skip");
    let test_file = Path::new("tests/test_orders.py");

    let before =
        "import pytest\n@pytest.mark.skip(reason=\"fails on CI\")\ndef test_total():\n    pass\n";
    let res = xpx::check_source(before, test_file, &rule_set);
    assert_eq!(res.diagnostics.len(), 1);
    let (out, applied) = apply_fixes(before, &res.diagnostics, true);
    assert_eq!(applied, 1);
    assert_eq!(out, "import pytest\ndef test_total():\n    pass\n");

    let xfail = "import pytest\n@pytest.mark.xfail(reason=\"rounding\", strict=False)\ndef test_x():\n    pass\n";
    let res = xpx::check_source(xfail, test_file, &rule_set);
    assert_eq!(res.diagnostics.len(), 1);
    let (out, applied) = apply_fixes(xfail, &res.diagnostics, true);
    assert_eq!(applied, 1);
    assert_eq!(
        out,
        "import pytest\n@pytest.mark.xfail(reason=\"rounding\", strict=True)\ndef test_x():\n    pass\n"
    );

    for src in [
        "import unittest\n@unittest.skip('wip')\ndef test_u(): pass\n",
        "from pytest import mark\n@mark.skip\nclass TestA: pass\n",
        "import pytest\npytestmark = pytest.mark.skip(reason='all')\n",
        "import pytest\npytest.param(1, marks=pytest.mark.skip)\n",
    ] {
        let res = xpx::check_source(src, test_file, &rule_set);
        assert_eq!(res.diagnostics.len(), 1, "{src}");
    }

    for ok in [
        "import pytest\n@pytest.mark.skipif(True, reason='win')\ndef test_ok(): pass\n",
        "import pytest\n@pytest.mark.xfail(reason='strict default')\ndef test_ok2(): pass\n",
        "import pytest\n@pytest.mark.xfail(strict=True)\ndef test_ok3(): pass\n",
    ] {
        assert!(
            xpx::check_source(ok, test_file, &rule_set)
                .diagnostics
                .is_empty(),
            "{ok}"
        );
    }
    assert!(
        xpx::check_source(before, Path::new("orders.py"), &rule_set)
            .diagnostics
            .is_empty()
    );
}

#[test]
fn test_skip_resolves_marker_aliases_and_limits_unsafe_edits() {
    let rule_set = rules("test-skip");
    let path = Path::new("test_aliases.py");
    for (source, span, expected) in [
        (
            "import pytest as pt\n@pt.mark.skip(reason='wip')  # keep\ndef test_a(): pass\n",
            "@pt.mark.skip(reason='wip')",
            "import pytest as pt\n  # keep\ndef test_a(): pass\n",
        ),
        (
            "from pytest import mark as m\n@m.skip\nclass TestA: pass\n",
            "@m.skip",
            "from pytest import mark as m\nclass TestA: pass\n",
        ),
        (
            "import unittest as ut\n@ut.skip('wip')\ndef test_a(): pass\n",
            "@ut.skip('wip')",
            "import unittest as ut\ndef test_a(): pass\n",
        ),
        (
            "import pytest as pt\n@pt.mark.xfail(reason='wip', strict=False)\ndef test_a(): pass\n",
            "pt.mark.xfail(reason='wip', strict=False)",
            "import pytest as pt\n@pt.mark.xfail(reason='wip', strict=True)\ndef test_a(): pass\n",
        ),
        (
            "from pytest import mark as m\nm.xfail(strict=(False))\n",
            "m.xfail(strict=(False))",
            "from pytest import mark as m\nm.xfail(strict=(True))\n",
        ),
    ] {
        let result = xpx::check_source(source, path, &rule_set);
        assert!(result.syntax_error.is_none(), "{source}");
        assert_eq!(result.diagnostics.len(), 1, "{source}");
        let diagnostic = &result.diagnostics[0];
        assert_eq!(&source[diagnostic.range], span);
        if span.contains("xfail") {
            assert_eq!(
                diagnostic.message,
                "With strict=False an unexpected pass does not fail the run. Use strict=True to catch it."
            );
        }
        assert_eq!(
            apply_fixes(source, &result.diagnostics, false),
            (source.to_owned(), 0)
        );
        assert_eq!(
            apply_fixes(source, &result.diagnostics, true),
            (expected.to_owned(), 1)
        );
        let after = xpx::check_source(expected, path, &rule_set);
        assert!(after.syntax_error.is_none(), "{expected}");
        assert!(after.diagnostics.is_empty(), "{expected}");
        assert!(
            xpx::check_source(source, Path::new("example.py"), &rule_set)
                .diagnostics
                .is_empty(),
            "{source}"
        );
    }
}

#[test]
fn test_skip_reports_marker_loads_without_edits() {
    let source = "import pytest as pt
from pytest import mark as m
pytestmark = pt.mark.skip(reason='all')
pt.param(1, marks=m.skip)
m.skip = replacement
del m.skip
";
    let result = xpx::check_source(source, Path::new("test_suite.py"), &rules("test-skip"));
    assert!(result.syntax_error.is_none());
    let spans: Vec<_> = result
        .diagnostics
        .iter()
        .map(|d| &source[d.range])
        .collect();
    assert_eq!(spans, ["pt.mark.skip", "m.skip"]);
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()));

    // Conditional skip markers and conftest.py stay quiet.
    let cond = "import pytest\nif cond:\n    pytestmark = pytest.mark.skip(reason='env')\n";
    assert!(
        xpx::check_source(cond, Path::new("test_suite.py"), &rules("test-skip"))
            .diagnostics
            .is_empty()
    );
    assert!(
        xpx::check_source(source, Path::new("conftest.py"), &rules("test-skip"))
            .diagnostics
            .is_empty()
    );
}

#[test]
fn test_skip_ignores_lookalikes_and_ambiguous_origins() {
    let rule_set = rules("test-skip");
    let path = Path::new("test_marks.py");
    for source in [
        "@pytest.mark.skip\ndef test_a(): mark.xfail(strict=False)",
        "import unittest\n@pytest.mark.skip\ndef test_a(): mark.xfail(strict=False)",
        "import pytest\n@unittest.skip('wip')\ndef test_a(): mark.xfail(strict=False)",
        "import pytest as pt
class LocalMarks:
    def skip(self, fn): return fn
    def xfail(self, *, strict): return strict
mark = LocalMarks()
@mark.skip
def test_local(): assert mark.xfail(strict=False) is False
",
        "from pytest import mark\ndef f(mark):\n    @mark.skip\n    def test_a(): pass\n    return mark.xfail(strict=False)",
        "import pytest\npytest = local\npytest.mark.skip\npytest.mark.xfail(strict=False)",
        "import unittest\nunittest = local\n@unittest.skip('wip')\ndef test_b(): pass",
        "import pytest\nfrom other import mark\nmark.skip\nmark.xfail(strict=False)",
        "import pytest\ndef setup_module():\n    global mark\n    mark = local\ndef test_a(): mark.xfail(strict=False)",
        "from pytest import mark\ndel mark\nmark.xfail(strict=False)",
        "mark = local\nclass TestA:\n    if condition: from pytest import mark\n    @mark.skip\n    def test_a(self): pass",
        "from other import mark\nfrom pytest import mark\nmark.skip\nmark.xfail(strict=False)",
        "import hypothesis\nfrom compat import *\nmark.skip\npytest.mark.xfail(strict=False)\nunittest.skip",
        "import pytest\nfrom compat import *\n@pytest.mark.skip\ndef test_a(): pytest.mark.xfail(strict=False)",
        "import pytest\nfrom pytest import skip, xfail\nskip('wip')\nxfail(strict=False)\npytest.xfail(strict=False)",
        "import unittest\nunittest.xfail(strict=False)\nother.xfail(strict=False)\nother.mark.xfail(strict=False)",
        "import pytest\nmarks = pytest.mark\nmarks.skip\nmarks.xfail(strict=False)",
        "from pytest import mark\nmark.skipif(True)\nmark.xfail(strict=flag)\nmark.xfail(strict=0)",
    ] {
        let result = xpx::check_source(source, path, &rule_set);
        assert!(result.syntax_error.is_none(), "{source}");
        assert!(result.diagnostics.is_empty(), "{source}");
    }
}
