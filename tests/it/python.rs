use std::path::Path;
use xpx::config::Config;
use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn rules(rule: &str) -> RuleSet {
    RuleSet::from_selectors(&[format!("python/{rule}")], &[]).unwrap()
}

fn marked<'a>(rule: &str, source: &'a str) -> Vec<&'a str> {
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.syntax_error.is_none(), "{source}");
    result
        .diagnostics
        .iter()
        .map(|d| &source[usize::from(d.range.start())..usize::from(d.range.end())])
        .collect()
}

fn fixed(rule: &str, source: &str) -> String {
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    let (output, _) = apply_fixes(source, &result.diagnostics, true);
    assert!(marked(rule, &output).is_empty(), "{output}");
    output
}

#[test]
fn citations_are_scoped_to_each_docstring() {
    let rule = "citation-outside-references";
    let rule_set = rules(rule);
    let cfg = Config::with_citation_paths(".", ["example.py"]);
    let marked_cit = |source: &'static str| -> Vec<&'static str> {
        let result =
            xpx::check_source_with_config(source, Path::new("example.py"), &rule_set, &cfg);
        assert!(result.syntax_error.is_none(), "{source}");
        result
            .diagnostics
            .iter()
            .map(|d| &source[usize::from(d.range.start())..usize::from(d.range.end())])
            .collect()
    };

    let source = "\"\"\"See Smith et al. (2020).\"\"\"\n";
    assert_eq!(marked_cit(source), ["Smith et al. (2020)"]);
    let res = xpx::check_source_with_config(source, Path::new("example.py"), &rule_set, &cfg);
    let (output, _) = apply_fixes(source, &res.diagnostics, true);
    assert!(
        xpx::check_source_with_config(&output, Path::new("example.py"), &rule_set, &cfg)
            .diagnostics
            .is_empty(),
        "{output}"
    );
    assert!(output.contains("References\n----------\nSmith et al. (2020)"));
    assert_eq!(
        marked_cit(
            "'''2024\nReferences\n---\nSmith (2020)'''\n# Jones (2021)\nx='Brown (2020)'\nclass A:\n    '''Lee et al.'''\n"
        ),
        ["Jones (2021)", "Lee et al."]
    );
}

#[test]
fn comprehension_among_arguments() {
    let rule = "comprehension-among-arguments";
    let before = r#"def points(cache, days):
    return pd.concat([pd.read_parquet(cache / f"{day}.parquet") for day in days], ignore_index=True)"#;
    let after = r#"def points(cache, days):
    frames = [pd.read_parquet(cache / f"{day}.parquet") for day in days]
    return pd.concat(frames, ignore_index=True)"#;
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);
    assert_eq!(
        marked(rule, "f(a, rows={x for x in xs}, other=(x for x in xs))"),
        ["{x for x in xs}", "(x for x in xs)"]
    );
    assert_eq!(
        marked(rule, "f(x for x in xs)\nf(**{k:v for k,v in pairs})"),
        [""; 0]
    );
    assert!(
        fixed(
            rule,
            "def f(xs):\n    return g(items=[x for x in xs], flag=True)"
        )
        .contains("items = [x for x in xs]")
    );
}

#[test]
fn comprehension_merges_dicts() {
    let rule = "comprehension-merges-dicts";
    let before = r#"def table(models, catalog):
    return [{"id": m.id, **owner(m), **limits(catalog, m)} for m in models]"#;
    let after = r#"def table(models, catalog):
    rows = []
    for m in models:
        row = {"id": m.id}
        row.update(owner(m))
        row.update(limits(catalog, m))
        rows.append(row)
    return rows"#;
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);
    assert_eq!(
        marked(rule, "[{'k': x, **{k:v for k,v in x}} for x in xs]"),
        [""; 0]
    );
    assert_eq!(marked(rule, "(f(**x) for x in xs)").len(), 1);
}

#[test]
fn comprehension_multi_line() {
    let rule = "comprehension-multi-line";
    let before = r#"def stacks(trades):
    return {
        str(lot): Stack(group["spread"].to_numpy(), group["mw"].cumsum().to_numpy())
        for lot, group in trades.groupby("lot", sort=False)
    }"#;
    let after = r#"def stacks(trades):
    found = {}
    for lot, group in trades.groupby("lot", sort=False):
        spread = group["spread"].to_numpy()
        depth = group["mw"].cumsum().to_numpy()
        found[str(lot)] = Stack(spread, depth)
    return found"#;
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);

    assert!(fixed(rule, before).contains("found[str(lot)] = Stack("));
    assert_eq!(
        fixed(
            rule,
            "def f(rows):\n    return [row['name']\n            for row in rows if row]"
        ),
        "def f(rows):\n    names = []\n    for row in rows:\n        if row:\n            names.append(row['name'])\n    return names"
    );
    assert_eq!(
        marked(
            rule,
            "x = {item\n for item in rows}\ny = sum(i\n for i in rows)"
        )
        .len(),
        2
    );
}

#[test]
fn comprehension_two_fors() {
    let rule = "comprehension-two-fors";
    let before = r"def checks(cases):
    return [check for case in cases for check in case.checks]";
    let after = r"def checks(cases):
    found = []
    for case in cases:
        found.extend(case.checks)
    return found";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);
    assert_eq!(marked(rule, "[x for x in [a for a in b]]"), [""; 0]);
    assert_eq!(
        marked(rule, "{x for y in z for x in y}\n(x for y in z for x in y)").len(),
        2
    );
    assert!(
        fixed(
            rule,
            "def f(lines):\n    return {k:v for line in lines for k,v in [line.split('=')]}"
        )
        .contains("k,v = line.split(")
    );
}

#[test]
fn counting_loop_without_counter() {
    let rule = "counting-loop-without-counter";
    let before = "def word_counts(words: list[str]) -> dict[str, int]:
    counts: dict[str, int] = {}
    for word in words:
        counts[word] = counts.get(word, 0) + 1
    return counts";
    let after = "from collections import Counter


def word_counts(words: list[str]) -> Counter[str]:
    return Counter(words)";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);

    let output = fixed(rule, before);
    assert!(output.starts_with("from collections import Counter"));
    assert!(output.contains("counts = Counter(iter(words))"));
    let separate =
        "def f(xs):\n    d = dict()\n    log(xs)\n    for x in xs:\n        d[x] = d.get(x, 0) + 1";
    let result = xpx::check_source(separate, Path::new("example.py"), &rules(rule));
    assert_eq!(result.diagnostics.len(), 1);
    assert!(result.diagnostics[0].fix.is_none());
    assert_eq!(
        marked(
            rule,
            "def f(d,xs):\n    for x in xs:\n        d[x] = d.get(x, 0) + 1"
        ),
        [""; 0]
    );
}

