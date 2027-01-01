use std::path::Path;

use xpx::diagnostic::Diagnostic;
use xpx::registry::{FixSafety, Pack, RuleSet, Severity};

const EXPECTED_MESSAGE: &str = "pytest deprecates this scope on an instance method. Use function scope for instance state, or a class or static method for shared setup.";

fn run(source: &str) -> Vec<Diagnostic> {
    let rules =
        RuleSet::from_selectors(&["pytest/wide-scope-instance-fixture".to_string()], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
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
fn pack_registration_and_positive_spans_with_aliases() {
    assert_eq!(Pack::Pytest.meta().import_roots, &["pytest"]);
    assert!(!Pack::Pytest.meta().every_file);
    assert!(RuleSet::from_selectors(&["pytest".to_string()], &[]).is_ok());

    let diags = assert_hits(
        r#"
import pytest
import pytest as pt
from pytest import fixture
from pytest import fixture as fx
from pytest import fixture as _fx

class Base:
    @pt.fixture(scope="class")
    def state(self):
        self.token = 7
        return 7

class TestValues(Base):
    @pytest.fixture(scope='module', autouse=True)
    def download_all(self):
        return True

    @fx(scope="package")
    def pkg_state(other):
        return 1

    @_fx(
        autouse=False,
        scope="session",
    )
    async def session_state(self):
        return 2

    @fixture(scope="cla" "ss")
    def concat_scope(self):
        return 3
"#,
        &[
            "\"class\"",
            "'module'",
            "\"package\"",
            "\"session\"",
            "\"cla\" \"ss\"",
        ],
    );
    assert_eq!(diags[3].location.line.get(), 25);
}

#[test]
fn excludes_non_instance_methods_extra_decorators_unpacking_and_other_scopes() {
    for source in [
        // Top-level, nested in method, nested in control flow inside class
        "import pytest\n@pytest.fixture(scope='class')\ndef top():\n    return 1\n",
        "import pytest\nclass C:\n    def m(self):\n        @pytest.fixture(scope='class')\n        def inner(self):\n            return 1\n",
        "import pytest\nCOND = True\nclass C:\n    if COND:\n        @pytest.fixture(scope='class')\n        def conditional(self):\n            return 1\n",
        // Omitted, function, wrong-case, non-literal, f-string, bytes scopes
        "import pytest\nclass C:\n    @pytest.fixture\n    def f(self): return 1\n",
        "import pytest\nclass C:\n    @pytest.fixture()\n    def f(self): return 1\n",
        "import pytest\nclass C:\n    @pytest.fixture(scope='function')\n    def f(self): return 1\n",
        "import pytest\nclass C:\n    @pytest.fixture(scope='CLASS')\n    def f(self): return 1\n",
        "import pytest\nSCOPE = 'class'\nclass C:\n    @pytest.fixture(scope=SCOPE)\n    def f(self): return 1\n",
        "import pytest\ndef pick(name, cfg): return 'module'\nclass C:\n    @pytest.fixture(scope=pick)\n    def f(self): return 1\n",
        "import pytest\nclass C:\n    @pytest.fixture(scope=f'class')\n    def f(self): return 1\n",
        "import pytest\nclass C:\n    @pytest.fixture(scope=b'class')\n    def f(self): return 1\n",
        // Positional arguments and unpacking
        "import pytest\nOPTS = {}\nclass C:\n    @pytest.fixture(scope='class', **OPTS)\n    def f(self): return 1\n",
        "import pytest\nARGS = ()\nclass C:\n    @pytest.fixture(*ARGS, scope='class')\n    def f(self): return 1\n",
        "import pytest\nclass C:\n    @pytest.fixture('class')\n    def f(self): return 1\n",
        "import pytest\nclass C:\n    @pytest.fixture(None, scope='class')\n    def f(self): return 1\n",
        // Descriptors and extra wrappers in either order
        "import pytest\nclass C:\n    @pytest.fixture(scope='class')\n    @classmethod\n    def f(cls): return 1\n",
        "import pytest\nclass C:\n    @classmethod\n    @pytest.fixture(scope='class')\n    def f(cls): return 1\n",
        "import pytest\nclass C:\n    @pytest.fixture(scope='module')\n    @staticmethod\n    def f(): return 1\n",
        "import pytest\nclass C:\n    @staticmethod\n    @pytest.fixture(scope='module')\n    def f(): return 1\n",
        "import pytest\ndef wrap(fn): return fn\nclass C:\n    @wrap\n    @pytest.fixture(scope='class')\n    def f(self): return 1\n",
        "import pytest\ndef wrap(fn): return fn\nclass C:\n    @pytest.fixture(scope='class')\n    @wrap\n    def f(self): return 1\n",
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
