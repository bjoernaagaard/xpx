use std::path::Path;

use xpx::diagnostic::Diagnostic;
use xpx::registry::{FixSafety, RuleSet, Severity};

const EXPECTED_MSG: &str = "Pydantic 2.12+ deprecates after model validators defined as classmethods. Use an instance method returning self.";

fn run(source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&["pydantic/after-validator-classmethod".to_string()], &[])
        .unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(
        result.syntax_error.is_none(),
        "{source}\n{:?}",
        result.syntax_error
    );
    result.diagnostics
}

#[track_caller]
fn assert_hits(source: &str, expected_count: usize) -> Vec<Diagnostic> {
    let diags = run(source);
    assert_eq!(diags.len(), expected_count, "{source}\n{diags:?}");
    for diag in &diags {
        assert_eq!(diag.rule.id, "pydantic/after-validator-classmethod");
        assert_eq!(diag.severity, Severity::Warning);
        assert_eq!(diag.rule.fix_safety, FixSafety::None);
        assert!(diag.fix.is_none(), "rule must be diagnostic-only");
        assert_eq!(diag.message, EXPECTED_MSG);
        assert_eq!(&source[diag.range], "@classmethod");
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
fn matches_exact_span_aliases_submodules_and_builtins_import() {
    let source = r#"
import pydantic as pd
import pydantic.dataclasses
from builtins import classmethod
from pydantic import BaseModel, model_validator as validate
from pydantic.functional_validators import model_validator as fv_validate

class Model(BaseModel):
    n: int

    @validate(mode="after")
    @classmethod  # trailing comment must stay outside span
    def check_alias(cls, value):
        value.n += 1
        return value

    @pd.model_validator(mode="after")
    @classmethod
    def check_module_alias(cls, value):
        return value

    @fv_validate(mode="after")
    @classmethod
    def check_submodule(cls, value):
        return value
"#;
    assert_hits(source, 3);

    // Direct bare `pydantic.model_validator` without `from builtins import classmethod`.
    assert_hits(
        r#"
import pydantic

class Plain:
    @pydantic.model_validator(mode="after")
    @classmethod
    def check(cls, value):
        return value
"#,
        1,
    );
}

#[test]
fn skips_supported_forms_wrong_order_extra_decorators_and_non_after_modes() {
    assert_clean(
        r#"
from pydantic import BaseModel, field_validator, model_validator as validate

MODE = "after"
OPTS = {"mode": "after"}

def wrap_dec(fn):
    return fn

def after_wrapper():
    return validate(mode="after")

alias = validate

class Model(BaseModel):
    n: int

    @validate(mode="after")
    def check_instance(self):
        self.n += 1
        return self

    @validate(mode="before")
    @classmethod
    def prepare(cls, value):
        return value

    @validate(mode="wrap")
    @classmethod
    def wrap_mode(cls, value, handler):
        return handler(value)

    @validate(mode="after")
    def implicit_cls(cls, value):
        return value

    @classmethod
    @validate(mode="after")
    def reversed_decorators(cls, value):
        return value

    @wrap_dec
    @validate(mode="after")
    @classmethod
    def extra_outer(cls, value):
        return value

    @validate(mode="after")
    @wrap_dec
    @classmethod
    def extra_middle(cls, value):
        return value

    @validate(mode="after")
    @classmethod
    @wrap_dec
    def extra_inner(cls, value):
        return value

    @validate(mode=MODE)
    @classmethod
    def computed_mode(cls, value):
        return value

    @validate(mode=f"after")
    @classmethod
    def fstring_mode(cls, value):
        return value

    @validate("after")
    @classmethod
    def positional_mode(cls, value):
        return value

    @validate(mode="after", extra=True)
    @classmethod
    def extra_keyword(cls, value):
        return value

    @validate(**OPTS)
    @classmethod
    def unpacked_kwargs(cls, value):
        return value

    @field_validator("n", mode="after")
    @classmethod
    def check_field(cls, value):
        return value

    @after_wrapper()
    @classmethod
    def via_wrapper(cls, value):
        return value

    @alias(mode="after")
    @classmethod
    def via_assigned_alias(cls, value):
        return value

    @validate(mode="after")
    @classmethod()
    def called_classmethod(cls, value):
        return value
"#,
    );
}

#[test]
fn skips_non_direct_class_scopes_v1_lookalikes_and_non_bare_classmethod() {
    for source in [
        // Module-level function
        "from pydantic import model_validator\n@model_validator(mode='after')\n@classmethod\ndef f(cls, v): return v\n",
        // Nested function inside method
        "from pydantic import BaseModel, model_validator\nclass M(BaseModel):\n    def outer(self):\n        @model_validator(mode='after')\n        @classmethod\n        def inner(cls, v): return v\n",
        // Conditional statement inside class body (parent is Stmt::If, not ClassDef)
        "from pydantic import BaseModel, model_validator\nclass M(BaseModel):\n    if True:\n        @model_validator(mode='after')\n        @classmethod\n        def check(cls, v): return v\n",
        // pydantic.v1 rejected
        "from pydantic.v1 import BaseModel, model_validator\nclass M(BaseModel):\n    @model_validator(mode='after')\n    @classmethod\n    def check(cls, v): return v\n",
        "import pydantic.v1 as pv1\nclass M(pv1.BaseModel):\n    @pv1.model_validator(mode='after')\n    @classmethod\n    def check(cls, v): return v\n",
        // Lookalike and unresolved imports
        "import pydantic\nfrom fake_pydantic import model_validator\nclass M:\n    @model_validator(mode='after')\n    @classmethod\n    def check(cls, v): return v\n",
        "import pydantic\nclass M:\n    @model_validator(mode='after')\n    @classmethod\n    def check(cls, v): return v\n",
        // Non-bare classmethod
        "import builtins\nfrom pydantic import model_validator\nclass M:\n    @model_validator(mode='after')\n    @builtins.classmethod\n    def check(cls, v): return v\n",
        "from builtins import classmethod as cm\nfrom pydantic import model_validator\nclass M:\n    @model_validator(mode='after')\n    @cm\n    def check(cls, v): return v\n",
    ] {
        assert_clean(source);
    }
}

#[test]
fn guards_shadowing_wildcards_rebinds_mangling_and_pep695() {
    // Valid scoping: outer class attributes do not enclose nested classes, method params and
    // own PEP 695 type params do not shadow decorators, and unconditional class-local imports work.
    assert_hits(
        r#"
from pydantic import BaseModel, model_validator as validate

class Outer:
    validate = object()
    classmethod = object()

    class Inner(BaseModel):
        @validate(mode="after")
        @classmethod
        def check(cls, validate, classmethod):
            return validate

class OwnTypeParams(BaseModel):
    @validate(mode="after")
    @classmethod
    def check[validate, classmethod](cls, value):
        return value

class LocalImport:
    from pydantic import model_validator
    @model_validator(mode="after")
    @classmethod
    def check(cls, value):
        return value
"#,
        3,
    );

    for source in [
        // Wildcard import
        "from compat import *\nfrom pydantic import model_validator\nclass M:\n    @model_validator(mode='after')\n    @classmethod\n    def check(cls, v): return v\n",
        // Competing imports (external and pydantic.v1)
        "try:\n    from pydantic import model_validator\nexcept ImportError:\n    from compat import model_validator\nclass M:\n    @model_validator(mode='after')\n    @classmethod\n    def check(cls, v): return v\n",
        "try:\n    from pydantic import model_validator\nexcept ImportError:\n    from pydantic.v1 import model_validator\nclass M:\n    @model_validator(mode='after')\n    @classmethod\n    def check(cls, v): return v\n",
        // Shadowed validate or classmethod in class scope (before or after)
        "from pydantic import model_validator as validate\nclass M:\n    validate = custom\n    @validate(mode='after')\n    @classmethod\n    def check(cls, v): return v\n",
        "from pydantic import model_validator as validate\nclass M:\n    @validate(mode='after')\n    @classmethod\n    def check(cls, v): return v\n    validate = custom\n",
        "from pydantic import model_validator\nclass M:\n    classmethod = custom\n    @model_validator(mode='after')\n    @classmethod\n    def check(cls, v): return v\n",
        "from pydantic import model_validator\nclass M:\n    @model_validator(mode='after')\n    @classmethod\n    def check(cls, v): return v\n    classmethod = custom\n",
        // Conditional class-local import
        "class M:\n    if False:\n        from pydantic import model_validator\n    @model_validator(mode='after')\n    @classmethod\n    def check(cls, v): return v\n",
        // Global rebind or module-level rebind
        "from pydantic import model_validator as validate\ndef swap():\n    global validate\n    validate = custom\nclass M:\n    @validate(mode='after')\n    @classmethod\n    def check(cls, v): return v\n",
        "from pydantic import model_validator\ndef swap():\n    global classmethod\n    classmethod = custom\nclass M:\n    @model_validator(mode='after')\n    @classmethod\n    def check(cls, v): return v\n",
        // Enclosing function later local binding
        "from pydantic import model_validator as validate\ndef outer():\n    class M:\n        @validate(mode='after')\n        @classmethod\n        def check(cls, v): return v\n    validate = custom\n",
        "from pydantic import model_validator\ndef outer():\n    class M:\n        @model_validator(mode='after')\n        @classmethod\n        def check(cls, v): return v\n    classmethod = custom\n",
        // Class name mangling
        "from pydantic import model_validator as __mv\n_M__mv = custom\nclass M:\n    @__mv(mode='after')\n    @classmethod\n    def check(cls, v): return v\n",
        // PEP 695 type parameters on enclosing class or function
        "from pydantic import model_validator as validate\nclass M[validate]:\n    @validate(mode='after')\n    @classmethod\n    def check(cls, v): return v\n",
        "from pydantic import model_validator\nclass M[classmethod]:\n    @model_validator(mode='after')\n    @classmethod\n    def check(cls, v): return v\n",
        "from pydantic import model_validator as validate\ndef outer[validate]():\n    class M:\n        @validate(mode='after')\n        @classmethod\n        def check(cls, v): return v\n",
        "from pydantic import model_validator\ndef outer[classmethod]():\n    class M:\n        @model_validator(mode='after')\n        @classmethod\n        def check(cls, v): return v\n",
    ] {
        assert_clean(source);
    }
}