#[test]
fn deprecated_without_decorator() {
    let rule = "deprecated-without-decorator";
    let before = "import warnings


def load_orders_csv(path: str) -> str:
    warnings.warn(\"Use load_orders_parquet\", DeprecationWarning, stacklevel=2)
    return path";
    let after = "import warnings


@warnings.deprecated(\"Use load_orders_parquet\")
def load_orders_csv(path: str) -> str:
    return path";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);
    assert_eq!(marked(rule,"from warnings import warn\ndef f():\n    warn('old', category=PendingDeprecationWarning)").len(),1);
    assert_eq!(
        marked(
            rule,
            "import warnings\ndef f(warnings):\n    warnings.warn('old', DeprecationWarning)"
        ),
        [""; 0]
    );
    assert!(
        fixed(
            rule,
            "import warnings\ndef f():\n    warnings.warn('old', PendingDeprecationWarning)"
        )
        .ends_with("def f():\n    pass")
    );
}

#[test]
fn ambiguous_warning_is_diagnostic_only() {
    let source = "import warnings\nfrom pathlib import *\ndef old():\n    warnings.warn('old', DeprecationWarning)";
    let result = xpx::check_source(
        source,
        Path::new("example.py"),
        &rules("deprecated-without-decorator"),
    );
    assert_eq!(result.diagnostics.len(), 1);
    assert!(result.diagnostics[0].fix.is_none());
}

#[test]
fn dict_str_any() {
    let rule = "dict-str-any";
    let before = "from typing import Any


def total(order: dict[str, Any]) -> float:
    return order[\"price\"] * order[\"quantity\"]";
    let after = "from typing import NamedTuple


class Order(NamedTuple):
    price: float
    quantity: int


def total(order: Order) -> float:
    return order.price * order.quantity";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);

    assert_eq!(
        marked(
            rule,
            "def f(a: list[t.Dict[str, t.Any]], b: Mapping[str, Any] = None) -> typing.MutableMapping[str, typing.Any]:\n    x: dict[str, Any] = {}"
        ),
        [
            "t.Dict[str, t.Any]",
            "Mapping[str, Any]",
            "typing.MutableMapping[str, typing.Any]"
        ]
    );
    assert_eq!(
        marked(
            rule,
            "def f(x: dict[int, Any], y = dict[str, Any]()) -> dict[str, int]: ..."
        ),
        [""; 0]
    );
}

#[test]
fn dual_key_fallback() {
    let rule = "dual-key-fallback";
    let before = "def customer_id(payload: dict[str, str]) -> str | None:
    return payload.get(\"customer_id\") or payload.get(\"cust_id\")";
    let after = "def customer_id(payload: dict[str, str]) -> str | None:
    return payload.get(\"customer_id\")";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);

    for source in [
        "d.get('a', None) or d.get('b', 0)",
        "d.get('a') or d.get('b', None) or d.get('c')",
        "getattr(x,'a',getattr(x,'b'))",
        "getattr(x,'a',getattr(x,'b',None))",
        "getattr(x,'a',None) or getattr(x,'b')",
        "getattr(x,'a',None) or getattr(x,'b',0)",
        "d.get('a',d.get('b'))",
        "d.get('a',d.get('b',0))",
        "d['a'] if 'a' in d else d['b']",
        "d['a'] if 'a' in d else d.get('b')",
        "d['a'] if 'a' in d else d.get('b', 0)",
    ] {
        assert_eq!(marked(rule, source), [source]);
    }
    for source in [
        "if d.get('a') or d.get('b'): pass",
        "d.get('a') or e.get('b')",
        "d.get('a',d.get('a'))",
        "d['a'] if 'b' in d else d['b']",
        "getattr(x,'a') or getattr(x,'b')",
    ] {
        assert_eq!(marked(rule, source), [""; 0], "{source}");
    }
}

#[test]
fn elapsed_without_perf_counter() {
    let rule = "elapsed-without-perf-counter";
    let before = "import time


def timed_fit(model: Model, rows: Rows) -> float:
    start = time.time()
    model.fit(rows)
    return time.time() - start";
    let after = "import time


def timed_fit(model: Model, rows: Rows) -> float:
    start = time.perf_counter()
    model.fit(rows)
    return time.perf_counter() - start";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);
    assert_eq!(
        fixed(
            rule,
            "import time as t\nstart=t.time()\nelapsed=t.time()-start"
        ),
        "import time as t\nstart=t.perf_counter()\nelapsed=t.perf_counter()-start"
    );
    assert_eq!(
        marked(
            rule,
            "import time\nstart=time.time()\ndef f(): return time.time()-start"
        ),
        [""; 0]
    );
    assert_eq!(
        marked(
            rule,
            "import time\ndef f(time):\n    start=time.time()\n    return time.time()-start"
        ),
        [""; 0]
    );
    let mixed = "import time\nstart=time.time()\nprint(start)\nprint(time.time()-start)";
    let result = xpx::check_source(mixed, Path::new("example.py"), &rules(rule));
    assert_eq!(result.diagnostics.len(), 1);
    assert!(result.diagnostics[0].fix.is_none());
}

#[test]
fn error_message_prefix() {
    let rule = "error-message-prefix";
    let before = "def require_column(columns: list[str], column: str) -> None:
    if column not in columns:
        msg = f\"{column}: missing from the frame\"
        raise KeyError(msg)";
    let after = "def require_column(columns: list[str], column: str) -> None:
    if column not in columns:
        msg = f\"Column missing from the frame: {column}\"
        raise KeyError(msg)";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);

    assert_eq!(
        marked(rule, "raise ValueError(f'{n}: too low', 2)"),
        ["f'{n}: too low'"]
    );
    assert_eq!(
        marked(rule, "msg=f'{x}'\naudit()\nraise Error(msg)"),
        ["f'{x}'"]
    );
    for source in [
        "msg=f'{x}'\nmsg='text'\nraise Error(msg)",
        "msg=f'{x}'\nmsg+='!'\nraise Error(msg)",
        "msg=f'{x}'\nif bad: raise Error(msg)",
        "raise Error('text',f'{x}')",
        "raise Error(f'{{name}} {x}')",
    ] {
        assert_eq!(marked(rule, source), [""; 0], "{source}");
    }
}

#[test]
fn fallback_on_exception() {
    let rule = "fallback-on-exception";
    let before = "def compute_score(values: list[float]) -> float:
    try:
        return compute_score_v2(values)
    except Exception:
        return compute_score_v1(values)";
    let after = "def compute_score(values: list[float]) -> float:
    return compute_score_v2(values)";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);

    for handler in [
        "except:",
        "except BaseException:",
        "except (KeyError, Exception):",
    ] {
        let source = format!("try:\n    x = primary()\n{handler}\n    x = old()");
        assert_eq!(marked(rule, &source).len(), 1);
    }
    for handler in [
        "except ValueError:\n    x = old()",
        "except Exception as e:\n    x = old()",
        "except:\n    logger.error('failed')\n    x = old()",
        "except:\n    if fail: raise\n    x = old()",
        "except:\n    pass",
    ] {
        let source = format!("try:\n    x = primary()\n{handler}");
        assert_eq!(marked(rule, &source), [""; 0]);
    }
    assert_eq!(
        marked(
            rule,
            "try:\n    import speed\n    x = speed.read()\nexcept:\n    x = old()"
        ),
        [""; 0]
    );
}

#[test]
fn fraction_to_float() {
    let rule = "fraction-to-float";
    let before = "price = tick.numerator / tick.denominator";
    let after = "price = float(tick)";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);
    assert_eq!(
        fixed(rule, "int(obj.x.numerator) / int(obj.x.denominator)"),
        "float(obj.x)"
    );
    assert_eq!(
        marked(
            rule,
            "x.numerator / y.denominator\nint(x.numerator) / x.denominator"
        ),
        [""; 0]
    );
    let result = xpx::check_source(
        "def f(x,float): return x.numerator / x.denominator",
        Path::new("example.py"),
        &rules(rule),
    );
    assert!(result.diagnostics[0].fix.is_none());
}

#[test]
fn front_insert_in_loop() {
    let rule = "front-insert-in-loop";
    let before = "def newest_first(events: list[Event]) -> list[Event]:
    found: list[Event] = []
    for event in events:
        found.insert(0, event)
    return found";
    let after = "def newest_first(events: list[Event]) -> list[Event]:
    found: list[Event] = []
    for event in events:
        found.append(event)
    found.reverse()
    return found";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);
    assert_eq!(
        fixed(
            rule,
            "items=list()\nwhile more():\n    items.insert(0, next_item())  # keep"
        ),
        "items=list()\nwhile more():\n    items.append(next_item())  # keep\nitems.reverse()"
    );
    assert_eq!(
        marked(
            rule,
            "xs=[]\nwhile xs.insert(0,x): pass\nxs.insert(0,x)\nfor i in items:\n    xs.insert(1,i)"
        ),
        [""; 0]
    );
    let result = xpx::check_source(
        "xs=[]\nfor i in items:\n    xs.insert(0,i)\n    print(xs)",
        Path::new("example.py"),
        &rules(rule),
    );
    assert_eq!(result.diagnostics.len(), 1);
    assert!(result.diagnostics[0].fix.is_none());
}

#[test]
fn generic_verb_name() {
    let rule = "generic-verb-name";
    let before = "def clean(text: str) -> str:
    return \" \".join(text.split())";
    let after = "def clean_title(text: str) -> str:
    return \" \".join(text.split())";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);

    assert_eq!(
        marked(
            rule,
            "@cache\nasync def read(): pass\nclass C:\n    def run(self): pass\ndef outer():\n    def build(): pass"
        ),
        ["async def read(): pass"]
    );
    for decorator in [
        "pytest.fixture()",
        "typing.overload",
        "handler.register(int)",
        "singledispatch",
    ] {
        let source = format!("@{decorator}\ndef check(): pass");
        assert_eq!(marked(rule, &source), [""; 0]);
    }
    for import in ["import hamilton.driver as h", "from hamilton import driver"] {
        let source = format!("{import}\ndef update(): pass");
        assert_eq!(marked(rule, &source), [""; 0]);
    }
}

#[test]
fn keep_calendar_years_and_quoted_prose() {
    let rule = "citation-outside-references";
    let rule_set = rules(rule);
    let cfg = Config::with_citation_paths(".", ["example.py"]);
    assert!(
        xpx::check_source_with_config(
            "# In 2024, sales grew.\n# Copyright 2023\n",
            Path::new("example.py"),
            &rule_set,
            &cfg
        )
        .diagnostics
        .is_empty()
    );
    let quoted = r#""""See ""Smith (2020)" today.""""#;
    let result = xpx::check_source_with_config(quoted, Path::new("example.py"), &rule_set, &cfg);
    assert!(result.syntax_error.is_none());
    assert_eq!(result.diagnostics.len(), 1);
    assert!(result.diagnostics[0].fix.is_none());
}

#[test]
fn preserve_loop_comments_and_names_used_outside_comprehensions() {
    let rule = "counting-loop-without-counter";
    let source = "d={}\nfor x in xs:  # count all events\n    d[x]=d.get(x, 0)+1";
    assert!(fixed(rule, source).contains("# count all events"));
    let source = "def f(xs):\n    print(item)\n    return [item\n            for item in xs]";
    let result = xpx::check_source(
        source,
        Path::new("example.py"),
        &rules("comprehension-multi-line"),
    );
    assert_eq!(result.diagnostics.len(), 1);
    assert!(result.diagnostics[0].fix.is_none());
}

#[test]
fn hasattr_probe() {
    let rule = "hasattr-probe";
    let before = r#"def read_stat(result: object) -> float:
    return result.tstats if hasattr(result, "tstats") else result.tvalues"#;
    let after = "def read_stat(result: StatResult) -> float:
    return result.tstats";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert!(fixed(rule, before).ends_with("return result.tstats"));
    assert_eq!(
        marked(rule, "hasattr(x, name)\nx.a if hasattr(x,'b') else x.b"),
        ["hasattr(x,'b')"]
    );
    for path in ["tests/mod.py", "test_demo.py", "a/b_test.py", "conftest.py"] {
        let result = xpx::check_source(
            "hasattr(x,'a')\nx.a if hasattr(x,'a') else x.b",
            Path::new(path),
            &rules(rule),
        );
        assert_eq!(result.diagnostics.len(), 1);
        assert!(result.diagnostics[0].fix.is_some());
    }
}

#[test]
fn id_without_newtype() {
    let rule = "id-without-newtype";
    let before = "def transfer_owner(user_id: str, org_id: str) -> None: ...";
    let after = "from typing import NewType\n\nUserId = NewType(\"UserId\", str)\nOrgId = NewType(\"OrgId\", str)\n\n\ndef transfer_owner(user_id: UserId, org_id: OrgId) -> None: ...";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(
        marked(rule, "@cache\ndef f(id: int, /, *, a_id: str=''): pass"),
        ["def f(id: int, /, *, a_id: str=''): pass"]
    );
    for src in [
        "import hamilton\ndef f(id:str, x_id:int): ...",
        "def f(_id:int, x_id:int, valid:str): ...",
        "def f(id: str, user_id: int|None): ...",
    ] {
        assert_eq!(marked(rule, src), [""; 0]);
    }
}

#[test]
fn import_alias() {
    let rule = "import-alias";
    let before = "from billing.invoices import Invoice as Bill\n\ninvoice = Bill(total=42)";
    let after = "from billing.invoices import Invoice\n\ninvoice = Invoice(total=42)";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);
    assert_eq!(
        fixed(rule, "import json as j\nj.dumps(1)"),
        "import json\njson.dumps(1)"
    );
    assert_eq!(fixed(rule, "from a import B as B"), "from a import B");
    assert_eq!(
        marked(
            rule,
            "import pandas as pd, numpy as n\nfrom scipy import special as sc\nfrom array_api_compat import numpy as xp"
        ),
        [""; 0]
    );
    let result = xpx::check_source(
        "from .a import B as B",
        Path::new("pkg/__init__.py"),
        &rules(rule),
    );
    assert_eq!(result.diagnostics.len(), 0);
    for src in [
        "import json as j\ndef f(json): return j.dumps(json)",
        "from a import X as Y\n__all__=['Y']",
    ] {
        let result = xpx::check_source(src, Path::new("m.py"), &rules(rule));
        assert!(result.diagnostics[0].fix.is_none());
    }
}

#[test]
fn import_side_effect() {
    let rule = "import-side-effect";
    let before = "import logging\nimport os\n\nimport dspy\n\nlogging.basicConfig(level=logging.INFO)\ndspy.configure(lm=dspy.LM(\"openai/gpt-4o-mini\"))\nREGION = os.environ.get(\"REGION\", \"eu\")\n\n\ndef answer(question: str) -> str:\n    return dspy.Predict(\"question -> answer\")(question=question).answer";
    let after = "import logging\nimport os\n\nimport dspy\n\n\ndef answer(question: str) -> str:\n    return dspy.Predict(\"question -> answer\")(question=question).answer\n\n\ndef main() -> None:\n    logging.basicConfig(level=logging.INFO)\n    dspy.configure(lm=dspy.LM(\"openai/gpt-4o-mini\"))\n    print(answer(os.environ.get(\"QUESTION\", \"What is xpd?\")))";
    assert_eq!(marked(rule, before).len(), 3);
    assert_eq!(marked(rule, after), [""; 0]);
    for src in [
        "setup()",
        "setup()\n# %%\nclass A: pass",
        "def f(): pass\nx=lambda: os.getenv('x')\na.append(2)\nregister_handler()\npytest.importorskip('x')\nif ready: setup()",
        "def install(): globals().update({})\ninstall()",
    ] {
        assert_eq!(marked(rule, src), [""; 0]);
    }
    assert_eq!(
        marked(rule, "def f(): pass\nos.environ['x']=1\nsetup()"),
        ["os.environ", "setup()"]
    );
    assert_eq!(
        xpx::check_source(before, Path::new("__main__.py"), &rules(rule))
            .diagnostics
            .len(),
        0
    );
}

#[test]
fn interpolated_key() {
    let rule = "interpolated-key";
    let before = "def event_name(entity: str, action: str) -> str:\n    return f\"github.{entity}.{action}\"";
    let after = "EVENT_NAMES = {\n    (\"pr\", \"merged\"): \"github.pr.merged\",\n    (\"pr\", \"closed\"): \"github.pr.closed\",\n}\n\n\ndef event_name(entity: str, action: str) -> str:\n    return EVENT_NAMES[entity, action]";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(
        marked(
            rule,
            "importlib.import_module(f'plugin_{name}')\ngetattr(obj, F'key_{i}')"
        ),
        ["f'plugin_{name}'", "F'key_{i}'"]
    );
    for src in [
        "f'a.{x}'",
        "f'key.{x}.yml'",
        "f'key.{x} more'",
        "f'path/key.{x}'",
        "Path(f'key.{x}')",
        "base / f'key.{x}'",
        "f'{zone}_mw'",
    ] {
        assert_eq!(marked(rule, src), [""; 0]);
    }
}

#[test]
fn json_without_type() {
    let rule = "json-without-type";
    let before = "import json\n\n\ndef quote(body: bytes) -> dict:\n    return json.loads(body)";
    let after = "import json\nfrom typing import NamedTuple\n\n\nclass Quote(NamedTuple):\n    price: float\n\n\ndef quote(body: bytes) -> Quote:\n    return Quote(**json.loads(body))";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    let src = "import json as j\nclass Shape(typing.TypedDict): pass\ndef f(x)->Shape: return j.load(x)\ndef g(x)->Shape: return j.loads(x)['a'][0]\ndef h(x): return j.load(x)[0][0][0]\ndef k(j): return j.loads(1)";
    assert_eq!(marked(rule, src), ["j.loads(x)"]);
}

#[test]
fn module_getattr_shim() {
    let rule = "module-getattr-shim";
    let before = "def __getattr__(name: str) -> object:\n    if name == \"old_fn\":\n        return new_fn\n    raise AttributeError(name)";
    let after = "from .target import new_fn";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    let run = |path: &str, src: &str| xpx::check_source(src, Path::new(path), &rules(rule));
    let package = "src/pkg/__init__.py";
    assert_eq!(run(package, before).diagnostics.len(), 0);
    for expr in [
        "warnings.warn('old')",
        "warn(name)",
        "notice(DeprecationWarning)",
        "raise builtins.PendingDeprecationWarning",
    ] {
        let src = format!(
            "def __getattr__(name):\n    if name == 'a':\n        {expr}\n    return load(name)"
        );
        let result = run(package, &src);
        assert_eq!(result.diagnostics.len(), 1);
        assert!(result.diagnostics[0].message.contains("__init__.py"));
        assert!(result.diagnostics[0].fix.is_none());
        for path in [
            "test/__init__.py",
            "pkg/tests/__init__.py",
            "tests/foo.py",
            "test/foo.py",
            "test_mod.py",
            "pkg/mod_test.py",
            "conftest.py",
        ] {
            assert_eq!(run(path, &src).diagnostics.len(), 0, "{path}");
        }
    }
    for expr in [
        "return 'DeprecationWarning'",
        "return warnings.warn",
        "return load(name)",
    ] {
        let src = format!("def __getattr__(name): {expr}");
        assert_eq!(run(package, &src).diagnostics.len(), 0);
        assert_eq!(marked(rule, &src), [src.as_str()]);
    }
    for src in [
        "class C:\n    def __getattr__(self, name): pass",
        "def f():\n    def __getattr__(name): pass",
        "if flag:\n    def __getattr__(name): pass",
        "@cache\ndef __getattr__(name): pass",
    ] {
        assert_eq!(marked(rule, src), [""; 0]);
    }
}

#[test]
fn module_private_name() {
    let rule = "module-private-name";
    let before = "_LIMIT = 100\n\n\ndef _prices(rows):\n    return [row[\"price\"] for row in rows][:_LIMIT]\n\n\ndef total(rows):\n    return sum(_prices(rows))";
    let after = "__all__ = [\"total\"]\n\nLIMIT = 100\n\n\ndef prices(rows):\n    return [row[\"price\"] for row in rows][:LIMIT]\n\n\ndef total(rows):\n    return sum(prices(rows))";
    assert_eq!(marked(rule, before).len(), 2);
    assert_eq!(marked(rule, after), [""; 0]);
    let output = fixed(rule, before);
    assert!(output.contains("return sum(prices(rows))"));
    assert!(output.contains("[:LIMIT]"));
    assert_eq!(
        marked(
            rule,
            "@f\nclass _A: pass\n_a: int\n_T=t.ParamSpec('T')\n__all__=[]"
        ),
        ["class _A: pass", "_a: int"]
    );
    assert_eq!(marked(rule, "from hamilton import driver\n_x=1"), [""; 0]);
    for src in [
        "_class=1",
        "_1x=1",
        "_a=1\na=2",
        "_x=1\ndef f(x): return _x",
    ] {
        assert!(
            xpx::check_source(src, Path::new("pkg.py"), &rules(rule)).diagnostics[0]
                .fix
                .is_none()
        );
    }
}

#[test]
fn monotone_product_filter() {
    let rule = "monotone-product-filter";
    let before = "for idx in product(*[range(n)] * k):\n    if all(idx[i] >= idx[i + 1] for i in range(k - 1)):\n        out.append(idx)";
    let after = "out = list(combinations_with_replacement(range(n - 1, -1, -1), k))";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    for op in ["<", "<=", ">", ">="] {
        let src = format!(
            "import itertools\nfor xs in itertools.product(items):\n    if all(xs[j] {op} xs[j+1] for j in indices): emit(xs)"
        );
        assert_eq!(marked(rule, &src).len(), 1);
    }
    for change in ["idx[i+2]", "other[i+1]", "idx[j+1]"] {
        assert_eq!(marked(rule, &before.replace("idx[i + 1]", change)), [""; 0]);
    }
    assert_eq!(
        marked(rule, &format!("def product(x): return x\n{before}")),
        [""; 0]
    );
}

#[test]
fn multi_line_call_argument() {
    let rule = "multi-line-call-argument";
    let before = "frames.append(\n    pd.DataFrame(\n        {\n            \"side\": side,\n            \"cost\": cost,\n            \"value\": implied(kind, spread - d, markup),\n        }\n    )\n)";
    let after = "value = implied(kind, spread - d, markup)\nframe = pd.DataFrame({\"side\": side, \"cost\": cost, \"value\": value})\nframes.append(frame)";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(
        fixed(rule, "def f(x):\n    return save(build(\n        x))"),
        "def f(x):\n    build_result = build(\n        x)\n    return save(build_result)"
    );
    let kw_src = "def f(x):\n    out.append(row=build(\n        x))";
    assert_eq!(marked(rule, kw_src), [""; 0]);
    assert_eq!(fixed(rule, kw_src), kw_src);
    for src in [
        "def f():\n    get().add(load(\n        x))",
        "def f():\n    save(earlier(), load(\n        x))",
        before,
    ] {
        let result = xpx::check_source(src, Path::new("x.py"), &rules(rule));
        assert_eq!(result.diagnostics.len(), 1);
        assert!(result.diagnostics[0].fix.is_none());
    }
    for reported in [
        "f(g(\n    1,\n))",
        "f(g(\n    1,\n)(2))",
        "f(g(1).h(\n    2,\n))",
    ] {
        assert_eq!(marked(rule, reported).len(), 1, "{reported}");
    }
    assert_eq!(marked(rule, "f(g(\n    h(\n        1,\n    )\n))").len(), 2);
    for silent in [
        "outer(inner())\nfactory(\n  x)()",
        "f(x=g(\n    1,\n))",
        "f(*g(\n    1,\n))",
        "f(**g(\n    1,\n))",
        "f((g(\n    1,\n)))",
        "f(1 + g(\n    1,\n))",
    ] {
        assert_eq!(marked(rule, silent), [""; 0], "{silent}");
    }
}

#[test]
fn optional_numpy_scalar() {
    let rule = "optional-numpy-scalar";
    let before = "value = res.fun.item() if isinstance(res.fun, np.floating) else res.fun";
    let after = "value = float(res.fun)";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);
    for fallback in ["-x", "float(-x)"] {
        let src =
            format!("import numpy\n(-x).item() if isinstance(x,numpy.floating) else {fallback}");
        assert_eq!(fixed(rule, &src), "import numpy\nfloat(-x)");
    }
    assert_eq!(
        marked(
            rule,
            "def f(np,x): return x.item() if isinstance(x,np.floating) else x"
        ),
        [""; 0]
    );
    assert_eq!(
        marked(rule, "x.item() if isinstance(y,np.floating) else x"),
        [""; 0]
    );
}

