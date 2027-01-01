use std::path::Path;

use xpx::diagnostic::Diagnostic;
use xpx::registry::{FixSafety, RuleSet, Severity};

const EXPECTED_MSG: &str = "Pydantic 2.12+ deprecates after model validators defined as classmethods. Use an instance method.";

fn run(source: &str) -> Vec<Diagnostic> {
    run_rule(source, "pydantic/after-validator-classmethod")
}

fn run_rule(source: &str, rule: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[rule.to_string()], &[]).unwrap();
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

const LATER_FIELD: &str = "pydantic/default-factory-later-field";
const MODEL_IMPORT: &str = "from pydantic import BaseModel, Field";
const FACTORY: &str = "slug: str = Field(default_factory=lambda d: d['name'])";

#[track_caller]
fn assert_keys(source: &str, expected: &[&str]) {
    let diagnostics = run_rule(source, LATER_FIELD);
    assert_eq!(
        diagnostics.len(),
        expected.len(),
        "{source}\n{diagnostics:?}"
    );
    for (diag, key) in diagnostics.iter().zip(expected) {
        assert_eq!(diag.rule.id, LATER_FIELD);
        assert_eq!(diag.severity, Severity::Warning);
        assert_eq!(diag.rule.fix_safety, FixSafety::None);
        assert!(
            diag.fix.is_none(),
            "reordering fields changes model behavior"
        );
        assert_eq!(
            diag.message,
            "This default factory reads a later field. Validated data contains only earlier fields; declare the dependency first or change the factory."
        );
        assert_eq!(&source[diag.range], *key);
    }
}

