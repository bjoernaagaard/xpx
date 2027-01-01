use std::path::Path;

use xpx::diagnostic::Diagnostic;
use xpx::registry::{FixSafety, RuleSet, Severity};

const EXPECTED_MSG: &str = "Pydantic 2.12+ deprecates after model validators defined as classmethods. Use an instance method.";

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
fn assert_hits(source: &str, expected_count: usize) {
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
}

#[track_caller]
fn assert_clean(source: &str) {
    let diags = run(source);
    assert!(
        diags.is_empty(),
        "expected clean:\n{source}\ngot: {diags:?}"
    );
}

fn class_case(header: &str, decorators: &str, class_prefix: &str, class_suffix: &str) -> String {
    format!(
        "{header}\nclass M:\n{class_prefix}{decorators}    def check(cls, v):\n        return v\n{class_suffix}"
    )
}

#[test]
fn exact_span_message_aliases_submodules_and_valid_scoping() {
    assert_hits(
        r#"
import pydantic as pd
import pydantic.dataclasses
from builtins import classmethod
from pydantic import BaseModel, model_validator as validate
from pydantic.functional_validators import model_validator as fv_validate

class Model(BaseModel):
    @validate(mode="after")
    @classmethod  # trailing comment must stay outside span
    def check_alias(cls, v):
        return v

    @pd.model_validator(mode="after")
    @classmethod
    def check_module_alias(cls, v):
        return v

    @fv_validate(mode="after")
    @classmethod
    def check_submodule(cls, v):
        return v
"#,
        3,
    );

    assert_hits(
        r#"
import pydantic
from pydantic import model_validator as validate

class Outer:
    validate = object()
    classmethod = object()

    class Inner:
        @pydantic.model_validator(mode="after")
        @classmethod
        def check(cls, validate, classmethod):
            return validate

class OwnTypeParams:
    @validate(mode="after")
    @classmethod
    def check[validate, classmethod](cls, v):
        return v
    validate = object()

class LocalImport:
    from pydantic import model_validator
    @model_validator(mode="after")
    @classmethod
    def check(cls, v):
        return v
"#,
        3,
    );
}

#[test]
fn skips_extra_decorators_non_literal_modes_wrappers_and_non_direct_scopes() {
    let header = "from pydantic import model_validator as validate\nMODE = 'after'\nOPTS = {'mode': 'after'}\nalias = validate\ndef wrap_dec(f): return f\ndef after_wrap(): return validate(mode='after')";
    for decorators in [
        "    @wrap_dec\n    @validate(mode='after')\n    @classmethod\n",
        "    @validate(mode='after')\n    @wrap_dec\n    @classmethod\n",
        "    @validate(mode='after')\n    @classmethod\n    @wrap_dec\n",
        "    @validate(mode=MODE)\n    @classmethod\n",
        "    @validate(mode=f'after')\n    @classmethod\n",
        "    @validate('after')\n    @classmethod\n",
        "    @validate(mode='after', extra=True)\n    @classmethod\n",
        "    @validate(**OPTS)\n    @classmethod\n",
        "    @after_wrap()\n    @classmethod\n",
        "    @alias(mode='after')\n    @classmethod\n",
        "    @validate(mode='after')\n    @classmethod()\n",
    ] {
        assert_clean(&class_case(header, decorators, "", ""));
    }

    for source in [
        "from pydantic import model_validator\n@model_validator(mode='after')\n@classmethod\ndef f(cls, v): return v\n",
        "from pydantic import model_validator\nclass M:\n    def outer(self):\n        @model_validator(mode='after')\n        @classmethod\n        def inner(cls, v): return v\n",
        "from pydantic import model_validator\nclass M:\n    if True:\n        @model_validator(mode='after')\n        @classmethod\n        def check(cls, v): return v\n",
    ] {
        assert_clean(source);
    }
}

#[test]
fn guards_v1_lookalikes_shadowing_wildcards_rebinds_mangling_and_pep695() {
    let std_decs = "    @model_validator(mode='after')\n    @classmethod\n";
    for (header, decorators, prefix, suffix) in [
        ("from pydantic.v1 import model_validator", std_decs, "", ""),
        (
            "import pydantic.v1 as pv1",
            "    @pv1.model_validator(mode='after')\n    @classmethod\n",
            "",
            "",
        ),
        (
            "import pydantic\nfrom fake_pydantic import model_validator",
            std_decs,
            "",
            "",
        ),
        ("import pydantic", std_decs, "", ""),
        (
            "import builtins\nfrom pydantic import model_validator",
            "    @model_validator(mode='after')\n    @builtins.classmethod\n",
            "",
            "",
        ),
        (
            "from builtins import classmethod as cm\nfrom pydantic import model_validator",
            "    @model_validator(mode='after')\n    @cm\n",
            "",
            "",
        ),
        (
            "from compat import *\nfrom pydantic import model_validator",
            std_decs,
            "",
            "",
        ),
        (
            "try:\n    from pydantic import model_validator\nexcept ImportError:\n    from compat import model_validator",
            std_decs,
            "",
            "",
        ),
        (
            "try:\n    from pydantic import model_validator\nexcept ImportError:\n    from pydantic.v1 import model_validator",
            std_decs,
            "",
            "",
        ),
        (
            "from pydantic import model_validator",
            std_decs,
            "    model_validator = custom\n",
            "",
        ),
        (
            "from pydantic import model_validator",
            std_decs,
            "    classmethod = custom\n",
            "",
        ),
        (
            "from pydantic import model_validator",
            std_decs,
            "",
            "    classmethod = custom\n",
        ),
        (
            "",
            std_decs,
            "    if False:\n        from pydantic import model_validator\n",
            "",
        ),
        (
            "from pydantic import model_validator\ndef swap():\n    global model_validator\n    model_validator = custom",
            std_decs,
            "",
            "",
        ),
        (
            "from pydantic import model_validator\ndef swap():\n    global classmethod\n    classmethod = custom",
            std_decs,
            "",
            "",
        ),
        (
            "from builtins import classmethod\nfrom pydantic import model_validator\ndef swap():\n    global classmethod\n    classmethod = custom",
            std_decs,
            "",
            "",
        ),
        (
            "from builtins import classmethod\nfrom builtins import classmethod\nfrom pydantic import model_validator",
            std_decs,
            "",
            "",
        ),
        (
            "from pydantic import model_validator as __mv\n_M__mv = custom",
            "    @__mv(mode='after')\n    @classmethod\n",
            "",
            "",
        ),
    ] {
        assert_clean(&class_case(header, decorators, prefix, suffix));
    }

    let body =
        "@model_validator(mode='after')\n        @classmethod\n        def check(cls, v): return v";
    for name in ["model_validator", "classmethod"] {
        assert_clean(&format!(
            "from pydantic import model_validator\ndef outer():\n    class M:\n        {body}\n    {name} = custom\n"
        ));
        assert_clean(&format!(
            "from pydantic import model_validator\nclass M[{name}]:\n    @model_validator(mode='after')\n    @classmethod\n    def check(cls, v): return v\n"
        ));
        assert_clean(&format!(
            "from pydantic import model_validator\ndef outer[{name}]():\n    class M:\n        {body}\n"
        ));
    }
    assert_clean(&format!(
        "def outer():\n    from pydantic import model_validator\n    class M:\n        {body}\n        model_validator = custom\n"
    ));
}