#[test]
fn orjson_loads_decoded() {
    let rule = "orjson-loads-decoded";
    let before = "import orjson\n\n\ndef read_quote(body: bytes) -> dict[str, object]:\n    return orjson.loads(body.decode(\"utf-8\"))";
    let after = "import orjson\n\n\ndef read_quote(body: bytes) -> dict[str, object]:\n    return orjson.loads(body)";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);
    for encoding in ["", "'utf8'", "encoding='UTF_8'", "'Utf-8'"] {
        let src = format!("import orjson as oj\noj.loads(data.decode({encoding}))");
        assert_eq!(fixed(rule, &src), "import orjson as oj\noj.loads(data)");
    }
    for encoding in [
        "'latin1'",
        "errors='replace'",
        "'utf8','ignore'",
        "'utf8', errors='strict'",
    ] {
        let src = format!("import orjson\norjson.loads(data.decode({encoding}))");
        assert_eq!(marked(rule, &src), [""; 0]);
    }
    assert_eq!(
        marked(rule, "def f(orjson): return orjson.loads(raw.decode())"),
        [""; 0]
    );
}

#[test]
fn parameter_alias() {
    let rule = "parameter-alias";
    let before = "def load_orders(path: str | None = None, *, file_path: str | None = None) -> str:\n    path = path if path is not None else file_path\n    return str(path)";
    let after = "def load_orders(path: str) -> str:\n    return path";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    for body in [
        "a = b if a is None else a",
        "x = a = a or b",
        "if a is None:\n        a = b\n        log()",
        "if a is None:\n        a = kw.pop('old', None)",
        "if a is None:\n        log()\n        a = kw.pop('old', 0)",
        "x = a = a or kw.pop('old', None)",
        "a = kw.pop('old', 1) if a is None else a",
    ] {
        let src = format!("def f(a,b,**kw):\n    {body}");
        assert_eq!(marked(rule, &src).len(), 1, "{src}");
    }
    assert_eq!(
        fixed(rule, "kw.pop('a', None) or kw.pop('b')"),
        "kw.pop('a', None)"
    );
    assert_eq!(
        fixed(rule, "kw.pop('a', None) or kw.pop('b', 42)"),
        "kw.pop('a', 42)"
    );
    assert_eq!(
        marked(
            rule,
            "def f(a,**kw):\n    a=a or b\n    a=a or a\n    a=a or data.pop('b',0)\n    kw.pop('a',None) or kw.pop('a',1)"
        ),
        [""; 0]
    );
}

#[test]
fn parenthesized_keyword_fallback() {
    assert_eq!(
        fixed("parameter-alias", "(kw.pop('a', None)) or kw.pop('b', 42)"),
        "kw.pop('a', 42)"
    );
}

#[test]
fn pass_through_function() {
    let rule = "pass-through-function";
    let before = "def fetch_orders(*args: object, **kwargs: object) -> list[str]:\n    return load_orders(*args, **kwargs)\n\n\norders = fetch_orders(region=\"eu\")";
    let after = "orders = load_orders(region=\"eu\")";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);
    let deprecated = "def old(x):\n    warnings.warn('old', PendingDeprecationWarning)\n    return new(x)\nold(1)";
    assert_eq!(fixed(rule, deprecated), "new(1)");
    for src in [
        "def wrap(x): return float(curve(x))",
        "def w(x): return f(y=x)",
        "@deprecated('old')\ndef f(x): return g(x)",
        "class C:\n    def run(self): return self.go()",
        "class C:\n    def f(cls,x): return cls.g(x)",
    ] {
        assert_eq!(marked(rule, src).len(), 1, "{src}");
    }
    for src in [
        "__all__=['f']\ndef f(x): return g(x)",
        "def f(): return g()",
        "def f(x): return g(x, 2)",
        "def f(x): return x.pipe(x).pipe(x)",
        "@cache\ndef f(x): return g(x)",
        "class C:\n    def f(self): return self.g(self)",
        "class C:\n    def __len__(self): return self.size()",
    ] {
        assert_eq!(marked(rule, src), [""; 0], "{src}");
    }
}

#[test]
fn record_without_namedtuple() {
    let rule = "record-without-namedtuple";
    let before = "from dataclasses import dataclass\n\n\n@dataclass(frozen=True, slots=True)\nclass Order:\n    price: float\n    quantity: int = 1";
    let after = "from typing import NamedTuple\n\n\nclass Order(NamedTuple):\n    price: float\n    quantity: int = 1";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);
    for dec in [
        "attrs.define(frozen=True)",
        "attr.s(frozen=True, order=False)",
        "attrs.frozen()",
        "frozen",
        "pydantic.dataclasses.dataclass(frozen=True)",
    ] {
        let src = format!("@{dec}\nclass C:\n    x: int");
        assert!(fixed(rule, &src).contains("class C(NamedTuple):"));
    }
    for body in [
        "x: 'Optional[list[int]]'",
        "x: np.ndarray",
        "_x: int",
        "x:int=field()",
        "x:int\n    def __post_init__(self): pass",
        "a:int\n    b:int\n    c:int\n    d:int\n    e:int",
    ] {
        let src = format!("@attrs.frozen()\nclass C:\n    {body}");
        assert_eq!(marked(rule, &src), [""; 0]);
    }
    for options in [
        "eq=False",
        "order=True",
        "kw_only=True",
        "repr=False",
        "slots=None",
        "unsafe_hash=True",
    ] {
        let src = format!("@dataclass(frozen=True, {options})\nclass C:\n    x:int");
        assert_eq!(marked(rule, &src), [""; 0]);
    }
    let src = "@dataclass(frozen=True)\nclass C:\n    x:int\n    def f(self): pass";
    let result = xpx::check_source(src, Path::new("x.py"), &rules(rule));
    assert_eq!(result.diagnostics.len(), 1);
    assert!(result.diagnostics[0].fix.is_none());
}

#[test]
fn multiline_attribute_fallback() {
    let source = "answer = (item\n    .value) if hasattr(item, 'value') else item.old";
    assert_eq!(fixed("hasattr-probe", source), "answer = item.value");
}

#[test]
fn ambiguous_imports_and_module_comprehensions() {
    assert_eq!(
        marked(
            "json-without-type",
            "import other as json\nimport json\ndef read(x): return json.loads(x)"
        ),
        [""; 0]
    );
    assert_eq!(
        marked(
            "import-side-effect",
            "import os\nclass C: pass\nvalues = [os.getenv(k) for k in keys]"
        ),
        ["os.getenv"]
    );
}