#[test]
fn default_factory_highlights_the_literal_and_respects_inherited_order() {
    let fixture =
        include_str!("../fixtures/curated/samples/pydantic/default_factory_later_field.py");
    assert_keys(fixture, &[r#""name""#]);
    assert_clean(fixture); // Selecting the validator alone must not enable field checks.
    assert_keys(
        r#"
from __future__ import annotations
import pydantic as pd
from pydantic import BaseModel as Model, Field as F

class Record(Model):
    label: str = F(default_factory=lambda values: values["na\x6de"])
    amount: float = F(default_factory=lambda x, /: x['co' 'unt'])
    name: str
    count: int

class Flags(pd.BaseModel):
    flag: bool = pd.Field(default_factory=lambda row: row['data'])
    data: bytes

def define():
    from pydantic.main import BaseModel as Base
    from pydantic.fields import Field as factory
    class Local(Base):
        x: int = factory(default_factory=lambda fields: fields['y'])
        y: int
"#,
        &[r#""na\x6de""#, "'co' 'unt'", "'data'", "'y'"],
    );
}

#[test]
fn default_factory_accepts_proven_builtin_imports_but_not_rebound_aliases() {
    let model = format!(
        "{MODEL_IMPORT}\nfrom builtins import str, int as Count\nimport builtins as b\nclass M(BaseModel):\n    {FACTORY}\n    size: Count = Field(default_factory=lambda d: d['name'])\n    name: b.str\n"
    );
    assert_keys(&model, &["'name'", "'name'"]);
    assert_keys(
        &format!("{model}\ndef swap():\n    global b\n    b = other\n"),
        &[],
    );
    assert_keys(
        &format!("{model}\ndef swap():\n    global Count\n    Count = other\n"),
        &["'name'"],
    );
}

#[test]
fn default_factory_requires_a_single_direct_validated_data_lookup() {
    for args in [
        "default_factory=build",
        "default_factory=lambda: d['name']",
        "default_factory=lambda d=None: d['name']",
        "default_factory=lambda d, extra: d['name']",
        "default_factory=lambda *, d: d['name']",
        "default_factory=lambda d, *args: d['name']",
        "default_factory=lambda d, **kwargs: d['name']",
        "default_factory=lambda d, *, extra=1: d['name']",
        "default_factory=lambda d: other['name']",
        "default_factory=lambda d: d.get('name')",
        "default_factory=lambda d: d[key]",
        "default_factory=lambda d: d[f'name']",
        "default_factory=lambda d: d['name'].lower()",
        "default_factory=lambda d: d['slug']",
        "default_factory=lambda d: d['unknown']",
        "default_factory=lambda d: d['name'], alias='slug'",
        "default_factory=lambda d: d['name'], **opts",
        "..., default_factory=lambda d: d['name']",
    ] {
        assert_keys(
            &format!(
                "{MODEL_IMPORT}\nunknown: str\nclass M(BaseModel):\n    slug: str = Field({args})\n    name: str\n"
            ),
            &[],
        );
    }
}

#[test]
fn default_factory_requires_two_unique_public_direct_scalar_fields() {
    for body in [
        "name: str\n    FACTORY",
        "FACTORY\n    name: str = 'default'",
        "FACTORY\n    name: ClassVar[str]",
        "FACTORY\n    name: str | None",
        "FACTORY\n    name: 'str'",
        "FACTORY\n    (name): str",
        "FACTORY\n    name: str\n    name: str",
        "name: str\n    FACTORY\n    name: str",
        "FACTORY\n    name: str\n    del name",
        "FACTORY\n    if enabled:\n        name: str",
        "if enabled:\n        FACTORY\n    name: str",
        "FACTORY\n    name: str\n    slug = other",
        "slug: str\n    FACTORY\n    name: str",
        "FACTORY\n    class Inner:\n        name: str",
        "FACTORY\n    other: str = Field(alias='name')",
        "str = custom\n    FACTORY\n    name: str",
    ] {
        let body = body.replace("FACTORY", FACTORY);
        assert_keys(
            &format!("{MODEL_IMPORT}\nclass M(BaseModel):\n    {body}\n"),
            &[],
        );
    }
    for (target, key) in [
        ("slug", "_name"),
        ("_slug", "name"),
        ("slug", "model_config"),
        ("model_config", "name"),
        ("(slug)", "name"),
    ] {
        assert_keys(
            &format!(
                "{MODEL_IMPORT}\nclass M(BaseModel):\n    {target}: int = Field(default_factory=lambda d: d['{key}'])\n    {key}: int\n"
            ),
            &[],
        );
    }
}

#[test]
fn default_factory_rejects_ambiguous_imports_annotations_and_models() {
    let fields = format!("    {FACTORY}\n    name: str\n");
    for header in [
        "@decorate\nclass M(BaseModel):",
        "class M[T](BaseModel):",
        "class M(BaseModel, Mixin):",
        "class M(BaseModel, frozen=True):",
        "class M(BaseModel):\n    Field = other",
        "class M(BaseModel):\n    if enabled:\n        Field = other",
    ] {
        assert_keys(&format!("{MODEL_IMPORT}\n{header}\n{fields}"), &[]);
    }
    for imports in [
        "from pydantic.v1 import BaseModel, Field",
        "from pydantic import BaseModel\nfrom compat import Field",
        "from compat import BaseModel\nfrom pydantic import Field",
        "from pydantic import BaseModel, Field\nfrom compat import *",
        "from pydantic import BaseModel, Field\nstr = custom",
        "from pydantic import BaseModel, Field\ndef swap():\n    global Field\n    Field = custom",
        "from pydantic import BaseModel\nif TYPE_CHECKING:\n    from pydantic import Field",
        "from compat import Field\nfrom pydantic import BaseModel, Field",
    ] {
        assert_keys(&format!("{imports}\nclass M(BaseModel):\n{fields}"), &[]);
    }
    for name in ["Field", "BaseModel", "str"] {
        for outer in [format!("def make[{name}]():"), format!("def make({name}):")] {
            assert_keys(
                &format!(
                    "{MODEL_IMPORT}\n{outer}\n    class M(BaseModel):\n        {FACTORY}\n        name: str\n"
                ),
                &[],
            );
        }
    }
}