#[test]
fn vague_module_name() {
    let rule_set = rules("vague-module-name");
    for path in [
        "orders/utils.py",
        "pkg/config.py",
        "pkg/helpers/__init__.py",
        "common.py",
        "types/__init__.py",
    ] {
        let res = xpx::check_source("x = 1\n", Path::new(path), &rule_set);
        assert_eq!(res.diagnostics.len(), 1, "{path}");
        assert_eq!(res.diagnostics[0].location.line.get(), 1, "{path}");
    }
    for path in [
        "orders/dates.py",
        "pkg/utils/dates.py",
        "orders/utils.txt",
        "__init__.py",
    ] {
        let res = xpx::check_source("x = 1\n", Path::new(path), &rule_set);
        assert!(res.diagnostics.is_empty(), "{path}");
    }
}

#[test]
fn wildcard_import() {
    let rule = "wildcard-import";
    let before = "from billing.models import *\n\nx = Order()\ny = Invoice()\n";
    let after = "from billing.models import Invoice, Order\n\nx = Order()\ny = Invoice()\n";
    assert_eq!(marked(rule, before), ["from billing.models import *"]);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);

    // NumPy star import is handled by numpy/numpy-import-alias, not python/wildcard-import.
    assert_eq!(marked(rule, "from numpy import *\n"), [""; 0]);

    // Relative star imports are flagged.
    assert_eq!(
        marked(rule, "from .models import *\n"),
        ["from .models import *"]
    );

    // Multiple star imports withhold autofix.
    let multi = "from a import *\nfrom b import *\nx = Foo()\n";
    let res = xpx::check_source(multi, Path::new("example.py"), &rules(rule));
    assert_eq!(res.diagnostics.len(), 2);
    assert!(res.diagnostics.iter().all(|d| d.fix.is_none()));
}

#[test]
fn test_suppressed_health_check() {
    let rule_set = rules("test-suppressed-health-check");
    let test_file = Path::new("tests/test_sample.py");
    for src in [
        "@settings(suppress_health_check=[HealthCheck.function_scoped_fixture])\ndef test_a(): pass\n",
        "@settings(deadline=None, suppress_health_check=[hypothesis.HealthCheck.differing_executors])\ndef test_b(): pass\n",
        "@settings(suppress_health_check=list(HealthCheck))\ndef test_c(): pass\n",
        "@settings(suppress_health_check=HealthCheck.all())\ndef test_d(): pass\n",
    ] {
        let res = xpx::check_source(src, test_file, &rule_set);
        assert_eq!(res.diagnostics.len(), 1, "{src}");
        let (out, applied) = apply_fixes(src, &res.diagnostics, true);
        assert_eq!(applied, 1, "{src}");
        assert!(!out.contains("suppress_health_check"), "{out}");
    }
    // Non-correctness health checks and non-test paths are ignored.
    let ok = "@settings(suppress_health_check=[HealthCheck.too_slow, HealthCheck.filter_too_much])\ndef test_ok(): pass\n";
    assert!(
        xpx::check_source(ok, test_file, &rule_set)
            .diagnostics
            .is_empty()
    );
    let non_test =
        "@settings(suppress_health_check=[HealthCheck.function_scoped_fixture])\ndef f(): pass\n";
    assert!(
        xpx::check_source(non_test, Path::new("app.py"), &rule_set)
            .diagnostics
            .is_empty()
    );
}

#[test]
fn test_rerun() {
    let rule_set = rules("test-rerun");
    let test_file = Path::new("test_worker.py");
    let before = "@pytest.mark.flaky(reruns=3)\ndef test_worker():\n    pass\n";
    let res = xpx::check_source(before, test_file, &rule_set);
    assert_eq!(res.diagnostics.len(), 1);
    let (out, applied) = apply_fixes(before, &res.diagnostics, true);
    assert_eq!(applied, 1);
    assert_eq!(out, "def test_worker():\n    pass\n");

    for src in [
        "@mark.flaky\ndef test_a(): pass\n",
        "pytestmark = pytest.mark.flaky(reruns=2)\n",
        "import flaky\n",
        "import flaky.flaky_decorator\n",
        "from flaky import flaky\n",
        "from flaky.utils import helper\n",
    ] {
        let res = xpx::check_source(src, test_file, &rule_set);
        assert_eq!(res.diagnostics.len(), 1, "{src}");
    }

    // Non-test file is ignored.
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

    let before = "@pytest.mark.skip(reason=\"fails on CI\")\ndef test_total():\n    pass\n";
    let res = xpx::check_source(before, test_file, &rule_set);
    assert_eq!(res.diagnostics.len(), 1);
    let (out, applied) = apply_fixes(before, &res.diagnostics, true);
    assert_eq!(applied, 1);
    assert_eq!(out, "def test_total():\n    pass\n");

    let xfail = "@pytest.mark.xfail(reason=\"rounding\", strict=False)\ndef test_x():\n    pass\n";
    let res = xpx::check_source(xfail, test_file, &rule_set);
    assert_eq!(res.diagnostics.len(), 1);
    let (out, applied) = apply_fixes(xfail, &res.diagnostics, true);
    assert_eq!(applied, 1);
    assert_eq!(
        out,
        "@pytest.mark.xfail(reason=\"rounding\", strict=True)\ndef test_x():\n    pass\n"
    );

    for src in [
        "@unittest.skip('wip')\ndef test_u(): pass\n",
        "@mark.skip\nclass TestA: pass\n",
        "pytestmark = pytest.mark.skip(reason='all')\n",
        "pytest.param(1, marks=pytest.mark.skip)\n",
    ] {
        let res = xpx::check_source(src, test_file, &rule_set);
        assert_eq!(res.diagnostics.len(), 1, "{src}");
    }

    for ok in [
        "@pytest.mark.skipif(True, reason='win')\ndef test_ok(): pass\n",
        "@pytest.mark.xfail(reason='strict default')\ndef test_ok2(): pass\n",
        "@pytest.mark.xfail(strict=True)\ndef test_ok3(): pass\n",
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
fn toml_without_tomllib() {
    let rule = "toml-without-tomllib";
    assert_eq!(
        fixed(rule, "from tomli import loads\n"),
        "from tomllib import loads\n"
    );
    assert_eq!(
        fixed(rule, "import tomli as tomllib\n"),
        "import tomllib as tomllib\n"
    );

    // Bare `import tomli`, submodule imports, and `toml.load`/`loads` are diagnostic-only.
    for src in [
        "import tomli\n",
        "from tomli._parser import load\n",
        "import toml\ntoml.load(path)\n",
        "import toml\ntoml.loads(text)\n",
    ] {
        let res = xpx::check_source(src, Path::new("example.py"), &rules(rule));
        assert_eq!(res.diagnostics.len(), 1, "{src}");
        assert!(res.diagnostics[0].fix.is_none(), "{src}");
    }

    // Fallback imports inside try/if and toml.dump/dumps are ignored.
    for ok in [
        "try:\n    import tomllib\nexcept ModuleNotFoundError:\n    import tomli as tomllib\n",
        "if sys.version_info < (3, 11):\n    from tomli import loads\n",
        "import toml\ntoml.dumps({'a': 1})\ntoml.dump({'a': 1}, f)\n",
    ] {
        assert_eq!(marked(rule, ok), [""; 0], "{ok}");
    }
}

#[test]
fn strptime_without_fromisoformat() {
    let rule = "strptime-without-fromisoformat";
    // Variant 0: module-qualified .date()
    assert_eq!(
        fixed(
            rule,
            "import datetime as dt\n\ndef f(text: str):\n    return dt.datetime.strptime(text, \"%Y-%m-%d\").date()\n"
        ),
        "import datetime as dt\n\ndef f(text: str):\n    return dt.date.fromisoformat(text)\n"
    );
    // Variant 1: bare datetime with `date` imported from `datetime`
    assert_eq!(
        fixed(
            rule,
            "from datetime import date, datetime\n\ndef trading_day(text: str) -> date:\n    return datetime.strptime(text, \"%Y-%m-%d\").date()\n"
        ),
        "from datetime import date, datetime\n\ndef trading_day(text: str) -> date:\n    return date.fromisoformat(text)\n"
    );
    // Variant 2: bare datetime without `date` imported (even with `.date()`!)
    assert_eq!(
        fixed(
            rule,
            "from datetime import datetime\n\ndef f(text: str):\n    return datetime.strptime(text, \"%Y-%m-%d\").date()\n"
        ),
        "from datetime import datetime\n\ndef f(text: str):\n    return datetime.fromisoformat(text).date()\n"
    );
    // Variant 2 & 3: full ISO datetime formats with T/space, .%f, %z
    assert_eq!(
        fixed(
            rule,
            "from datetime import datetime\ndatetime.strptime(s, \"%Y-%m-%dT%H:%M:%S.%f%z\")\n"
        ),
        "from datetime import datetime\ndatetime.fromisoformat(s)\n"
    );
    assert_eq!(
        fixed(
            rule,
            "import datetime\ndatetime.datetime.strptime(s, \"%Y-%m-%d %H:%M:%S\")\n"
        ),
        "import datetime\ndatetime.datetime.fromisoformat(s)\n"
    );
    // Non-ISO formats and dynamic format strings are ignored.
    for ok in [
        "datetime.strptime(text, \"%d-%m-%Y\").date()\n",
        "datetime.strptime(text, \"%Y/%m/%d\")\n",
        "datetime.strptime(text, fmt)\n",
    ] {
        assert_eq!(marked(rule, ok), [""; 0], "{ok}");
    }
}

#[test]
fn unpacked_comprehension() {
    let rule = "unpacked-comprehension";
    let before = "def row(model, limits):\n    out = {\"id\": model.id, **{f\"limit_{k}\": v for k, v in limits.items()}}\n    return out\n";
    let after = "def row(model, limits):\n    out = {\"id\": model.id}\n    for k, v in limits.items():\n        out[f\"limit_{k}\"] = v\n    return out\n";
    assert_eq!(
        marked(rule, before),
        ["**{f\"limit_{k}\": v for k, v in limits.items()}"]
    );
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);

    // Return statement and previously-used target withhold autofix.
    let ret = "def row(model, limits):\n    return {\"id\": model.id, **{k: v for k, v in limits.items()}}\n";
    let res = xpx::check_source(ret, Path::new("example.py"), &rules(rule));
    assert_eq!(res.diagnostics.len(), 1);
    assert!(res.diagnostics[0].fix.is_none());

    let reused = "def row(limits):\n    out = {}\n    out = {\"a\": 1, **{k: v for k, v in limits.items()}}\n    return out\n";
    let res = xpx::check_source(reused, Path::new("example.py"), &rules(rule));
    assert_eq!(res.diagnostics.len(), 1);
    assert!(res.diagnostics[0].fix.is_none());

    // Plain dict unpacking is fine.
    assert_eq!(marked(rule, "x = {\"id\": 1, **extra}\n"), [""; 0]);
}

#[test]
fn setdefault_without_defaultdict() {
    let rule = "setdefault-without-defaultdict";
    let before = "def by_market(offers: list[Offer]) -> dict[str, list[Offer]]:\n    found: dict[str, list[Offer]] = {}\n    for offer in offers:\n        found.setdefault(offer.market, []).append(offer)\n    return found\n";
    let out = fixed(rule, before);
    assert!(
        out.starts_with("from collections import defaultdict\n"),
        "{out}"
    );
    assert!(
        out.contains("found: defaultdict[str, list[Offer]] = defaultdict(list)"),
        "{out}"
    );
    assert!(out.contains("found[offer.market].append(offer)"), "{out}");

    // Module-level dict with set() and dict() factories.
    assert!(
        fixed(
            rule,
            "groups = dict()\ngroups.setdefault(k, set()).add(v)\n"
        )
        .contains("groups = defaultdict(set)\ngroups[k].add(v)")
    );
    assert!(
        fixed(rule, "nested = {}\nnested.setdefault(k, {})['x'] = 1\n")
            .contains("nested = defaultdict(dict)\nnested[k]['x'] = 1")
    );

    // Parameters, non-empty dicts, attributes, and non-container defaults are ignored.
    for ok in [
        "def f(found, k, v):\n    found.setdefault(k, []).append(v)\n",
        "def f(k, v):\n    found = {'a': []}\n    found.setdefault(k, []).append(v)\n",
        "def f(obj, k, v):\n    obj.found.setdefault(k, []).append(v)\n",
        "def f(k):\n    found = {}\n    found.setdefault(k, 0)\n",
    ] {
        assert_eq!(marked(rule, ok), [""; 0], "{ok}");
    }
}

#[test]
fn slotted_base_without_slots() {
    let rule = "slotted-base-without-slots";
    let before = "class Quote:\n    __slots__ = (\"symbol\", \"price\")\n\n    def __init__(self, symbol: str, price: float) -> None:\n        self.symbol = symbol\n        self.price = price\n\n\nclass SizedQuote(Quote):\n    def __init__(self, symbol: str, price: float, size: int) -> None:\n        super().__init__(symbol, price)\n        self.size = size\n";
    let after = "class Quote:\n    __slots__ = (\"symbol\", \"price\")\n\n    def __init__(self, symbol: str, price: float) -> None:\n        self.symbol = symbol\n        self.price = price\n\n\nclass SizedQuote(Quote):\n    __slots__ = (\"size\",)\n\n    def __init__(self, symbol: str, price: float, size: int) -> None:\n        super().__init__(symbol, price)\n        self.size = size\n";
    assert_eq!(marked(rule, before).len(), 1);
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(fixed(rule, before), after);

    // Chained slotted base (grandparent -> parent -> child) and empty slots.
    let chain = "class A(ABC):\n    __slots__ = ('x',)\n\nclass B(A):\n    __slots__ = ('y',)\n\nclass C(B):\n    def show(self):\n        return self.x\n";
    let out = fixed(rule, chain);
    assert!(out.contains("class C(B):\n    __slots__ = ()\n"), "{out}");

    // Exemptions: base with __dict__ in __slots__, dataclass/attrs, uses vars/__dict__/cached_property, multiple bases.
    for ok in [
        "class Base:\n    __slots__ = ('x', '__dict__')\nclass Sub(Base):\n    pass\n",
        "class Base:\n    __slots__ = ('x',)\n@dataclass(slots=True)\nclass Sub(Base):\n    y: int\n",
        "class Base:\n    __slots__ = ('x',)\nclass Sub(Base):\n    def dump(self):\n        return vars(self)\n",
        "class Base:\n    __slots__ = ('x',)\nclass Mix:\n    pass\nclass Sub(Base, Mix):\n    pass\n",
    ] {
        assert_eq!(marked(rule, ok), [""; 0], "{ok}");
    }
}

#[test]
fn symbol_alias() {
    let rule = "symbol-alias";
    // Variant 0 (assignment) and Variant 2 (empty subclass) with caller rewriting.
    let before = "class OrderClient:\n    pass\n\ndef load_orders(c):\n    return c\n\nclass LegacyClient(OrderClient):\n    pass\n\nfetch_orders = load_orders\n\nclient = LegacyClient()\norders = fetch_orders(client)\n";
    let out = fixed(rule, before);
    assert!(out.contains("client = OrderClient()"), "{out}");
    assert!(out.contains("orders = load_orders(client)"), "{out}");
    assert!(!out.contains("LegacyClient"), "{out}");
    assert!(!out.contains("fetch_orders"), "{out}");

    // Variant 1 (PEP 695 type alias).
    let pep695 = "class Order:\n    pass\n\ntype OldOrder = Order\nx: OldOrder\n";
    let out = fixed(rule, pep695);
    assert!(out.contains("x: Order"), "{out}");
    assert!(!out.contains("OldOrder"), "{out}");

    // Variant 3 (@property returning public self.attr), Variant 4 (TypeAlias), Variant 5 (dotted base).
    let extra = "from typing import TypeAlias\n\nOldName: TypeAlias = pkg.Canonical\n\nclass Sub(pkg.Service):\n    \"\"\"doc\"\"\"\n    ...\n\nclass Holder:\n    @property\n    def price(self):\n        return self.amount\n";
    assert_eq!(marked(rule, extra).len(), 3);

    // Exemptions: uppercase constants, discard, dunder, script var from earlier non-name assign,
    // compound type alias, exception/protocol/ABC/BaseModel/Enum subclasses, private @property.
    for ok in [
        "DEFAULT_TIMEOUT = 30\nTIMEOUT = DEFAULT_TIMEOUT\n",
        "_ = OrderClient\n__all__ = ['OrderClient']\n",
        "df = load()\nresult = df\n",
        "type Row = tuple[str, float]\n",
        "class MyError(Exception):\n    pass\n",
        "class MyProto(Protocol):\n    pass\n",
        "class Holder:\n    @property\n    def price(self):\n        return self._price\n",
    ] {
        assert_eq!(marked(rule, ok), [""; 0], "{ok}");
    }
}

#[test]
fn repeated_block() {
    let rule = "repeated-block";
    // Case B: repeated assignments returning a dict.
    let before = "def build_features(base):\n    north_net = base[\"north_import\"] - base[\"north_export\"]\n    north_total = base[\"north_import\"] + base[\"north_export\"]\n    south_net = base[\"south_import\"] - base[\"south_export\"]\n    south_total = base[\"south_import\"] + base[\"south_export\"]\n    east_net = base[\"east_import\"] - base[\"east_export\"]\n    east_total = base[\"east_import\"] + base[\"east_export\"]\n    return {\n        \"north_net\": north_net,\n        \"north_total\": north_total,\n        \"south_net\": south_net,\n        \"south_total\": south_total,\n        \"east_net\": east_net,\n        \"east_total\": east_total,\n    }\n";
    assert_eq!(marked(rule, before).len(), 1);
    let out = fixed(rule, before);
    assert!(out.contains("derived = {}"), "{out}");
    assert!(
        out.contains("for part in (\"north\", \"south\", \"east\"):"),
        "{out}"
    );
    assert!(
        out.contains(
            "derived[f\"{part}_net\"] = base[f\"{part}_import\"] - base[f\"{part}_export\"]"
        ),
        "{out}"
    );
    assert!(out.contains("return derived"), "{out}");

    // Case A: side-effecting string-only variation.
    let side_effect = "def record(sink, values):\n    raw = values.get(\"north_in\", 0)\n    sink[\"north_out\"] = raw * 2\n    raw = values.get(\"south_in\", 0)\n    sink[\"south_out\"] = raw * 2\n    raw = values.get(\"east_in\", 0)\n    sink[\"east_out\"] = raw * 2\n    return sink\n";
    let out = fixed(rule, side_effect);
    assert!(
        out.contains("for part in (\"north\", \"south\", \"east\"):"),
        "{out}"
    );
    assert!(out.contains("sink[f\"{part}_out\"] = raw * 2"), "{out}");

    // Negatives: single statements (s=1), only 2 groups (k=2), different functions,
    // no shared separator-bounded prefix/suffix, or two independent varying names.
    for ok in [
        "def single_stmt(base):\n    d = {}\n    d |= north_features(base)\n    d |= south_features(base)\n    d |= east_features(base)\n    return d\n",
        "def only_two(base):\n    north_a = base[\"north_x\"]\n    north_b = base[\"north_y\"]\n    south_a = base[\"south_x\"]\n    south_b = base[\"south_y\"]\n    return north_a, north_b, south_a, south_b\n",
        "def different_calls(base):\n    a_x = f1(base[\"a_in\"])\n    a_y = g(a_x)\n    b_x = f2(base[\"b_in\"])\n    b_y = g(b_x)\n    c_x = f3(base[\"c_in\"])\n    c_y = g(c_x)\n    return a_y, b_y, c_y\n",
        "def no_sep(base):\n    apple = base[\"apple\"]\n    apricot = apple + 1\n    apply = base[\"apply\"]\n    apron = apply + 1\n    appx = base[\"appx\"]\n    appz = appx + 1\n    return apricot, apron, appz\n",
    ] {
        assert_eq!(marked(rule, ok), [""; 0], "{ok}");
    }
}

#[test]
fn audit6_python_regressions() {
    let check_one_no_fix = |rule: &str, src: &str| {
        let res = xpx::check_source(src, Path::new("example.py"), &rules(rule));
        assert!(res.syntax_error.is_none());
        assert_eq!(res.diagnostics.len(), 1, "{rule}: {src}");
        assert!(res.diagnostics[0].fix.is_none(), "{rule}: expected no fix");
    };

    // 1. Safe import-alias must not capture shadowed soft-keyword local `match`.
    check_one_no_fix(
        "import-alias",
        "from re import match as m\n\ndef f(text):\n    match = 'prefix'\n    return m(match, text)\n",
    );

    // 2. render() preserves parens on top-level tuples in comprehensions/insert/parameter-alias.
    let tup_comp = "def f(pairs):\n    return [\n        (a, b)\n        for a,\n            b in pairs\n    ]\n";
    let fixed_comp = fixed("comprehension-multi-line", tup_comp);
    assert!(fixed_comp.contains("found.append((a, b))"), "{fixed_comp}");
    assert!(fixed_comp.contains("for a, b in pairs:"), "{fixed_comp}");

    let tup_insert = "def f(pairs):\n    out = []\n    for a, b in pairs:\n        out.insert(0, (a, b))\n    return out\n";
    let fixed_ins = fixed("front-insert-in-loop", tup_insert);
    assert!(fixed_ins.contains("out.append((a, b))"), "{fixed_ins}");

    let tup_alias = "def f(**kw):\n    return kw.pop('a', None) or kw.pop('b', (1, 2))\n";
    let fixed_pa = fixed("parameter-alias", tup_alias);
    assert!(fixed_pa.contains("kw.pop('a', (1, 2))"), "{fixed_pa}");

    // 3. Multiline call receiver hoisted out of outer call gets parenthesized.
    let ml_call = "def f(df):\n    return consume(\n        df\n        .dropna()\n        .reset_index()\n    )\n";
    let fixed_ml = fixed("multi-line-call-argument", ml_call);
    assert!(fixed_ml.contains("reset_index_result = ("), "{fixed_ml}");

    // 4. elapsed-without-perf-counter withholds fix when start has multiple bindings.
    check_one_no_fix(
        "elapsed-without-perf-counter",
        "import time\ndef f(start=None):\n    if start is None:\n        start = time.time()\n    return time.time() - start\n",
    );

    // 5. pass-through-function withholds inline when module-level reference precedes target definition.
    check_one_no_fix(
        "pass-through-function",
        "def wrapper(x):\n    return target(x)\nalias = wrapper\ndef target(x):\n    return x + 1\n",
    );

    // 6. record-without-namedtuple withholds fix when NamedTuple is only imported under TYPE_CHECKING.
    check_one_no_fix(
        "record-without-namedtuple",
        "from typing import TYPE_CHECKING\nfrom dataclasses import dataclass\nif TYPE_CHECKING:\n    from typing import NamedTuple\n@dataclass(frozen=True)\nclass Order:\n    id: int\n    total: float\n",
    );
}

#[test]
fn audit7a_python_regressions() {
    let check_one_no_fix = |rule: &str, src: &str| {
        let res = xpx::check_source(src, Path::new("example.py"), &rules(rule));
        assert!(res.syntax_error.is_none());
        assert_eq!(res.diagnostics.len(), 1, "{rule}: {src}");
        assert!(res.diagnostics[0].fix.is_none(), "{rule}: expected no fix");
    };

    // 1. repeated-block distinguishes BoolOp `and` vs `or`.
    let diff_boolop = "def f(base):\n    north_a = base[\"north_x\"] and base[\"north_y\"]\n    north_b = north_a\n    south_a = base[\"south_x\"] or base[\"south_y\"]\n    south_b = south_a\n    east_a = base[\"east_x\"] and base[\"east_y\"]\n    east_b = east_a\n    return north_b, south_b, east_b\n";
    assert_eq!(marked("repeated-block", diff_boolop), [""; 0]);

    // 2. repeated-block retries shorter valid 3-group prefix when a 4th shape-matching group has incompatible names.
    let prefix3 = "def record(sink, values):\n    raw = values.get(\"north_in\", 0)\n    sink[\"north_out\"] = raw * 2\n    raw = values.get(\"south_in\", 0)\n    sink[\"south_out\"] = raw * 2\n    raw = values.get(\"east_in\", 0)\n    sink[\"east_out\"] = raw * 2\n    raw = values.get(\"unrelated\", 0)\n    sink[\"other\"] = raw * 2\n    return sink\n";
    assert_eq!(marked("repeated-block", prefix3).len(), 1);
    assert!(fixed("repeated-block", prefix3).contains("sink[\"other\"] = raw * 2"));

    // 3. strptime-without-fromisoformat ignores shadowed datetime, respects lexical date import, and parenthesizes yield.
    assert_eq!(
        marked(
            "strptime-without-fromisoformat",
            "def f(datetime, text):\n    return datetime.strptime(text, \"%Y-%m-%d\")\n"
        ),
        [""; 0]
    );
    let scoped_date = "from datetime import datetime\n\ndef other():\n    from datetime import date\n    return date\n\ndef parse(text):\n    return datetime.strptime(text, \"%Y-%m-%d\").date()\n";
    let fixed_scoped = fixed("strptime-without-fromisoformat", scoped_date);
    assert!(
        fixed_scoped.contains("return datetime.fromisoformat(text).date()"),
        "{fixed_scoped}"
    );
    let yield_arg = "from datetime import datetime\n\ndef gen():\n    return datetime.strptime((yield text), \"%Y-%m-%d\")\n";
    let fixed_yield = fixed("strptime-without-fromisoformat", yield_arg);
    assert!(
        fixed_yield.contains("datetime.fromisoformat((yield text))"),
        "{fixed_yield}"
    );

    // 4. slotted-base-without-slots resolves base lexically and withholds fix on class-variable conflict.
    let nested_shadow = "def helper():\n    class Base:\n        __slots__ = (\"x\",)\n\nclass Base:\n    pass\n\nclass Sub(Base):\n    pass\n";
    assert_eq!(marked("slotted-base-without-slots", nested_shadow), [""; 0]);
    check_one_no_fix(
        "slotted-base-without-slots",
        "class Base:\n    __slots__ = (\"x\",)\n\nclass Sub(Base):\n    size = 0\n    def __init__(self, size):\n        self.size = size\n",
    );

    // 5. setdefault-without-defaultdict detects inside comprehensions, checks builtin factory, and counts AST calls structurally.
    let comp_sd = "def f(keys):\n    d = {}\n    return [d.setdefault(k, []) for k in keys]\n";
    assert_eq!(marked("setdefault-without-defaultdict", comp_sd).len(), 1);
    assert!(
        fixed("setdefault-without-defaultdict", comp_sd).contains("d = defaultdict(list)"),
        "{}",
        fixed("setdefault-without-defaultdict", comp_sd)
    );
    check_one_no_fix(
        "setdefault-without-defaultdict",
        "def f(keys):\n    list = custom_list\n    d = {}\n    d.setdefault(keys[0], [])\n",
    );
    let paren_two =
        "def f(k1, k2):\n    d = {}\n    (d).setdefault(k1, [])\n    d .setdefault(k2, [])\n";
    let res = xpx::check_source(
        paren_two,
        Path::new("example.py"),
        &rules("setdefault-without-defaultdict"),
    );
    assert_eq!(res.diagnostics.len(), 2);
    assert!(res.diagnostics.iter().all(|d| d.fix.is_none()));

    // 6. symbol-alias withholds fix when canonical binding is rebound later.
    check_one_no_fix(
        "symbol-alias",
        "class Client:\n    pass\n\nLegacy = Client\nClient = make_client()\nx = Legacy()\n",
    );

    // 7. unpacked-comprehension withholds fix when another statement shares the assignment's physical line.
    check_one_no_fix(
        "unpacked-comprehension",
        "def f(pairs):\n    out = {**{k: v for k, v in pairs}}; return out\n",
    );
}

#[test]
fn council_python_import_alias_regressions() {
    // Module-level renames are Unsafe (may be re-exported); local and redundant X as X stay Safe.
    let module_src = "from .filters import FILTERS as DEFAULT_FILTERS\nx = DEFAULT_FILTERS\n";
    let res = xpx::check_source(module_src, Path::new("example.py"), &rules("import-alias"));
    assert_eq!(res.diagnostics.len(), 1);
    assert_eq!(
        xpx::diagnostic::apply_fixes(module_src, &res.diagnostics, false).1,
        0
    );
    assert_eq!(
        xpx::diagnostic::apply_fixes(module_src, &res.diagnostics, true).1,
        1
    );

    let local_src =
        "def f():\n    from billing.invoices import Invoice as Bill\n    return Bill()\n";
    let local_res = xpx::check_source(local_src, Path::new("example.py"), &rules("import-alias"));
    assert_eq!(local_res.diagnostics.len(), 1);
    assert_eq!(
        xpx::diagnostic::apply_fixes(local_src, &local_res.diagnostics, false).1,
        1
    );

    let redundant_src = "from a import B as B\n";
    let red_res = xpx::check_source(
        redundant_src,
        Path::new("example.py"),
        &rules("import-alias"),
    );
    assert_eq!(red_res.diagnostics.len(), 1);
    assert_eq!(
        xpx::diagnostic::apply_fixes(redundant_src, &red_res.diagnostics, false).1,
        1
    );

    // Unaliasing to a private __name referenced inside a class scope is withheld (Python mangling).
    let mangled_src =
        "from pkg import __value as v\nclass C:\n    def f(self):\n        return v\n";
    let mangled_res =
        xpx::check_source(mangled_src, Path::new("example.py"), &rules("import-alias"));
    assert_eq!(mangled_res.diagnostics.len(), 1);
    assert!(mangled_res.diagnostics[0].fix.is_none());
}

#[test]
fn source_derived_name_checks_declarations_literals_word_splitting_and_allowlists() {
    use std::path::PathBuf;
    use xpx::config::ReferencesConfig;

    let rule_set = rules("source-derived-name");
    let source = r#"from typing import Literal

class WebelModel:
    pass

def compute_mstl_score(hynd_man_rate: float, ok: int) -> Literal["box-cox", "webbing", "mstl_" "fast", "distortion"]:
    hynd_man_rate = float(hynd_man_rate)
    webel_value = hynd_man_rate + 1
    webel_value += 2
    webel_value = 3
    mullerian = 1
    web_el = 2
    distortion = 3
    webel_compat = 4
    fn = lambda webel_arg: webel_arg
    for webel_item in [1]:
        pass
    return "webbing"
"#;

    let cfg = Config::with_references(
        Path::new("/proj"),
        ReferencesConfig {
            name_paths: vec![PathBuf::from("src")],
            banned_words: vec![
                "webel".to_string(),
                "mstl".to_string(),
                "hyndman".to_string(),
                "boxcox".to_string(),
                "muller".to_string(),
                "distortion".to_string(),
            ],
            allowed_names: vec!["distortion".to_string(), "webel_compat".to_string()],
            ..ReferencesConfig::default()
        },
    );

    // Outside `name-paths`: stays silent.
    let outside =
        xpx::check_source_with_config(source, Path::new("/proj/tests/test_m.py"), &rule_set, &cfg);
    assert!(outside.diagnostics.is_empty());

    let res =
        xpx::check_source_with_config(source, Path::new("/proj/src/model.py"), &rule_set, &cfg);
    assert!(res.syntax_error.is_none());
    let spans: Vec<&str> = res
        .diagnostics
        .iter()
        .map(|d| &source[usize::from(d.range.start())..usize::from(d.range.end())])
        .collect();
    assert_eq!(
        spans,
        vec![
            "WebelModel",
            "compute_mstl_score",
            "hynd_man_rate",
            "\"box-cox\"",
            "\"mstl_\" \"fast\"",
            "webel_value",
            "webel_arg",
            "webel_item",
        ]
    );
}

#[test]
fn source_derived_name_handles_rebinding_scopes_allowlist_separators_and_unicode() {
    use xpx::config::ReferencesConfig;

    let rule_set = rules("source-derived-name");
    let reg_src = "webel_global = 1

def reset():
    global webel_global
    webel_global = 2

def outer():
    webel_outer = 1
    def inner():
        nonlocal webel_outer
        webel_outer = 2
    xs = [(webel_outer := x) for x in [1]]
    ys = [(webel_walrus := x) for x in [1]]
    try:
        webel_try = 1
    except Exception as webel_try:
        pass
    box_cox = 1
    boxcox_model = 2
    webelβ = 3
    hynd_man2 = 4
    return xs, ys, box_cox, boxcox_model, webelβ, hynd_man2
";
    let reg_cfg = Config::with_references(
        Path::new("/proj"),
        ReferencesConfig {
            banned_words: vec![
                "webel".to_string(),
                "boxcox".to_string(),
                "hyndman".to_string(),
            ],
            allowed_names: vec!["box_cox".to_string()],
            ..ReferencesConfig::default()
        },
    );
    let out_of_proj =
        xpx::check_source_with_config(reg_src, Path::new("/other/outside.py"), &rule_set, &reg_cfg);
    assert!(
        out_of_proj.diagnostics.is_empty(),
        "without name-paths, files outside project_root must not be checked: {:?}",
        out_of_proj.diagnostics
    );

    let reg_res =
        xpx::check_source_with_config(reg_src, Path::new("/proj/src/reg.py"), &rule_set, &reg_cfg);
    assert!(reg_res.syntax_error.is_none());
    let reg_spans: Vec<(usize, &str)> = reg_res
        .diagnostics
        .iter()
        .map(|d| {
            (
                d.location.line.get(),
                &reg_src[usize::from(d.range.start())..usize::from(d.range.end())],
            )
        })
        .collect();
    assert_eq!(
        reg_spans,
        vec![
            (1, "webel_global"),
            (8, "webel_outer"),
            (13, "webel_walrus"),
            (15, "webel_try"),
            (19, "boxcox_model"),
            (21, "hynd_man2"),
        ]
    );
}

#[test]
fn source_derived_name_literal_import_resolution() {
    let reg_cfg = Config::parse_xpx_toml(
        "[references]\nbanned-words = [\"webel\"]\n",
        Path::new("/proj"),
        None,
    )
    .expect("valid config");
    let rule_set = RuleSet::from_selectors(&["python/source-derived-name".to_string()], &[])
        .expect("valid rule");

    // Competing conditional import or wildcard-import shadowing of `Literal` must not match,
    // while `typing` / `typing_extensions` compatibility fallbacks MUST still match.
    let ambiguous_lit = "from other import Literal\nif False:\n    from typing import Literal\ndef f(x: Literal['webel']) -> None:\n    pass\n";
    let amb_res = xpx::check_source_with_config(
        ambiguous_lit,
        Path::new("/proj/src/amb.py"),
        &rule_set,
        &reg_cfg,
    );
    assert!(amb_res.diagnostics.is_empty(), "{:?}", amb_res.diagnostics);

    let star_lit = "from other import *\ndef f(x: Literal['webel'], y: typing.Literal['webel']) -> None:\n    pass\n";
    let star_res = xpx::check_source_with_config(
        star_lit,
        Path::new("/proj/src/star.py"),
        &rule_set,
        &reg_cfg,
    );
    assert!(
        star_res.diagnostics.is_empty(),
        "{:?}",
        star_res.diagnostics
    );

    let compat_lit = "try:\n    from typing import Literal\nexcept ImportError:\n    from typing_extensions import Literal\ndef f(x: Literal['webel']) -> None:\n    pass\n";
    let compat_res = xpx::check_source_with_config(
        compat_lit,
        Path::new("/proj/src/compat.py"),
        &rule_set,
        &reg_cfg,
    );
    assert_eq!(
        compat_res.diagnostics.len(),
        1,
        "{:?}",
        compat_res.diagnostics
    );

    // Postponed annotation where `Literal` is bound later to an unrelated object (including
    // class-local shadowing of a module `from typing import Literal`) must not match.
    let postponed_lit = "from __future__ import annotations\ndef f(x: Literal['webel']) -> None:\n    pass\nclass Literal:\n    pass\n";
    let post_res = xpx::check_source_with_config(
        postponed_lit,
        Path::new("/proj/src/postponed.py"),
        &rule_set,
        &reg_cfg,
    );
    assert!(
        post_res.diagnostics.is_empty(),
        "{:?}",
        post_res.diagnostics
    );

    let class_shadow_lit = "from __future__ import annotations\nfrom typing import Literal\nclass A:\n    x: Literal['webel']\n    class Literal:\n        pass\n";
    let shadow_res = xpx::check_source_with_config(
        class_shadow_lit,
        Path::new("/proj/src/shadow.py"),
        &rule_set,
        &reg_cfg,
    );
    assert!(
        shadow_res.diagnostics.is_empty(),
        "{:?}",
        shadow_res.diagnostics
    );

    // Runtime expressions inside a `from __future__ import annotations` class execute immediately,
    // so a later class-local `Literal` does not shadow `RuntimeAlias = Literal['webel']`.
    let runtime_alias = "from __future__ import annotations\nfrom typing import Literal\nclass A:\n    RuntimeAlias = Literal['webel']\n    class Literal:\n        pass\n";
    let runtime_res = xpx::check_source_with_config(
        runtime_alias,
        Path::new("/proj/src/runtime.py"),
        &rule_set,
        &reg_cfg,
    );
    assert_eq!(
        runtime_res.diagnostics.len(),
        1,
        "{:?}",
        runtime_res.diagnostics
    );

    // Postponed annotation shadowed by a different typing member (`Optional` vs `Literal`) must not match.
    let diff_member = "from __future__ import annotations\nfrom typing import Literal as Option\nclass A:\n    field: Option['webel']\n    from typing import Optional as Option\n";
    let diff_res = xpx::check_source_with_config(
        diff_member,
        Path::new("/proj/src/diff_member.py"),
        &rule_set,
        &reg_cfg,
    );
    assert!(
        diff_res.diagnostics.is_empty(),
        "{:?}",
        diff_res.diagnostics
    );
}

#[test]
fn source_derived_name_deferred_typing_resolution() {
    let reg_cfg = Config::parse_xpx_toml(
        "[references]\nbanned-words = [\"webel\"]\n",
        Path::new("/proj"),
        None,
    )
    .expect("valid config");
    let rule_set = RuleSet::from_selectors(&["python/source-derived-name".to_string()], &[])
        .expect("valid rule");

    // Postponed method annotations resolve in enclosing module globals (skipping class scope),
    // whereas PEP 695 `type Alias = ...` and Python 3.14 class field annotations see the later
    // class-local `class Literal`.
    let method_ann = "from __future__ import annotations\nfrom typing import Literal\nclass A:\n    def method(self, x: Literal['webel']) -> None:\n        pass\n    class Literal:\n        pass\n";
    let method_res = xpx::check_source_with_config(
        method_ann,
        Path::new("/proj/src/method_ann.py"),
        &rule_set,
        &reg_cfg,
    );
    assert_eq!(
        method_res.diagnostics.len(),
        1,
        "{:?}",
        method_res.diagnostics
    );

    let type_alias = "from typing import Literal\nclass A:\n    type Alias = Literal['webel']\n    class Literal:\n        pass\n";
    let alias_res = xpx::check_source_with_config(
        type_alias,
        Path::new("/proj/src/type_alias.py"),
        &rule_set,
        &reg_cfg,
    );
    assert!(
        alias_res.diagnostics.is_empty(),
        "{:?}",
        alias_res.diagnostics
    );

    let py314_cfg = Config::parse_xpx_toml(
        "python-version = \"3.14\"\n[references]\nbanned-words = [\"webel\"]\n",
        Path::new("/proj"),
        None,
    )
    .expect("valid py314 config");
    let py314_field = "from typing import Literal\nclass A:\n    x: Literal['webel']\n    class Literal:\n        pass\n";
    let py314_res = xpx::check_source_with_config(
        py314_field,
        Path::new("/proj/src/py314_field.py"),
        &rule_set,
        &py314_cfg,
    );
    assert!(
        py314_res.diagnostics.is_empty(),
        "{:?}",
        py314_res.diagnostics
    );

    // Python 3.14 method annotations resolve in the class namespace (unlike PEP 563 future
    // annotations, where even an earlier class-local `Literal` does not hide module `Literal`).
    let py314_method_local = "class A:\n    from typing import Literal\n    def m(self, x: Literal['webel']) -> None:\n        pass\n";
    let py314_local_res = xpx::check_source_with_config(
        py314_method_local,
        Path::new("/proj/src/py314_local.py"),
        &rule_set,
        &py314_cfg,
    );
    assert_eq!(
        py314_local_res.diagnostics.len(),
        1,
        "{:?}",
        py314_local_res.diagnostics
    );

    let py314_method_shadow = "from typing import Literal\nclass A:\n    def m(self, x: Literal['webel']) -> None:\n        pass\n    class Literal:\n        pass\n";
    let py314_shadow_res = xpx::check_source_with_config(
        py314_method_shadow,
        Path::new("/proj/src/py314_shadow.py"),
        &rule_set,
        &py314_cfg,
    );
    assert!(
        py314_shadow_res.diagnostics.is_empty(),
        "{:?}",
        py314_shadow_res.diagnostics
    );

    let future_earlier_shadow = "from __future__ import annotations\nfrom typing import Literal\nclass A:\n    class Literal:\n        pass\n    def m(self, x: Literal['webel']) -> None:\n        pass\n";
    let future_earlier_res = xpx::check_source_with_config(
        future_earlier_shadow,
        Path::new("/proj/src/future_earlier.py"),
        &rule_set,
        &reg_cfg,
    );
    assert_eq!(
        future_earlier_res.diagnostics.len(),
        1,
        "{:?}",
        future_earlier_res.diagnostics
    );

    // PEP 563 nested factory method annotations resolve in module globals (not enclosing function locals).
    let factory_global_custom = "from __future__ import annotations\nclass Literal:\n    pass\ndef factory():\n    from typing import Literal\n    class A:\n        def m(self, x: Literal['webel']) -> None:\n            pass\n    return A\n";
    let fgc_res = xpx::check_source_with_config(
        factory_global_custom,
        Path::new("/proj/src/fgc.py"),
        &rule_set,
        &reg_cfg,
    );
    assert!(fgc_res.diagnostics.is_empty(), "{:?}", fgc_res.diagnostics);
}

#[test]
fn source_derived_name_pep695_type_param_scoping() {
    let reg_cfg = Config::parse_xpx_toml(
        "[references]\nbanned-words = [\"webel\"]\n",
        Path::new("/proj"),
        None,
    )
    .expect("valid config");
    let rule_set = RuleSet::from_selectors(&["python/source-derived-name".to_string()], &[])
        .expect("valid rule");

    // PEP 695 type parameters named `Literal` shadow the imported typing `Literal`.
    for tp_src in [
        "from typing import Literal\ntype Opt[Literal] = Literal['webel']\n",
        "from typing import Literal\ndef run[Literal](x: Literal['webel']) -> None:\n    pass\n",
        "from typing import Literal\nclass Z[Literal]:\n    x: Literal['webel']\n",
    ] {
        let tp_res = xpx::check_source_with_config(
            tp_src,
            Path::new("/proj/src/tp.py"),
            &rule_set,
            &reg_cfg,
        );
        assert!(
            tp_res.diagnostics.is_empty(),
            "PEP 695 type parameter must shadow Literal: {tp_src}\n{:?}",
            tp_res.diagnostics
        );
    }

    // PEP 695 defaults execute outside the type-parameter scope, inner re-imports shadow the type
    // parameter, and lazy type-parameter bounds see later class-local shadowing.
    for valid_tp_src in [
        "from typing import Literal\ndef f[Literal](x=Literal['webel']):\n    return x\n",
        "from typing import Literal\ndef g[Literal]():\n    from typing import Literal\n    return Literal['webel']\n",
    ] {
        let res = xpx::check_source_with_config(
            valid_tp_src,
            Path::new("/proj/src/tp_ok.py"),
            &rule_set,
            &reg_cfg,
        );
        assert_eq!(
            res.diagnostics.len(),
            1,
            "{valid_tp_src}\n{:?}",
            res.diagnostics
        );
    }
    let deferred_bound = "from typing import Literal\nclass A:\n    def f[T: Literal['webel']]() -> None:\n        pass\n    class Literal:\n        pass\n";
    let bound_res = xpx::check_source_with_config(
        deferred_bound,
        Path::new("/proj/src/tp_bound.py"),
        &rule_set,
        &reg_cfg,
    );
    assert!(
        bound_res.diagnostics.is_empty(),
        "{:?}",
        bound_res.diagnostics
    );

    // PEP 563 `get_type_hints` sees module globals (not outer class/function type params), local
    // imports when unbound globally, and Python 3.14 class-local imports take precedence over a
    // method's type parameter; diagnostics on generic functions emit in source order.
    let py314_cfg = Config::parse_xpx_toml(
        "python-version = \"3.14\"\n[references]\nbanned-words = [\"webel\"]\n",
        Path::new("/proj"),
        None,
    )
    .expect("valid py314 config");
    for (cfg, src) in [
        (
            &reg_cfg,
            "from __future__ import annotations\nfrom typing import Literal\nclass A[Literal]:\n    def m(self, x: Literal['webel']) -> None:\n        pass\n",
        ),
        (
            &reg_cfg,
            "from __future__ import annotations\nfrom typing import Literal\ndef outer[Literal]():\n    def inner(x: Literal['webel']) -> None:\n        pass\n",
        ),
        (
            &reg_cfg,
            "from __future__ import annotations\ndef factory():\n    from typing import Literal\n    def inner(x: Literal['webel']) -> None:\n        pass\n",
        ),
        (
            &py314_cfg,
            "class A:\n    from typing import Literal\n    def m[Literal](self, x: Literal['webel']) -> None:\n        pass\n",
        ),
    ] {
        let res = xpx::check_source_with_config(src, Path::new("/proj/src/s.py"), &rule_set, cfg);
        assert_eq!(res.diagnostics.len(), 1, "{src}\n{:?}", res.diagnostics);
    }

    // Own PEP 563 function type parameter still shadows module-global `Literal`.
    let own_tp_future = "from __future__ import annotations\nfrom typing import Literal\ndef m[Literal](x: Literal['webel']) -> None:\n    pass\n";
    let own_tp_res = xpx::check_source_with_config(
        own_tp_future,
        Path::new("/proj/src/own_tp.py"),
        &rule_set,
        &reg_cfg,
    );
    assert!(
        own_tp_res.diagnostics.is_empty(),
        "{:?}",
        own_tp_res.diagnostics
    );

    let ordered_src = "from typing import Literal\ndef f[T: Literal['webel']](\n    x: Literal['webel'] = Literal['webel'],\n) -> None:\n    pass\n";
    let ordered_res = xpx::check_source_with_config(
        ordered_src,
        Path::new("/proj/src/ordered.py"),
        &rule_set,
        &reg_cfg,
    );
    let starts: Vec<u32> = ordered_res
        .diagnostics
        .iter()
        .map(|d| u32::from(d.range.start()))
        .collect();
    assert_eq!(starts.len(), 3, "{:?}", ordered_res.diagnostics);
    assert!(
        starts.windows(2).all(|w| w[0] < w[1]),
        "generic function diagnostics must stay in source order: {starts:?}"
    );
}

#[test]
fn source_derived_name_detects_module_builtin_shadowing_once() {
    let rule_set = RuleSet::from_selectors(&["python/source-derived-name".to_string()], &[])
        .expect("valid rule");
    let builtin_cfg = Config::parse_xpx_toml(
        "[references]\nbanned-words = [\"max\", \"webel\"]\n",
        Path::new("/proj"),
        None,
    )
    .expect("valid config");
    let repeated = "max = 1\nmax = 2\nwebel = 0\nwebel = 1\nwebel = 2\n";
    let builtin_res = xpx::check_source_with_config(
        repeated,
        Path::new("/proj/src/builtin.py"),
        &rule_set,
        &builtin_cfg,
    );
    let hits: Vec<(usize, &str)> = builtin_res
        .diagnostics
        .iter()
        .map(|d| (d.location.line.get(), &repeated[d.range]))
        .collect();
    assert_eq!(hits, vec![(1, "max"), (3, "webel")]);
}

#[test]
fn source_derived_name_virtual_order_independence_and_check_file_fix_refresh() {
    let rule_set = RuleSet::from_selectors(
        &[
            "python/source-derived-name".to_string(),
            "python/citation-outside-references".to_string(),
        ],
        &[],
    )
    .expect("valid rules");

    // Reusing one Config across virtual source checks must not depend on invocation order, and
    // equivalent absolute/relative virtual paths under `project_root` must behave identically.
    let cwd = std::env::current_dir().expect("cwd");
    let vcfg_ab = Config::parse_xpx_toml(
        "[references]\nsurname-reference-paths = [\"nonexistent_xpx_virtual_a.py\"]\n",
        &cwd,
        None,
    )
    .expect("valid cfg");
    let vcfg_ba = Config::parse_xpx_toml(
        "[references]\nsurname-reference-paths = [\"nonexistent_xpx_virtual_a.py\"]\n",
        &cwd,
        None,
    )
    .expect("valid cfg");
    let src_a = "\"\"\"Doc.\n\nReferences\n----------\nSmith, J. (2020).\n\"\"\"\nsmith_rate = 1\nclean = 1  # xpx: ignore[python/source-derived-name]\n";
    let src_b = "smith_rate = 1\n";
    let abs_a = cwd.join("nonexistent_xpx_virtual_a.py");
    let rel_a = Path::new("nonexistent_xpx_virtual_a.py");
    let abs_b = cwd.join("nonexistent_xpx_virtual_b.py");
    let res_a_abs = xpx::check_source_with_config(src_a, &abs_a, &rule_set, &vcfg_ab);
    let res_a_rel = xpx::check_source_with_config(src_a, rel_a, &rule_set, &vcfg_ab);
    assert_eq!(
        res_a_abs.diagnostics.len(),
        2,
        "{:?}",
        res_a_abs.diagnostics
    );
    assert_eq!(
        res_a_rel.diagnostics.len(),
        2,
        "{:?}",
        res_a_rel.diagnostics
    );
    assert!(
        res_a_abs
            .diagnostics
            .iter()
            .any(|d| d.rule.id == "xpx/unused-suppression"),
        "virtual docstring references must activate unused-suppression checks: {:?}",
        res_a_abs.diagnostics
    );
    let res_b_after_a = xpx::check_source_with_config(src_b, &abs_b, &rule_set, &vcfg_ab);
    let res_b_first = xpx::check_source_with_config(src_b, &abs_b, &rule_set, &vcfg_ba);
    assert_eq!(res_b_after_a.diagnostics.len(), 0);
    assert_eq!(res_b_first.diagnostics.len(), 0);
}

#[test]
fn source_derived_name_check_file_and_directory_refresh() {
    let rule_set = RuleSet::from_selectors(
        &[
            "python/source-derived-name".to_string(),
            "python/citation-outside-references".to_string(),
        ],
        &[],
    )
    .expect("valid rules");

    // `check_file` with `--fix --unsafe-fixes` adding a `References` section must immediately
    // report newly derived names, and consecutive `check_file` / `check_paths` calls with the same
    // options (including `surname-directory` updates) must stay fresh.
    let tmp = std::env::temp_dir().join(format!("xpx-ref-fix-refresh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).expect("create tmp");
    let target = tmp.join("mod.py");
    std::fs::write(&target, "\"\"\"Uses Smith (2020).\"\"\"\nsmith_rate = 1\n").expect("write");
    let cfg = Config::parse_xpx_toml(
        "[references]\ncitation-paths = [\".\"]\nsurname-reference-paths = [\".\"]\n",
        &tmp,
        None,
    )
    .expect("valid cfg");
    let opts = xpx::CheckOptions {
        rule_set: rule_set.clone(),
        config: cfg,
        fix: true,
        unsafe_fixes: true,
        ..xpx::CheckOptions::default()
    };
    let file_res = xpx::check_file(&target, &opts);
    assert_eq!(file_res.fixes_applied, 1);
    assert_eq!(file_res.diagnostics.len(), 1, "{:?}", file_res.diagnostics);
    assert_eq!(
        file_res.diagnostics[0].rule.id,
        "python/source-derived-name"
    );
    let second_file = xpx::check_file(&target, &opts);
    assert_eq!(
        second_file.diagnostics.len(),
        1,
        "consecutive check_file must not reuse stale pre-fix references: {:?}",
        second_file.diagnostics
    );

    // Unsaved in-memory buffer for an existing corpus file must replace its on-disk contribution
    // locally (removing words contributed only by that file while keeping words from other files).
    let existing = tmp.join("existing.py");
    std::fs::write(
        &existing,
        "\"\"\"Doc.\n\nReferences\n----------\nBandara, K. (2021).\n\"\"\"\npass\n",
    )
    .expect("write existing");
    let replaced_src = "\"\"\"Doc.\n\nReferences\n----------\nParker, K. (2021).\n\"\"\"\n\
        bandara_rate = 1\nparker_rate = 1\nsmith_rate = 1\n";
    let unsaved = xpx::check_source_with_config(replaced_src, &existing, &rule_set, &opts.config);
    let flagged: Vec<&str> = unsaved
        .diagnostics
        .iter()
        .map(|d| &replaced_src[d.range])
        .collect();
    assert_eq!(
        flagged,
        vec!["parker_rate", "smith_rate"],
        "replaced buffer must drop deleted local citation while keeping other files' citations: {:?}",
        unsaved.diagnostics
    );
    let cleared =
        xpx::check_source_with_config("bandara_rate = 1\n", &existing, &rule_set, &opts.config);
    assert!(cleared.diagnostics.is_empty(), "{:?}", cleared.diagnostics);

    // Directory-only `surname-directory` config refreshes across consecutive `check_paths` calls.
    let dir_tmp = tmp.join("dir_proj");
    std::fs::create_dir_all(dir_tmp.join("papers")).expect("create papers");
    let dir_target = dir_tmp.join("code.py");
    std::fs::write(&dir_target, "parker_rate = 1\n").expect("write code.py");
    let dir_cfg = Config::parse_xpx_toml(
        "[references]\nsurname-directory = \"papers\"\n",
        &dir_tmp,
        None,
    )
    .expect("valid dir cfg");
    let dir_opts = xpx::CheckOptions {
        rule_set,
        config: dir_cfg,
        ..xpx::CheckOptions::default()
    };
    let before_dir =
        xpx::check_paths(std::slice::from_ref(&dir_target), &dir_opts).expect("before");
    assert!(before_dir.diagnostics.is_empty());
    std::fs::create_dir_all(dir_tmp.join("papers/parker2020")).expect("create subdir");
    let after_dir = xpx::check_paths(std::slice::from_ref(&dir_target), &dir_opts).expect("after");
    assert_eq!(after_dir.diagnostics.len(), 1);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn source_derived_name_excluded_files_do_not_contribute_references() {
    let rule_set = RuleSet::from_selectors(&["python/source-derived-name".to_string()], &[])
        .expect("valid rule");
    let tmp = std::env::temp_dir().join(format!("xpx-ref-excl-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let vendor_dir = tmp.join("vendor");
    std::fs::create_dir_all(&vendor_dir).expect("create vendor");
    let vendor_file = vendor_dir.join("v.py");
    let vendor_src = "\"\"\"Doc.\n\nReferences\n----------\nCleveland, R. B. (1990).\n\"\"\"\ncleveland_rate = 1\n";
    std::fs::write(&vendor_file, vendor_src).expect("write vendor");

    let excl_cfg = Config::parse_xpx_toml(
        "exclude = [\"vendor\"]\n[references]\nsurname-reference-paths = [\".\"]\n",
        &tmp,
        None,
    )
    .expect("valid excl cfg");
    let excl_opts = xpx::CheckOptions {
        rule_set: rule_set.clone(),
        config: excl_cfg.clone(),
        ..xpx::CheckOptions::default()
    };
    let excl_file_res = xpx::check_file(&vendor_file, &excl_opts);
    assert!(
        excl_file_res.diagnostics.is_empty(),
        "excluded on-disk file must not leak its own source words: {:?}",
        excl_file_res.diagnostics
    );
    let excl_virtual_res = xpx::check_source_with_config(
        vendor_src,
        &vendor_dir.join("virtual.py"),
        &rule_set,
        &excl_cfg,
    );
    assert!(
        excl_virtual_res.diagnostics.is_empty(),
        "excluded virtual file must not leak its own source words: {:?}",
        excl_virtual_res.diagnostics
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

fn check_mock_echo_path(path: &str, source: &str) -> Vec<xpx::diagnostic::Diagnostic> {
    let rule_set = rules("mock-return-echo");
    let res = xpx::check_source(source, Path::new(path), &rule_set);
    assert!(res.syntax_error.is_none(), "{source}");
    res.diagnostics
}

#[test]
fn mock_return_echo_matches_exact_local_echo_and_skips_real_tests() {
    // Positive: canonical Mock(return_value=...) echoed directly.
    let canonical = "\
from unittest.mock import Mock

def test_price_discount() -> None:
    price = Mock(return_value=80)
    assert price(100) == 80
";
    let diags = check_mock_echo_path("tests/test_pricing.py", canonical);
    assert_eq!(diags.len(), 1);
    assert!(diags[0].fix.is_none());
    assert_eq!(diags[0].location.line.get(), 3);

    // Positive: MagicMock, module-qualified mock, reversed comparison, attribute assignment,
    // intermediate result variable, and docstring.
    for src in [
        "\
from unittest.mock import Mock

class TestPosOnly:
    def test_ok(self, /) -> None:
        price = Mock(return_value=80)
        assert price(100) == 80
",
        "\
from unittest.mock import MagicMock

def test_magic() -> None:
    \"\"\"Docstring.\"\"\"
    fn = MagicMock(return_value={\"ok\": True})
    assert {\"ok\": True} == fn(\"a\", count=1)
",
        "\
import unittest.mock as um

def test_attr_return_value() -> None:
    fn = um.Mock()
    fn.return_value = -3.5
    result = fn()
    assert result == -3.5
",
        "\
from unittest import mock

class TestPricing:
    def test_in_class(self) -> None:
        fn = mock.Mock(return_value=[1, 2])
        assert fn() == [1, 2]
",
        "\
def test_local_import() -> None:
    from unittest.mock import Mock
    price = Mock(return_value=80)
    assert price(100) == 80
",
    ] {
        assert_eq!(
            check_mock_echo_path("test_suite.py", src).len(),
            1,
            "expected hit for:\n{src}"
        );
    }

    // Negative: non-test path or nested function inside another function.
    assert!(check_mock_echo_path("src/pricing.py", canonical).is_empty());
    let nested = "\
from unittest.mock import Mock

def outer() -> None:
    def test_inner() -> None:
        price = Mock(return_value=80)
        assert price(100) == 80

def make_helper() -> None:
    class Local:
        def test_demo(self) -> None:
            m = Mock(return_value=100)
            assert m() == 100
";
    assert!(check_mock_echo_path("tests/test_pricing.py", nested).is_empty());
}

#[test]
fn mock_return_echo_skips_real_tests_and_non_echo_mocks() {
    // Negative: real tests, decorators, fixtures, side_effect, wraps, consumers, call contracts,
    // real-code arguments, aliases, reassignments, mismatched literal, or non-unittest Mock.
    for clean in [
        // Decorated (@patch or pytest.mark) or method on decorated class
        "\
from unittest.mock import Mock, patch

@patch(\"pricing.tax\")
def test_patched() -> None:
    price = Mock(return_value=80)
    assert price(100) == 80
",
        "\
from unittest.mock import Mock, patch

@patch(\"pricing.tax\")
class TestPatchedSuite:
    def test_method(self) -> None:
        price = Mock(return_value=80)
        assert price(100) == 80

    class TestNested:
        def test_nested(self) -> None:
            price = Mock(return_value=80)
            assert price(100) == 80
",
        // Type parameter that hides `Mock`
        "\
from unittest.mock import Mock

def test_generic[Mock]() -> None:
    price = Mock(return_value=80)
    assert price(100) == 80
",
        // Fixture parameter
        "\
from unittest.mock import Mock

def test_with_fixture(client) -> None:
    price = Mock(return_value=80)
    assert price(100) == 80
",
        // Passed to real consumer
        "\
from unittest.mock import Mock
from pricing import checkout

def test_consumer() -> None:
    price = Mock(return_value=80)
    assert checkout(price, 100) == 80
",
        // Checks collaborator call contract
        "\
from unittest.mock import Mock

def test_contract() -> None:
    price = Mock(return_value=80)
    assert price(100) == 80
    price.assert_called_once_with(100)
",
        // side_effect or wraps
        "\
from unittest.mock import Mock

def test_side_effect() -> None:
    price = Mock(return_value=80, side_effect=lambda x: x - 20)
    assert price(100) == 80
",
        "\
from unittest.mock import Mock

def test_wraps() -> None:
    price = Mock(return_value=80, wraps=abs)
    assert price(100) == 80
",
        // Argument invokes real code
        "\
from unittest.mock import Mock
from pricing import apply_discount

def test_real_arg() -> None:
    price = Mock(return_value=80)
    assert price(apply_discount(100)) == 80
",
        // Aliased mock
        "\
from unittest.mock import Mock

def test_aliased() -> None:
    price = Mock(return_value=80)
    alias = price
    assert alias(100) == 80
",
        // Reassigned mock
        "\
from unittest.mock import Mock

def test_reassigned() -> None:
    price = Mock(return_value=80)
    price = Mock(return_value=90)
    assert price(100) == 90
",
        // Different literal in assert
        "\
from unittest.mock import Mock

def test_different_literal() -> None:
    price = Mock(return_value=80)
    assert price(100) == 81
",
        // Non-unittest Mock
        "\
from mylib import Mock

def test_custom_mock() -> None:
    price = Mock(return_value=80)
    assert price(100) == 80
",
        // Non-test helper function name
        "\
from unittest.mock import Mock

def helper() -> None:
    price = Mock(return_value=80)
    assert price(100) == 80
",
    ] {
        assert!(
            check_mock_echo_path("tests/test_pricing.py", clean).is_empty(),
            "expected no hit for:\n{clean}"
        );
    }
}
