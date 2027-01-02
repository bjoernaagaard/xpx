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
fn memory_stream_truncate_warns_on_reuse_without_editing() {
    let source = "
import io as streams
from io import StringIO as Text

def compare(blocks):
    with Text() as buf:
        for block in blocks:
            buf.truncate(0)
            block.dump(file=buf)
            yield buf.getvalue()

data: streams.BytesIO = streams.BytesIO()
data.write(b'abc')
(data.truncate(0))
data.write(b'x')

text = Text(initial_value='abc')
ch = text.read(1)
text.truncate(0)
print(ch, file=text)

with open('in') as src, Text() as dst:
    dst.writelines(src)
    dst.truncate(0)
    count = dst.write('new')

positioned = streams.BytesIO()
positioned.seek(3)
positioned.truncate(0)
positioned.write(b'abc')
";
    let rule = "memory-stream-truncate-without-seek";
    assert_eq!(
        marked(rule, source),
        [
            "buf.truncate(0)",
            "data.truncate(0)",
            "text.truncate(0)",
            "dst.truncate(0)",
            "positioned.truncate(0)",
        ]
    );
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()));
    assert!(result.diagnostics[0].message.contains("buf.seek(0)"));
    assert!(result.diagnostics[0].message.contains("NUL"));
}

#[test]
fn memory_stream_truncate_requires_cursor_movement_on_the_same_buffer() {
    let source = "
import io
fresh = io.BytesIO(b'abc')
fresh.truncate(0)
fresh.write(b'x')

for block in blocks:
    new = io.StringIO()
    new.truncate(0)
    new.write(block)
    with io.StringIO() as local:
        local.truncate(0)
        local.write(block)

empty = io.BytesIO()
empty.read()
empty.write(b'')
empty.writelines([b'', b''])
empty.writelines((b'',))
empty.truncate(0)
empty.write(b'x')

buf = io.StringIO('abc')
def deferred():
    buf.write('later')
buf.read(0)
buf.getvalue()
buf.truncate(0)
buf.write('first')
";
    assert_eq!(
        marked("memory-stream-truncate-without-seek", source),
        [] as [&str; 0]
    );
}

#[test]
fn memory_stream_truncate_ignores_rewinds_and_clear_only_uses() {
    for next in [
        "buf.seek(0)",
        "buf.close()",
        "buf.write('')",
        "value = buf.getvalue()",
        "return buf",
        "return buf.getvalue()",
        "raise Error",
        "other.write(buf.getvalue())",
        "log()",
    ] {
        let source = format!(
            "from io import StringIO\ndef clear():\n    buf = StringIO()\n    buf.write('a')\n    buf.truncate(0)\n    {next}\n    buf.write('b')\n"
        );
        assert!(
            marked("memory-stream-truncate-without-seek", &source).is_empty(),
            "{source}"
        );
    }
    let source = "
import io
buf = io.BytesIO()
for part in parts:
    buf.seek(0)
    buf.truncate(0)
    buf.write(part)

text = io.StringIO()
text.write('abc')
if clear:
    text.truncate(0)
text.write('x')
";
    assert_eq!(
        marked("memory-stream-truncate-without-seek", source),
        [] as [&str; 0]
    );
}

#[test]
fn memory_stream_truncate_ignores_inspections_in_loops() {
    for next in [
        "assert not buf.closed",
        "if buf.closed: break",
        "if buf: pass",
        "assert isinstance(buf, io.StringIO)",
        "assert valid(buf)",
        "x = buf is not None",
        "x = isinstance(buf, io.StringIO)",
        "x = id(buf)",
        "x = str(buf)",
        "x = bool(buf)",
        "x = getattr(buf, 'closed')",
        "x = len(buf)",
        "cleanup.append(buf.close)",
        "t = type(buf)",
        "if hasattr(buf, 'write'): break",
        "description = builtins.repr(buf)",
        "buf()",
    ] {
        let source = format!(
            "import builtins, io\nbuf = io.StringIO()\nfor _ in range(3):\n    buf.truncate(0)\n    {next}\n"
        );
        assert!(
            marked("memory-stream-truncate-without-seek", &source).is_empty(),
            "{source}"
        );
    }
}

#[test]
fn memory_stream_truncate_ignores_advancement_in_exclusive_branches() {
    let source = "
import io
first = io.StringIO('header')
if keep:
    first.write(extra)
else:
    first.truncate(0)
    first.write(replacement)

second = io.BytesIO(b'abc')
if skip:
    pass
elif read:
    second.read()
elif replace:
    if ready:
        second.truncate(0)
        second.write(data)

third = io.StringIO()
match mode:
    case 'skip': third.seek(3)
    case 'replace':
        third.truncate(0)
        third.write(data)

fourth = io.BytesIO()
try:
    data = load()
except ValueError:
    fourth.write(b'error')
except KeyError:
    fourth.truncate(0)
    fourth.write(b'missing')
else:
    fourth.truncate(0)
    fourth.write(data)
";
    assert_eq!(
        marked("memory-stream-truncate-without-seek", source),
        [] as [&str; 0]
    );
}

#[test]
fn memory_stream_truncate_keeps_reachable_writes() {
    let source = "
import io
buf = io.StringIO()
if keep:
    buf.write('first')
if clear:
    buf.truncate(0)
    serialize(buf)

out = io.StringIO()
try:
    out.write('first')
except ValueError:
    pass
else:
    out.truncate(0)
    out.write('second')
";
    assert_eq!(
        marked("memory-stream-truncate-without-seek", source),
        ["buf.truncate(0)", "out.truncate(0)"]
    );
}

#[test]
fn memory_stream_truncate_respects_rewinds_in_nested_scopes() {
    for rewind in [
        "def reset(): buf.seek(0)\n    reset()",
        "reset = lambda: buf.seek(0)\n    reset()",
        "[buf.seek(0) for _ in range(1)]",
    ] {
        let source = format!(
            "import io\ndef render():\n    buf = io.StringIO()\n    buf.write('a')\n    {rewind}\n    buf.truncate(0)\n    buf.write('b')\n"
        );
        assert!(
            marked("memory-stream-truncate-without-seek", &source).is_empty(),
            "{source}"
        );
    }
}

#[test]
fn memory_stream_truncate_rejects_unproven_origins_and_other_calls() {
    let source = "
import io
from custom import StringIO

def shadowed[io]():
    buf = io.StringIO()
    buf.write('first')
    buf.truncate(0)
    buf.write('second')

def mixed_streams(condition, values):
    mixed = open('log', 'a')
    if condition:
        mixed = io.StringIO()
    for value in values:
        mixed.truncate(0)
        mixed.write(value)

def render(buf, io):
    fake = io.BytesIO()
    other = StringIO()
    with open('log', 'a') as file:
        for value in values:
            buf.truncate(0)
            buf.write(value)
            fake.truncate(0)
            fake.write(value)
            other.truncate(0)
            other.write(value)
            file.truncate(0)
            file.write(value)
            obj.buf.truncate(0)
            obj.buf.write(value)

with io.StringIO() as stream, open('log', 'a') as log:
    for line in lines:
        log.truncate(0)
        log.write(line)
        stream.truncate()
        stream.write(line)
        stream.truncate(1)
        stream.write(line)
        length = stream.truncate(0)
        stream.write(line)
";
    assert_eq!(
        marked("memory-stream-truncate-without-seek", source),
        [] as [&str; 0]
    );
}

#[test]
fn elementtree_truth_value_reports_the_tested_element_without_an_edit() {
    let rule = "elementtree-truth-value";
    let source = "\
import xml.etree.ElementTree as ET
from xml.etree.cElementTree import Element as Node, XML as read
from builtins import bool as truth

def inspect(text, parent: ET.Element, child: Node | None):
    tree = ET.parse('items.xml')
    root = tree.getroot()
    item = root.find('item')
    if item: pass
    elif parent: pass
    while child: break
    assert ET.ElementTree(parent).getroot()
    present = truth(read(text))
    missing = not ET.SubElement(parent, 'tag')
    return 'yes' if Node('tag') else 'no'
";
    assert_eq!(
        marked(rule, source),
        [
            "item",
            "parent",
            "child",
            "ET.ElementTree(parent).getroot()",
            "read(text)",
            "ET.SubElement(parent, 'tag')",
            "Node('tag')"
        ]
    );
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()
        && d.message.contains("is not None")
        && d.message.contains("len(...)")
        && d.message.contains("DeprecationWarning")));
}

#[test]
fn elementtree_truth_value_distinguishes_short_circuit_tests_from_returned_values() {
    let source = "\
from xml.etree import ElementTree as ET

def select(a: ET.Element, b: ET.Element, c: ET.Element, flag):
    if flag or (a and b): pass
    chosen = flag and (a or c)
    other = (flag and b) or c
    return bool(flag and c), not (flag or c)
";
    let mut hits = marked("elementtree-truth-value", source);
    hits.sort_unstable();
    assert_eq!(hits, ["a", "a", "b", "b", "c", "c"]);
}

#[test]
fn elementtree_truth_value_checks_filters_in_the_comprehension_scope() {
    let source = "\
import xml.etree.ElementTree as ET

def filters(items, parent: ET.Element):
    node = ET.Element('item')
    yield [x for x in items if node]
    yield {x for x in items if parent.find(x)}
    yield {x: node for x in items if x and parent}
    yield (x for x in items if ET.parse(x).getroot())
    yield [node for node in items if node]
    yield [x for x in items for parent in x if parent.find('unproven')]
";
    assert_eq!(
        marked("elementtree-truth-value", source),
        ["node", "parent.find(x)", "parent", "ET.parse(x).getroot()"]
    );
}

#[test]
fn elementtree_truth_value_requires_consistent_origins() {
    let source = "\
import xml.etree.ElementTree as ET
from defusedxml import ElementTree as safe
from lxml import etree

def lookup(text, other, flag, bool, parser, mixed: ET.Element | str):
    root = ET.fromstring(text)
    if flag:
        node = root.find('a')
        candidate = ET.XML(text)
    else:
        node = root.find('b')
        candidate = other
    if node: pass
    if candidate or candidate.find('a'): pass
    if other.find('a') or text.find('a') or mixed: pass
    if root is None or root is not None or len(root) or root.text: pass
    if root.findtext('a') or root.findall('a') or bool(root): pass
    if safe.fromstring(text) or etree.XML(text).find('a'): pass
    if ET.fromstring(text, parser) or ET.XML(text, parser=parser): pass
    if ET.parse(text, parser).getroot() or other.getroot(): pass
    if ET.ElementTree(root) or ET.parse(text): pass
    foreign = etree.Element('item')
    if ET.ElementTree(foreign).getroot() or ET.ElementTree().getroot(): pass
    return flag and node

def shadow(ET, item: ET.Element):
    item = 'text'
    if item or ET.Element('tag'): pass
";
    assert_eq!(marked("elementtree-truth-value", source), ["node"]);
}

#[test]
fn elementtree_truth_value_follows_only_stdlib_roots_and_unambiguous_imports() {
    let source = "\
import xml.etree.ElementTree as ET
from xml.etree import cElementTree as legacy

def load(path):
    tree = legacy.ElementTree(file=path)
    if tree.getroot(): pass
    root = ET.Element('item')
    if ET.ElementTree(element=root).getroot().find('child'): pass
    node = root.find('child')
    node = node.find('grandchild')
    if node: pass

def other():
    from xml.etree import ElementTree as api
    if alternate:
        from lxml import etree as api
    if api.fromstring(text): pass
";
    assert_eq!(
        marked("elementtree-truth-value", source),
        [
            "tree.getroot()",
            "ET.ElementTree(element=root).getroot().find('child')"
        ]
    );
}

#[test]
fn elementtree_truth_value_accounts_for_file_fallback_to_the_supplied_root() {
    let source = "\
import xml.etree.ElementTree as ET

def load(foreign, maybe_path, args, kwargs, root: ET.Element):
    if ET.ElementTree(foreign, file=maybe_path).getroot(): pass
    if ET.ElementTree(foreign, maybe_path).getroot(): pass
    if ET.ElementTree(*args, file=maybe_path).getroot(): pass
    if ET.ElementTree(file=maybe_path, **kwargs).getroot(): pass
    if ET.ElementTree(file='').getroot(): pass
    if ET.ElementTree(file=b'').getroot(): pass
    if ET.ElementTree(file=False).getroot(): pass
    if ET.ElementTree(file=None).getroot(): pass
    if ET.ElementTree(None, 0).getroot(): pass
    if ET.ElementTree(root, file='').getroot(): pass
    if ET.ElementTree(None, maybe_path).getroot(): pass
";
    assert_eq!(
        marked("elementtree-truth-value", source),
        [
            "ET.ElementTree(root, file='').getroot()",
            "ET.ElementTree(None, maybe_path).getroot()",
        ]
    );
}

#[test]
fn elementtree_truth_value_checks_method_annotations_against_class_bindings() {
    let source = "\
import xml.etree.ElementTree as ET

class Shadowed:
    def inspect(self, x: ET.Element):
        if x: pass
    class ET:
        class Element: pass

class LocalImport:
    from xml.etree import ElementTree as Local
    def inspect(self, node: Local.Element | None):
        if node: pass

class ModuleImport:
    def inspect(self, root: ET.Element):
        if root: pass
";
    assert_eq!(marked("elementtree-truth-value", source), ["node", "root"]);
}

#[test]
fn regex_flag_as_position_reports_numeric_values_on_the_flag_expressions() {
    let source = "\
import re as rx
from re import compile as build, Pattern as Compiled, IGNORECASE as ignore_case

word = build('hello')

def find(pattern: Compiled[str], text):
    word.search(text, ignore_case)
    pattern.match(text, pos=rx.M | rx.S)
    pattern.fullmatch(text, 0, rx.VERBOSE)
    pattern.findall(text, endpos=rx.RegexFlag.ASCII)
    rx.compile('a').finditer(string=text, pos=rx.NOFLAG | ignore_case, endpos=rx.DEBUG)
    other: rx.Pattern = get_pattern()
    other.sub('b', text, rx.I)
    other.subn('b', text, count=rx.MULTILINE)
    pattern.split(text, rx.DOTALL)
    pattern.split(string=text, maxsplit=rx.X)
";
    let rule = "regex-flag-as-position";
    assert_eq!(
        marked(rule, source),
        [
            "ignore_case",
            "rx.M | rx.S",
            "rx.VERBOSE",
            "rx.RegexFlag.ASCII",
            "rx.NOFLAG | ignore_case",
            "rx.DEBUG",
            "rx.I",
            "rx.MULTILINE",
            "rx.DOTALL",
            "rx.X",
        ]
    );
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    for (diagnostic, parameter) in result.diagnostics.iter().zip([
        "`pos` to 2",
        "`pos` to 24",
        "`endpos` to 64",
        "`endpos` to 256",
        "`pos` to 2",
        "`endpos` to 128",
        "`count` to 2",
        "`count` to 8",
        "`maxsplit` to 16",
        "`maxsplit` to 64",
    ]) {
        assert!(diagnostic.message.contains(parameter), "{diagnostic:?}");
        assert!(diagnostic.message.contains("re.compile"));
        assert!(diagnostic.fix.is_none());
    }
}

#[test]
fn regex_flag_as_position_recognizes_separately_declared_patterns() {
    let source = "\
from re import Pattern, I

def find(text):
    p: Pattern[str]
    p = load_pattern()
    return p.search(text, I)
";
    assert_eq!(marked("regex-flag-as-position", source), ["I"]);
}

#[test]
fn regex_flag_as_position_distinguishes_keyword_limits_from_ruff_b034() {
    let source = "\
import re
from re import split as separate, IGNORECASE as insensitive

re.sub('a', 'b', text, count=re.IGNORECASE)
re.subn(pattern=b'a', repl=b'b', string=data, count=re.MULTILINE)
separate(',', text, maxsplit=insensitive)
re.sub('a', 'b', text, re.I)
re.subn('a', 'b', text, 1, re.I)
re.split(',', text, re.I)
separate(',', text, re.I)
re.split(',', text, flags=re.I)
re.sub('a', 'b', text, count=re.I, flags=re.S)
re.sub(re.compile('a'), 'b', text, count=re.I)
re.split(',', maxsplit=re.I)
";
    let rule = "regex-flag-as-position";
    assert_eq!(
        marked(rule, source),
        ["re.IGNORECASE", "re.MULTILINE", "insensitive"]
    );
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(
        result
            .diagnostics
            .iter()
            .all(|d| d.message.contains("flags=") && d.fix.is_none())
    );
}

#[test]
fn regex_flag_as_position_requires_an_unambiguous_pattern_and_flags() {
    let source = "\
import re
import regex
from re import I as flag
from other import Pattern
p = re.compile('a', re.I)
p.search(text, re.NOFLAG)
p.match(text, 2, endpos=10)
p.findall(text, re.M | offset)
p.search(text, re.I | 4)
p.finditer(text, flags=re.I)
p.match(*args, pos=re.I)
p.search(text, re.I, **kwargs)
p.search(text, re.I, pos=3)
p.sub('a', count=re.I)
re.search('a', text, re.I)
re.findall('a', text, flags=re.M)
regex.compile('a').match(text, re.I)
other = re.compile('a')
other = custom()
other.search(text, re.I)
not_a_pattern: re.Pattern = 'a,b,c'
not_a_pattern.split(',', re.I)

def unknown(flag, obj):
    obj.match(text, re.I)
    p.search(text, flag)

def local_module(re):
    re.compile('a').match(text, flag)
    p.search(text, re.I)

if enabled:
    from re import S as conditional
    import re as maybe
p.match(text, conditional)
maybe.compile('a').search(text, re.I)

def shadowed(p, other: Pattern):
    p.search(text, re.I)
    other.search(text, re.I)
    re.compile('a').search(text, regex.I)
";
    assert_eq!(marked("regex-flag-as-position", source), [] as [&str; 0]);
}

#[test]
fn context_decorator_reports_the_call_without_a_fix_on_all_supported_targets() {
    use xpx::python_ast::PythonVersion;

    let source = "\
import contextlib as ctx
from contextlib import contextmanager as manager

@ctx.contextmanager
def opened(): yield

@manager
def transaction(): yield

@opened()
async def stream_header():
    def chunks():
        with opened(): yield 'chunk'
    await send(chunks())

@transaction()
def stream_chunks(items):
    if items:
        yield from items
";
    let rule = "context-decorator-on-deferred-function";
    assert_eq!(marked(rule, source), ["opened()", "transaction()"]);
    for version in [
        PythonVersion::PY313,
        PythonVersion::PY314,
        PythonVersion::PY315,
    ] {
        let config = Config::default().with_target_version(version);
        let result =
            xpx::check_source_with_config(source, Path::new("example.py"), &rules(rule), &config);
        assert_eq!(result.diagnostics.len(), 2, "{version:?}");
        for diagnostic in result.diagnostics {
            assert!(diagnostic.fix.is_none());
            assert!(diagnostic.message.contains("Python 3.13 and 3.14"));
            assert!(diagnostic.message.contains("explicit `with`"));
        }
    }
}

#[test]
fn context_decorator_distinguishes_the_functions_own_execution_scope() {
    let source = "\
from contextlib import contextmanager
@contextmanager
def opened(): yield

@opened()
def ordinary():
    def inner(): yield from range(5)
    class Nested:
        def chunks(self): yield 1
    return lambda: (yield inner())

@opened()
async def async_generator():
    if ready(): yield 1

@opened()
def explicit():
    yield 'start'
    if ready():
        with opened(): yield 'end'

@opened()
async def explicit_async():
    with opened(): await send()

class Client:
    @opened()
    async def method(self): pass

def outer():
    @opened()
    def nested(): yield 1
";
    let rule = "context-decorator-on-deferred-function";
    assert!(marked(rule, source).is_empty(), "{source}");

    let default_in_outer_scope = "\
from contextlib import contextmanager
@contextmanager
def opened(): yield

@opened()
def request():
    def nested(value=(yield 1)): return value
";
    assert_eq!(marked(rule, default_in_outer_scope), ["opened()"]);
}

#[test]
fn context_decorator_requires_a_single_local_contextmanager_factory() {
    let rule = "context-decorator-on-deferred-function";
    let factory = "from contextlib import contextmanager\n@contextmanager\ndef opened(): yield\n";
    let target = "@opened()\nasync def read(): pass\n";
    for prefix in [
        "",
        "from elsewhere import opened\n",
        "from elsewhere import contextmanager\n@contextmanager\ndef opened(): yield\n",
        "from contextlib import asynccontextmanager\n@asynccontextmanager\nasync def opened(): yield\n",
        "from contextlib import contextmanager\n@contextmanager\nasync def opened(): yield\n",
        "from contextlib import contextmanager\n@wrapper\n@contextmanager\ndef opened(): yield\n",
        "from contextlib import contextmanager\nif flag:\n    @contextmanager\n    def opened(): yield\n",
        "from contextlib import contextmanager\ncontextmanager = custom\n@contextmanager\ndef opened(): yield\n",
        "@contextmanager\ndef opened(): yield\nfrom contextlib import contextmanager\n",
    ] {
        let source = format!("{prefix}{target}");
        assert!(marked(rule, &source).is_empty(), "{source}");
    }
    for decorator in [
        "@opened(1)",
        "@opened(mode='r')",
        "@other.opened()",
        "@wrapper\n@opened()",
    ] {
        let source = format!("{factory}{decorator}\nasync def read(): pass\n");
        assert!(marked(rule, &source).is_empty(), "{source}");
    }
    for change in [
        "opened = other",
        "contextmanager = other",
        "from elsewhere import *",
        "def patch():\n    global opened\n    opened = other",
        "def patch():\n    global contextmanager\n    contextmanager = other",
    ] {
        let source = format!("{factory}{change}\n{target}");
        assert!(marked(rule, &source).is_empty(), "{source}");
    }
    for source in [
        format!("{target}{factory}"),
        format!("{factory}{target}opened = other\n"),
    ] {
        assert!(marked(rule, &source).is_empty(), "{source}");
    }
}

#[test]
fn int_math_sqrt_reports_the_conversion_without_editing_the_root() {
    let rule = "int-math-sqrt";
    let source = "\
import math as m
from math import sqrt as root
from builtins import int as integer, len as size, range as indices
import builtins as b

def bounds(n: integer, items):
    exact_input: b.int = read_count()
    count = size(items)
    parsed = b.int('ff', 16)
    limit = 99999999999999999999
    floating: float = root(n)
    return (floating, integer(floating), int(m.sqrt(0)), int(root(exact_input)),
            b.int(root(count)), int(m.sqrt(parsed)), int(root(limit)),
            integer(root(len(items))), int(root(integer(n))))

def squares():
    for i in indices(10):
        yield int(m.sqrt(i))
    yield [int(root(j)) for j in range(10)]
";
    assert_eq!(
        marked(rule, source),
        [
            "integer(floating)",
            "int(m.sqrt(0))",
            "int(root(exact_input))",
            "b.int(root(count))",
            "int(m.sqrt(parsed))",
            "int(root(limit))",
            "integer(root(len(items)))",
            "int(root(integer(n)))",
            "int(m.sqrt(i))",
            "int(root(j))",
        ]
    );
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()));
}

#[test]
fn int_math_sqrt_accepts_explicit_builtins_and_separate_declarations() {
    let source = "\
from builtins import int, len, range
from math import sqrt

def roots(items, n: int):
    limit: int
    limit = read_count()
    return (int(sqrt(limit)), int(sqrt(len(items))), [int(sqrt(i)) for i in range(n)])
";
    assert_eq!(
        marked("int-math-sqrt", source),
        ["int(sqrt(limit))", "int(sqrt(len(items)))", "int(sqrt(i))"]
    );
}

#[test]
fn int_math_sqrt_infers_intent_only_from_the_range_stop() {
    let rule = "int-math-sqrt";
    let source = "\
import math
from builtins import range as span

def trial(n, radius: float):
    for i in range(3, int(math.sqrt(n)) + 1, 2):
        if n % i == 0: return False
    root = math.sqrt(n)
    return (span(int(root)), range(1, int(root) + 1), int(root),
            range(int(root), 10), range(1, 10, int(root)), range(int(root) + 2),
            range(int(root) + 1.0), range(int(root) + 1, 20), other(int(root)),
            range(int(math.sqrt(radius))), range(int(math.sqrt(n / 2))))
trial(2.5, 1.5)
";
    assert_eq!(
        marked(rule, source),
        ["int(math.sqrt(n))", "int(root)", "int(root)"]
    );
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()
        && d.message.contains("integer input")
        && d.message.contains("math.isqrt")));
}

#[test]
fn int_math_sqrt_checks_defaults_before_trusting_range_or_annotations() {
    let source = "\
import math
def positional(n=2.5): return range(int(math.sqrt(n)))
def keyword(*, n=2.5): return range(int(math.sqrt(n)))
def missing(n=None): return range(int(math.sqrt(n)))
def division(n=x / 2): return range(int(math.sqrt(n)))
def converted(n=float(x)): return range(int(math.sqrt(n)))
def negative(n=-1): return range(int(math.sqrt(n)))
def annotated(n: int = 2.5): return int(math.sqrt(n))
limit = lambda n=2.5: range(int(math.sqrt(n)))
def valid(count=9): return range(int(math.sqrt(count)))
def typed(size: int = 0): return int(math.sqrt(size))
";
    assert_eq!(
        marked("int-math-sqrt", source),
        ["int(math.sqrt(count))", "int(math.sqrt(size))"]
    );
}

#[test]
fn int_math_sqrt_rejects_conflicting_reannotations() {
    let source = "\
import math
def limit():
    n: int
    n: float = read_float()
    return int(math.sqrt(n))
";
    assert_eq!(marked("int-math-sqrt", source), [] as [&str; 0]);
}

#[test]
fn int_math_sqrt_rejects_nonintegral_and_ambiguous_origins() {
    for body in [
        "int(math.sqrt(2.5)); int(math.sqrt(-4)); int(math.sqrt(True)); int(math.sqrt(4 / 2))",
        "int(math.sqrt(9), 10); int(math.sqrt(9), base=10); int(math.sqrt(9, 2)); int(math.sqrt(*xs)); int(math.sqrt(x=1))",
        "import numpy as np\nint(np.sqrt(9)); int(custom.sqrt(9)); int(math.isqrt(9))",
        "def f(n, items): return int(math.sqrt(n)), int(math.sqrt(items.count(1)))",
        "n: float = 4\nint(math.sqrt(n))",
        "n: int = 4.5\nint(math.sqrt(n))",
        "n: float\nn = 9\nint(math.sqrt(n))",
        "n: int = -2.5\nint(math.sqrt(n))",
        "n: int = float(x)\nint(math.sqrt(n))",
        "n: int = x / 2\nint(math.sqrt(n))",
        "def f():\n    r = math.sqrt(9)\n    def patch():\n        nonlocal r\n        r = 1.5\n    patch()\n    return int(r)",
        "from builtins import int as I\nclass C:\n    int = float\n    def f(self, n: int): return I(math.sqrt(n))",
        "n = 9\nn = 9.5\nint(math.sqrt(n))",
        "n = 9\nm = n\nint(math.sqrt(m))",
        "r = math.sqrt(9)\nr = other()\nint(r)",
        "def f(n: int):\n    n = 2.5\n    return range(int(math.sqrt(n)))",
        "def f(n: float):\n    r = math.sqrt(n)\n    return range(int(r) + 1)",
        "def f(*n: int): return range(int(math.sqrt(n)))",
        "def f(n, range): return range(int(math.sqrt(n)))",
        "def f(len, xs): return int(math.sqrt(len(xs)))",
        "def f(int, n): return int(math.sqrt(9))",
        "def f(math, n: int): return int(math.sqrt(n))",
        "def f[int](n: int): return int(math.sqrt(n))",
        "def f[math](n: int): return int(math.sqrt(n))",
        "def f[range](n): return range(int(math.sqrt(n)))",
        "from builtins import int as I\ndef f[I](n: I): return int(math.sqrt(n))",
        "from builtins import int as I\ndef patch():\n    global I\n    I = float\nI(math.sqrt(9))",
        "from builtins import int as I\nint = float\ndef f(n: int): return I(math.sqrt(n))",
        "import math as m\nm = other\nint(m.sqrt(9))",
        "from math import sqrt as root\ndef patch():\n    global root\n    root = other\nint(root(9))",
        "from compat import *\nint(math.sqrt(9))",
        "for n in values: print(int(math.sqrt(n)))",
        "def f(): return f()\nx = x.copy()\nint(math.sqrt(f())); int(math.sqrt(x)); int(x)",
    ] {
        let source = format!("import math\n{body}\n");
        assert!(marked("int-math-sqrt", &source).is_empty(), "{source}");
    }
}

#[test]
fn gzip_fileobj_without_mode_reports_the_whole_call_without_edits() {
    use xpx::registry::Severity::{Error, Warning};

    let rule = "gzip-fileobj-without-mode";
    let source = "\
import gzip as gz
import compression.gzip
from compression.gzip import GzipFile as Archive
from gzip import GzipFile as GZ
from tempfile import NamedTemporaryFile as Temp
from io import open as stream
from builtins import open as builtin_open

with stream(path, 'rb') as src, Temp(delete=False) as tmp:
    tmp.write(src.read())
    tmp.seek(0)
    with gz.GzipFile(fileobj=tmp) as reader:
        data = reader.read()
raw: BinaryIO = builtin_open(path, mode='bw')
GZ(None, None, 9, raw)
Archive(fileobj=stream(path, 'ab'), mode=None)
compression.gzip.GzipFile(fileobj=open(path, 'bx'))
GZ(fileobj=Temp('w+'))
";
    assert_eq!(
        marked(rule, source),
        [
            "gz.GzipFile(fileobj=tmp)",
            "GZ(None, None, 9, raw)",
            "Archive(fileobj=stream(path, 'ab'), mode=None)",
            "compression.gzip.GzipFile(fileobj=open(path, 'bx'))",
            "GZ(fileobj=Temp('w+'))",
        ]
    );
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    let diagnostics = &result.diagnostics;
    assert!(diagnostics.iter().all(|d| d.fix.is_none()));
    assert_eq!(diagnostics[0].severity, Error);
    assert_eq!(
        diagnostics[0].message,
        "Python 3.15 opens this GzipFile for writing (3.13 and 3.14 read it), because a w+ file now reports mode 'wb+'. Pass mode=\"rb\" to read or mode=\"wb\" to write."
    );
    for (diagnostic, mode) in diagnostics[1..4].iter().zip(["wb", "ab", "xb"]) {
        assert_eq!(diagnostic.severity, Warning);
        assert_eq!(
            diagnostic.message,
            format!("GzipFile warns when it takes write mode from fileobj. Pass mode=\"{mode}\".")
        );
    }
    assert_eq!(diagnostics[4].severity, Error);
    assert!(diagnostics[4].message.contains("text stream"));
    assert!(!diagnostics[4].message.contains("3.15"));
}

#[test]
fn gzip_fileobj_without_mode_resolves_update_streams() {
    let source = "\
from compression import gzip
import tempfile as temp
import io
with open(path, 'r+b') as reader, io.open(path, 'wb+') as writer, gzip.GzipFile(fileobj=writer) as out:
    gzip.GzipFile(fileobj=reader)
    out.write(data)
archive = temp.NamedTemporaryFile(mode='w+b')
gzip.GzipFile(fileobj=archive)
gzip.GzipFile(fileobj=temp.TemporaryFile('+bw'))
gzip.GzipFile(fileobj=open(file=path, mode='b+w'))
";
    assert_eq!(
        marked("gzip-fileobj-without-mode", source),
        [
            "gzip.GzipFile(fileobj=writer)",
            "gzip.GzipFile(fileobj=archive)",
            "gzip.GzipFile(fileobj=temp.TemporaryFile('+bw'))",
            "gzip.GzipFile(fileobj=open(file=path, mode='b+w'))",
        ]
    );
}

#[test]
fn gzip_fileobj_without_mode_skips_explicit_modes_and_unproven_origins() {
    let source = "\
import gzip
from gzip import GzipFile
import io
import tempfile
raw = tempfile.TemporaryFile()
GzipFile(fileobj=raw, mode='rb')
GzipFile(None, 'wb', fileobj=raw)
GzipFile(None, mode, 9, raw)
GzipFile(fileobj=raw, mode=mode)
GzipFile(*args, fileobj=raw)
GzipFile(fileobj=raw, **kwargs)
GzipFile(None, 'rb', 9, raw, mode=None)
GzipFile(raw)
GzipFile(fileobj=io.BytesIO(data))
GzipFile(fileobj=tempfile.SpooledTemporaryFile())
GzipFile(fileobj=tempfile.TemporaryFile(**options))
GzipFile(fileobj=tempfile.NamedTemporaryFile(*args))
GzipFile(fileobj=tempfile.TemporaryFile('wb'))
GzipFile(fileobj=open(path, mode))
GzipFile(fileobj=open(path, 'rb'))
GzipFile(fileobj=open(path, 'ab+'))
GzipFile(fileobj=io.open(path, 'x+b'))
GzipFile(fileobj=open(path, 'w'))
GzipFile(fileobj=open(path, 'rb', mode='wb'))
GzipFile(fileobj=open(path, 'wb', **options))
GzipFile(fileobj=raw.buffer)
GzipFile(fileobj=make_stream())
alias = raw
GzipFile(fileobj=alias)
raw1, raw2 = open(path, 'w+b')
GzipFile(fileobj=raw1)
gzip.open(raw)
other.GzipFile(fileobj=raw)
def load(stream): return GzipFile(fileobj=stream)
def custom(open): return GzipFile(fileobj=open(path, 'w+b'))
def shadow(gzip): return gzip.GzipFile(fileobj=raw)
def local(tempfile): return GzipFile(fileobj=tempfile.TemporaryFile())
";
    assert_eq!(marked("gzip-fileobj-without-mode", source), [] as [&str; 0]);
}

#[test]
fn gzip_fileobj_without_mode_rejects_competing_bindings() {
    for source in [
        "import gzip\nf = open(path, 'wb')\ngzip.GzipFile(fileobj=f)\nf = other\n",
        "import gzip\nwith open(path, 'wb') as f:\n    f = other\n    gzip.GzipFile(fileobj=f)\n",
        "import gzip\nfrom elsewhere import *\ngzip.GzipFile(fileobj=open(path, 'wb'))\n",
        "import gzip\nif custom: import other as gzip\ngzip.GzipFile(fileobj=open(path, 'wb'))\n",
        "from other import GzipFile\nimport gzip\nGzipFile(fileobj=open(path, 'wb'))\n",
        "import gzip\nimport io\nio = custom\ngzip.GzipFile(fileobj=io.open(path, 'wb'))\n",
        "import gzip\nfrom elsewhere import open\ngzip.GzipFile(fileobj=open(path, 'wb'))\n",
    ] {
        assert!(
            marked("gzip-fileobj-without-mode", source).is_empty(),
            "{source}"
        );
    }
}

#[test]
fn temporary_directory_discarded_owner() {
    let rule = "temporary-directory-discarded-owner";
    let source = "import tempfile as tmp\nfrom tempfile import TemporaryDirectory as TempDir\nfrom pathlib import Path\na = tmp.TemporaryDirectory().name\nb = Path(TempDir(prefix='job-', delete=True).name)\nc = TempDir().name, TempDir().name\n";
    assert_eq!(
        marked(rule, source),
        [
            "tmp.TemporaryDirectory().name",
            "TempDir(prefix='job-', delete=True).name",
            "TempDir().name",
            "TempDir().name",
        ]
    );
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()));
    for source in [
        "from tempfile import TemporaryDirectory as T\nowner = T()\npath = owner.name\nwith T() as path: pass\n",
        "import tempfile\ntempfile.TemporaryDirectory(delete=False).name\ntempfile.TemporaryDirectory(delete=flag).name\ntempfile.TemporaryDirectory(delete=1).name\n",
        "import tempfile\ntempfile.TemporaryDirectory(**opts).name\ntempfile.TemporaryDirectory(*args).name\ntempfile.TemporaryDirectory(delete=True, **opts).name\n",
        "import tempfile\ntempfile.NamedTemporaryFile().name\ntempfile.TemporaryDirectory().cleanup\n",
        "from tempfile import TemporaryDirectory as T\nT().name = 'replacement'\ndel T().name\n",
        "from tempfile import TemporaryDirectory as T\ndef f(T): return T().name\n",
        "import tempfile\ndef f(tempfile): return tempfile.TemporaryDirectory().name\n",
        "import tempfile\ntempfile = other\ntempfile.TemporaryDirectory().name\n",
        "from tempfile import TemporaryDirectory as T\nfrom other import *\nT().name\n",
        "from other import TemporaryDirectory\nTemporaryDirectory().name\n",
    ] {
        assert!(marked(rule, source).is_empty(), "{source}");
    }
}

#[test]
fn sqlite_connect_keyword_arguments() {
    let rule = "sqlite-connect-keyword-arguments";
    let source = "import sqlite3 as sql\nfrom sqlite3 import connect\nsql.connect(db, (2.5))\nconnect(db, delay, flags, factory=custom)\nsql.connect(db, 3, *more, **options)\nsql.connect(db, timeout=2.5)\nsql.connect(db)\nsql.connect(db, *opts)\nsql.connect(*args, 2.5)\nengine.connect(db, 2)\n";
    assert_eq!(marked(rule, source), ["2.5", "delay", "3"]);
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()));
    for source in [
        "from sqlite3 import connect as open_db\nopen_db(db, 2)\n",
        "import sqlite3 as sql\ndef f(sql):\n    sql.connect(db, 2)\n",
        "from sqlite3 import connect\ndef f(connect):\n    connect(db, 2)\n",
        "import sqlite3 as sql\nsql = other\nsql.connect(db, 2)\n",
        "from sqlite3 import connect\nconnect = other\nconnect(db, 2)\n",
        "import sqlite3 as sql\nfrom other import *\nsql.connect(db, 2)\n",
    ] {
        assert!(marked(rule, source).is_empty(), "{source}");
    }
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
    // Call keyword forwarding is not dict merging.
    assert_eq!(marked(rule, "(f(**x) for x in xs)"), [""; 0]);
    assert_eq!(marked(rule, "[factory(**row) for row in rows]"), [""; 0]);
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

    // When both key and value are non-atomic calls, expanding `{k(): v()}` to
    // `found[k()] = v()` reverses evaluation order, so the autofix is withheld.
    let res = xpx::check_source(before, Path::new("example.py"), &rules(rule));
    assert_eq!(res.diagnostics.len(), 1);
    assert!(res.diagnostics[0].fix.is_none());

    // When the key is a pure local name, evaluation order is preserved and the fix is emitted.
    let safe_dict = "def stacks(trades):\n    return {\n        lot: Stack(group)\n        for lot, group in trades\n    }";
    assert!(fixed(rule, safe_dict).contains("found[lot] = Stack(group)"));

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

    // PEP 798 flattening hint only applies to simple list flattening, and adapts to target_version.
    let flatten = "[x for xs in lists for x in xs]";
    let cfg_313 =
        xpx::config::Config::default().with_target_version(xpx::python_ast::PythonVersion::PY313);
    let cfg_315 =
        xpx::config::Config::default().with_target_version(xpx::python_ast::PythonVersion::PY315);
    let res_313 =
        xpx::check_source_with_config(flatten, Path::new("example.py"), &rules(rule), &cfg_313);
    let res_315 =
        xpx::check_source_with_config(flatten, Path::new("example.py"), &rules(rule), &cfg_315);
    assert!(res_313.diagnostics[0].message.contains("on Python 3.15"));
    assert!(
        res_315.diagnostics[0]
            .message
            .contains("[*xs for xs in lists].")
    );
    assert!(!res_315.diagnostics[0].message.contains("on Python 3.15"));

    let dict_comp = "{k: v for row in rows for k, v in row.items()}";
    let dict_res =
        xpx::check_source_with_config(dict_comp, Path::new("example.py"), &rules(rule), &cfg_315);
    assert!(!dict_res.diagnostics[0].message.contains("[*xs"));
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
    let res = xpx::check_source(before, Path::new("example.py"), &rules(rule));
    assert_eq!(res.diagnostics.len(), 1);
    assert!(res.diagnostics[0].fix.is_none());
    assert_eq!(marked(rule, after), [""; 0]);

    // Non-adjacent (potentially pre-seeded), async, and parameter dicts stay quiet.
    for ok in [
        "def f(xs):\n    d = dict()\n    log(xs)\n    for x in xs:\n        d[x] = d.get(x, 0) + 1",
        "async def f(xs):\n    d = {}\n    async for x in xs:\n        d[x] = d.get(x, 0) + 1",
        "def f(d,xs):\n    for x in xs:\n        d[x] = d.get(x, 0) + 1",
    ] {
        assert_eq!(marked(rule, ok), [""; 0], "{ok}");
    }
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
    let res = xpx::check_source(before, Path::new("example.py"), &rules(rule));
    assert_eq!(res.diagnostics.len(), 1);
    assert!(res.diagnostics[0].fix.is_none());
    assert_eq!(marked(rule, after), [""; 0]);
    assert_eq!(
        marked(
            rule,
            "from warnings import warn\ndef f():\n    warn('old', category=PendingDeprecationWarning)"
        )
        .len(),
        1
    );
    // Regression checks: source=DeprecationWarning, stacklevel>=3, early return, __getattr__, non-literal msg, shadowed warnings.
    for ok in [
        "import warnings\ndef f(warnings):\n    warnings.warn('old', DeprecationWarning)",
        "import warnings\ndef f():\n    warnings.warn('m', UserWarning, source=DeprecationWarning)",
        "import warnings\ndef helper(msg):\n    warnings.warn(msg, DeprecationWarning, stacklevel=3)",
        "import warnings\ndef f(flag):\n    if flag:\n        return 1\n    warnings.warn('old', DeprecationWarning)",
        "import warnings\ndef __getattr__(name):\n    warnings.warn('old', DeprecationWarning)",
    ] {
        assert_eq!(marked(rule, ok), [""; 0], "{ok}");
    }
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
fn retired_fraction_to_float_and_record_without_namedtuple_stay_quiet() {
    let pack = RuleSet::from_optional_selectors(Some(&["python".to_owned()]), &[]).unwrap();
    let frac = "price = tick.numerator / tick.denominator\n";
    let res = xpx::check_source(frac, Path::new("example.py"), &pack);
    assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);

    let rec = "from dataclasses import dataclass\n\n@dataclass(frozen=True)\nclass Record:\n    value: float\n";
    let res = xpx::check_source(rec, Path::new("example.py"), &pack);
    assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);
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
    let res = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert_eq!(res.diagnostics.len(), 1);
    assert!(res.diagnostics[0].fix.is_none());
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
    let res = xpx::check_source(before, Path::new("example.py"), &rules(rule));
    assert_eq!(res.diagnostics.len(), 1);
    assert!(res.diagnostics[0].fix.is_none());
    assert_eq!(marked(rule, after), [""; 0]);
    // General hasattr probes stay quiet (only attribute-fallback ternaries fire, advice-only).
    assert_eq!(
        marked(
            rule,
            "hasattr(x, name)\nhasattr(x, 'b')\nx.a if hasattr(x,'b') else x.b"
        ),
        [""; 0]
    );
    for path in ["tests/mod.py", "test_demo.py", "a/b_test.py", "conftest.py"] {
        let result = xpx::check_source(
            "hasattr(x,'a')\nx.a if hasattr(x,'a') else x.b",
            Path::new(path),
            &rules(rule),
        );
        assert_eq!(result.diagnostics.len(), 1);
        assert!(result.diagnostics[0].fix.is_none());
    }
    let probe = xpx::check_source(
        "if hasattr(est, 'predict_proba'):\n    pass\n",
        Path::new("src/model.py"),
        &rules(rule),
    );
    assert!(probe.diagnostics.is_empty());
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
    // Explicit `X as X` re-exports are left to Ruff PLC0414.
    assert_eq!(marked(rule, "from a import B as B"), [""; 0]);
    assert_eq!(
        marked(
            rule,
            "import pandas as pd, numpy as n\nimport pyarrow as pa\nimport numpy.typing as npt\nfrom numpy import typing as npt\nimport altair as alt\nimport holoviews as hv\nimport panel as pn\nimport tkinter as tk\nfrom scipy import special as sc\nfrom array_api_compat import numpy as xp"
        ),
        [""; 0]
    );
    assert_eq!(
        marked(
            rule,
            "import numpy.testing as npt\nimport pyarrow.parquet as pq\nimport pyarrow as arrow"
        )
        .len(),
        3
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
    let src = "import json as j\nclass Shape(typing.TypedDict): pass\ndef f(x)->Shape: return j.load(x)\ndef g(x)->Shape: return j.loads(x)['a'][0]\ndef h(x): return j.load(x)[0][0][0]\ndef k(j): return j.loads(1)\ndef untyped(x): return j.loads(x)['a']";
    assert_eq!(marked(rule, src), ["j.loads(x)"]);
    // Concrete scalar/list/imported return annotations stay quiet.
    for ok in [
        "import json\ndef f(b: bytes) -> float:\n    return json.loads(b)['price']\n",
        "import json\ndef f(b: bytes) -> list[Quote]:\n    return json.loads(b)\n",
    ] {
        assert_eq!(marked(rule, ok), [""; 0], "{ok}");
    }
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
    for (product, indices) in [
        ("product(range(24), repeat=4)", "range(3)"),
        ("product(*[range(c) for c in caps])", "range(len(row) - 1)"),
        ("product(range(24), repeat=4)", "[0]"),
    ] {
        let loop_stmt = format!(
            "for row in {product}:\n    if all(row[i] < row[i + 1] for i in {indices}):\n        emit(row)"
        );
        let source = format!("from itertools import product\n{loop_stmt}\n");
        let result = xpx::check_source(&source, Path::new("example.py"), &rules(rule));
        assert_eq!(marked(rule, &source), [loop_stmt]);
        assert_eq!(result.diagnostics.len(), 1);
        assert_eq!(
            result.diagnostics[0].message,
            "This loop compares neighboring values from a Cartesian product. If every adjacent pair is checked and all positions share one pool of distinct values ordered in the desired direction, consider itertools.combinations for strict order or itertools.combinations_with_replacement for non-strict order. Preserve position limits and output order."
        );
        assert!(result.diagnostics[0].fix.is_none());
    }
    let direct = "from itertools import combinations\nfor row in combinations(pool, 4):\n    if all(row[i] < row[i + 1] for i in range(3)):\n        emit(row)";
    assert_eq!(marked(rule, direct), [""; 0]);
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
fn multiline_attribute_fallback() {
    let source = "answer = (item\n    .value) if hasattr(item, 'value') else item.old";
    let res = xpx::check_source(source, Path::new("example.py"), &rules("hasattr-probe"));
    assert_eq!(res.diagnostics.len(), 1);
    assert!(res.diagnostics[0].fix.is_none());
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
fn wildcard_import_rule_retired() {
    assert!(
        xpx::registry::all_rules()
            .iter()
            .all(|rule| rule.id != "python/wildcard-import")
    );
    for selector in ["python/wildcard-import", "wildcard-import"] {
        assert!(RuleSet::from_selectors(&[selector.to_owned()], &[]).is_err());
        assert!(RuleSet::from_selectors(&[], &[selector.to_owned()]).is_err());
    }
}

#[test]
fn toml_without_tomllib() {
    let rule = "toml-without-tomllib";
    let multiline =
        "from tomli import (\n    load,  # file\n    loads as parse,\n    TOMLDecodeError,\n)\n";
    assert_eq!(marked(rule, multiline), [multiline.trim_end()]);

    // All tomli/toml cases are advice-only (no unsafe autofix).
    for src in [
        "from tomli import loads\n",
        "import tomli as tomllib\n",
        "import os, tomli\n",
        "from tomli import __version__, loads\n",
        "from tomli import __version__ as loads\n",
        "from tomli import load as __version__, missing\n",
        "from tomli import *\n",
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
        "try:\n    from tomli import __version__\nexcept ImportError:\n    pass\n",
        "from .tomli import loads\n",
        "import toml\ntoml.dumps({'a': 1})\ntoml.dump({'a': 1}, f)\n",
    ] {
        assert_eq!(marked(rule, ok), [""; 0], "{ok}");
    }
}

#[test]
fn strptime_without_fromisoformat() {
    let rule = "strptime-without-fromisoformat";
    for src in [
        "import datetime as dt\n\ndef f(text: str):\n    return dt.datetime.strptime(text, \"%Y-%m-%d\").date()\n",
        "from datetime import date, datetime\n\ndef trading_day(text: str) -> date:\n    return datetime.strptime(text, \"%Y-%m-%d\").date()\n",
        "from datetime import datetime\n\ndef f(text: str):\n    return datetime.strptime(text, \"%Y-%m-%d\").date()\n",
        "from datetime import datetime\nv = datetime.strptime(s, \"%Y-%m-%dT%H:%M:%S.%f%z\")\n",
        "import datetime\nv = datetime.datetime.strptime(s, \"%Y-%m-%d %H:%M:%S\")\n",
    ] {
        let res = xpx::check_source(src, Path::new("example.py"), &rules(rule));
        assert_eq!(res.diagnostics.len(), 1, "{src}");
        assert!(res.diagnostics[0].fix.is_none(), "{src}");
    }
    // Bare statement validators, unbound datetime, non-ISO formats, and dynamic format strings stay quiet.
    for ok in [
        "from datetime import datetime\ndatetime.strptime(s, \"%Y-%m-%d\")\n",
        "v = datetime.strptime(text, \"%Y-%m-%d\")\n",
        "from datetime import datetime\nv = datetime.strptime(text, \"%d-%m-%Y\").date()\n",
        "from datetime import datetime\nv = datetime.strptime(text, \"%Y/%m/%d\")\n",
        "from datetime import datetime\nv = datetime.strptime(text, fmt)\n",
    ] {
        assert_eq!(marked(rule, ok), [""; 0], "{ok}");
    }
}

#[test]
fn strptime_preserves_comments_in_replacement_ranges() {
    let rule = "strptime-without-fromisoformat";
    for (imports, expression, expected_span) in [
        (
            "from datetime import datetime\n",
            "datetime.strptime(\n    text,  # calendar\n    \"%Y-%m-%d\",\n)",
            "datetime.strptime(\n    text,  # calendar\n    \"%Y-%m-%d\",\n)",
        ),
        (
            "import datetime as dt\n",
            "dt.datetime.strptime(text, \"%Y-%m-%d\").date(\n    # settlement\n)",
            "dt.datetime.strptime(text, \"%Y-%m-%d\").date(\n    # settlement\n)",
        ),
        (
            "import datetime as dt\n",
            "dt.datetime.strptime(\n    text,  # calendar\n    \"%Y-%m-%d\",\n).date()",
            "dt.datetime.strptime(\n    text,  # calendar\n    \"%Y-%m-%d\",\n).date()",
        ),
        (
            "from datetime import datetime\n",
            "datetime.strptime(\n    text,  # calendar\n    \"%Y-%m-%d\",\n).date()",
            "datetime.strptime(\n    text,  # calendar\n    \"%Y-%m-%d\",\n)",
        ),
    ] {
        let source = format!("{imports}value = {expression}\n");
        let result = xpx::check_source(&source, Path::new("example.py"), &rules(rule));
        assert!(result.syntax_error.is_none(), "{source}");
        assert_eq!(marked(rule, &source), [expected_span]);
        assert!(result.diagnostics[0].fix.is_none(), "{source}");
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
    for src in [
        "def by_market(offers: list[Offer]) -> dict[str, list[Offer]]:\n    found: dict[str, list[Offer]] = {}\n    for offer in offers:\n        found.setdefault(offer.market, []).append(offer)\n    return found\n",
        "groups = dict()\ngroups.setdefault(k, set()).add(v)\n",
        "nested = {}\nnested.setdefault(k, {})['x'] = 1\n",
    ] {
        let res = xpx::check_source(src, Path::new("example.py"), &rules(rule));
        assert_eq!(res.diagnostics.len(), 1, "{src}");
        assert!(res.diagnostics[0].fix.is_none(), "{src}");
    }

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
fn userdict_popitem_reports_both_sites_through_a_local_base() {
    let source = "\
import collections as c
class Base(c.UserDict[str, int]): pass
class Intermediate(Base): pass

@register
class Tracked(Intermediate):
    def __delitem__(self, key):
        self.deleted.append(key)
        super().__delitem__(key)

    def evict(this, /):
        return this.popitem()
";
    let rule = "userdict-popitem-bypasses-override";
    let result = xpx::check_source(source, Path::new("cache.py"), &rules(rule));
    let [hook, order] = result.diagnostics.as_slice() else {
        panic!("expected hook and order warnings: {result:?}");
    };
    assert_eq!(
        &source[hook.range],
        source.split_once("@register\n").unwrap().1.trim_end()
    );
    assert_eq!(&source[order.range], "this.popitem()");
    assert!(hook.message.contains("MutableMapping.popitem"));
    assert!(order.message.contains("newest"));
    assert!(hook.fix.is_none() && order.fix.is_none());
}

#[test]
fn userdict_popitem_distinguishes_index_updates_from_key_normalization() {
    let source = "\
from collections import UserDict as Mapping
class Lower(Mapping):
    def __delitem__(self, key):
        'Normalize the key.'
        super().__delitem__(key.lower())

class Explicit(Mapping):
    def __delitem__(this, key):
        super(Explicit, this).__delitem__(key.lower())

class Direct(Mapping):
    def __delitem__(this, key):
        del this.data[normalize(key)]

class Indexed(Mapping):
    def __delitem__(self, key):
        super().__delitem__(self._keys.pop(key.lower()))
";
    let hits = marked("userdict-popitem-bypasses-override", source);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].starts_with("class Indexed("));
}

#[test]
fn userdict_popitem_respects_conditional_and_inherited_overrides() {
    let source = "\
import sys
from collections import UserDict
from collections.abc import MutableMapping

class Gated(UserDict):
    def __delitem__(self, key): raise TypeError
    def evict(self): return self.popitem()
    if sys.version_info >= (3, 15):
        def popitem(self): return super(UserDict, self).popitem()

class Patched(UserDict):
    try:
        popitem: object = MutableMapping.popitem
    except AttributeError:
        pass

class Child(Patched):
    def __delitem__(self, key): raise TypeError
    def evict(self): return self.popitem()

class Unpatched(UserDict):
    def evict(self):
        popitem = None
        return self.popitem()
    class Inner:
        def popitem(self): pass
";
    assert_eq!(
        marked("userdict-popitem-bypasses-override", source),
        ["self.popitem()"]
    );
}

#[test]
fn userdict_popitem_requires_an_instance_method_and_its_receiver() {
    let source = "\
from collections import UserDict
class Cache(UserDict):
    @staticmethod
    def external(self): return self.popitem()
    @classmethod
    def create(cls): return cls.popitem()
    def evict(self, other):
        def inner(self): return self.popitem()
        other.popitem()
        self.data.popitem()
        self.popitem(last=False)
        return [self.popitem() for self in other]
    def rebound(self):
        self = {}
        return self.popitem()
    def nonlocal_rebound(self):
        def swap():
            nonlocal self
            self = {}
        swap()
        return self.popitem()
    def drain(self): return [self.popitem() for _ in range(len(self))]

Cache().popitem()
";
    let result = xpx::check_source(
        source,
        Path::new("cache.py"),
        &rules("userdict-popitem-bypasses-override"),
    );
    assert_eq!(result.diagnostics.len(), 1);
    assert_eq!(
        usize::from(result.diagnostics[0].range.start()),
        source.rfind("self.popitem()").unwrap()
    );
}

#[test]
fn userdict_popitem_resolves_bases_where_the_class_is_defined() {
    let source = "\
from collections import UserDict
class Outer:
    class Local(UserDict): pass
    class Sub(Local):
        def take(self, UserDict): return self.popitem()

class Shadow[UserDict](UserDict):
    def __delitem__(self, key): raise TypeError
    def take(self): return self.popitem()
";
    let result = xpx::check_source(
        source,
        Path::new("cache.py"),
        &rules("userdict-popitem-bypasses-override"),
    );
    assert_eq!(result.diagnostics.len(), 1);
    assert_eq!(
        usize::from(result.diagnostics[0].range.start()),
        source.find("self.popitem()").unwrap()
    );
}

#[test]
fn userdict_popitem_ignores_stubs_but_not_runtime_no_ops() {
    let source = "\
from collections import UserDict
class Cache(UserDict):
    def __delitem__(self, key: str) -> None: ...
    def take(self): return self.popitem()
";
    let rule = "userdict-popitem-bypasses-override";
    let stub = xpx::check_source(source, Path::new("cache.pyi"), &rules(rule));
    assert!(stub.syntax_error.is_none() && stub.diagnostics.is_empty());
    assert_eq!(marked(rule, source).len(), 2);
}

#[test]
fn userdict_popitem_uses_runtime_definitions_in_both_directions() {
    let source = "\
from collections import UserDict
from typing import TYPE_CHECKING as TC, overload
import typing
class Lower(UserDict):
    @overload
    def __delitem__(self, key: str) -> None: ...
    @overload
    def __delitem__(self, key: int) -> None: ...
    def __delitem__(self, key): super().__delitem__(str(key).lower())

class Narrow(UserDict):
    if TC:
        def __delitem__(self, key: str) -> None: ...
        def take(self): return self.popitem()

class Patched(UserDict):
    if typing.TYPE_CHECKING:
        def popitem(self): ...
    else:
        popitem = custom_popitem
    def __delitem__(self, key): raise TypeError

class Parent(UserDict):
    if TC:
        popitem = custom_popitem

class Unpatched(Parent):
    if typing.TYPE_CHECKING:
        def popitem(self): ...
    else:
        def __delitem__(self, key): raise TypeError
    @overload
    def popitem(self): ...
    def take(self): return self.popitem()
";
    let hits = marked("userdict-popitem-bypasses-override", source);
    assert_eq!(hits.len(), 2);
    assert!(hits[0].starts_with("class Unpatched("));
    assert_eq!(hits[1], "self.popitem()");
}

#[test]
fn userdict_popitem_rejects_loop_carried_and_type_parameter_shadowing() {
    let source = "\
from collections import UserDict
import collections
class Base(UserDict): pass

def make_sub():
    for i in range(2):
        if i:
            class Sub(Base):
                def __delitem__(self, key): raise TypeError
                def take(self): return self.popitem()
        Base = dict
    return Sub

def factory[UserDict]():
    class Cache(UserDict):
        def __delitem__(self, key): raise TypeError
        def take(self): return self.popitem()

class Outer[UserDict]:
    class Cache(UserDict):
        def __delitem__(self, key): raise TypeError
        def take(self): return self.popitem()

def qualified[collections]():
    class Cache(collections.UserDict):
        def take(self): return self.popitem()

def indirect[Base]():
    class Nested:
        class Cache(Base):
            def take(self): return self.popitem()

def local[Base]():
    class Base(UserDict): pass
    class Cache(Base):
        def take(cache): return cache.popitem()
";
    assert_eq!(
        marked("userdict-popitem-bypasses-override", source),
        ["cache.popitem()"]
    );
}

#[test]
fn userdict_popitem_requires_an_unambiguous_single_base_chain() {
    for (imports, base) in [
        ("import collections", "dict"),
        ("import collections", "collections.OrderedDict"),
        (
            "from collections.abc import MutableMapping",
            "MutableMapping",
        ),
        ("from collections import UserDict", "UserDict, Mixin"),
        (
            "from collections import UserDict\nclass Parent(Mixin, UserDict): pass",
            "Parent",
        ),
        ("import collections\nfrom other import UserDict", "UserDict"),
        (
            "from collections import UserDict\nUserDict = dict",
            "UserDict",
        ),
        (
            "from other import UserDict\nif flag: from collections import UserDict",
            "UserDict",
        ),
        (
            "from collections import UserDict\nclass Base(UserDict): pass\nif flag: Base = dict",
            "Base",
        ),
    ] {
        let source = format!(
            "{imports}\nclass Cache({base}):\n    def __delitem__(self, key): raise TypeError\n    def evict(self): return self.popitem()\n"
        );
        assert!(
            marked("userdict-popitem-bypasses-override", &source).is_empty(),
            "{source}"
        );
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
    // compound type alias, exception/protocol/ABC/BaseModel/Enum subclasses, private @property,
    // and properties overridden in a same-module inheritance chain (downward or upward).
    for ok in [
        "DEFAULT_TIMEOUT = 30\nTIMEOUT = DEFAULT_TIMEOUT\n",
        "_ = OrderClient\n__all__ = ['OrderClient']\n",
        "df = load()\nresult = df\n",
        "type Row = tuple[str, float]\n",
        "class MyError(Exception):\n    pass\n",
        "class MyProto(Protocol):\n    pass\n",
        "class Holder:\n    @property\n    def price(self):\n        return self._price\n",
        "class MarketModel:\n    @property\n    def energy_network(self):\n        return self.network\n\nclass CoupledMarket(MarketModel):\n    @property\n    def energy_network(self):\n        return self.network.in_energy()\n",
        "class MarketModel:\n    @property\n    def energy_network(self):\n        return self.network\n\nclass Market(MarketModel[ZonalNetwork]):\n    pass\n\nclass CoupledMarket(Market):\n    @property\n    def energy_network(self):\n        return self.network.in_energy()\n",
        "class BaseUser:\n    @property\n    def display_name(self):\n        raise NotImplementedError\n\nclass SimpleUser(BaseUser):\n    @property\n    def display_name(self):\n        return self.username\n",
        "class Outer:\n    class Base:\n        @property\n        def energy_network(self):\n            return self.network\n\nclass Sub(Outer.Base):\n    @property\n    def energy_network(self):\n        return self.network.in_energy()\n",
        "def make():\n    class Base:\n        @property\n        def value(self):\n            return self.raw\n    class Sub(Base):\n        @property\n        def value(self):\n            return self.raw + 1\n    return Sub\n",
    ] {
        assert_eq!(marked(rule, ok), [""; 0], "{ok}");
    }

    // Sibling classes, unrelated classes, shadowed nested classes, and same-class setter/deleter
    // aliases must still be flagged.
    for flagged in [
        "class Base:\n    pass\n\nclass SiblingA(Base):\n    @property\n    def price(self):\n        return self.amount\n\nclass SiblingB(Base):\n    @property\n    def price(self):\n        return self.amount * 2\n",
        "class Target:\n    @property\n    def price(self):\n        return self.amount\n\ndef f():\n    class Target:\n        pass\n    class Sub(Target):\n        @property\n        def price(self):\n            return 1\n    return Sub\n",
        "class Holder:\n    @property\n    def price(self):\n        return self.amount\n\n    @price.setter\n    def price(self, value):\n        self.amount = value\n",
    ] {
        let res = xpx::check_source(flagged, Path::new("example.py"), &rules(rule));
        assert_eq!(res.diagnostics.len(), 1, "{flagged}");
        assert!(
            res.diagnostics[0]
                .message
                .contains("unless a class in another file overrides it."),
            "{}",
            res.diagnostics[0].message
        );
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
    check_one_no_fix("strptime-without-fromisoformat", scoped_date);
    let yield_arg = "from datetime import datetime\n\ndef gen():\n    return datetime.strptime((yield text), \"%Y-%m-%d\")\n";
    check_one_no_fix("strptime-without-fromisoformat", yield_arg);

    // 4. slotted-base-without-slots resolves base lexically and withholds fix on class-variable conflict.
    let nested_shadow = "def helper():\n    class Base:\n        __slots__ = (\"x\",)\n\nclass Base:\n    pass\n\nclass Sub(Base):\n    pass\n";
    assert_eq!(marked("slotted-base-without-slots", nested_shadow), [""; 0]);
    check_one_no_fix(
        "slotted-base-without-slots",
        "class Base:\n    __slots__ = (\"x\",)\n\nclass Sub(Base):\n    size = 0\n    def __init__(self, size):\n        self.size = size\n",
    );

    // 5. setdefault-without-defaultdict detects inside comprehensions (advice-only).
    let comp_sd = "def f(keys):\n    d = {}\n    return [d.setdefault(k, []) for k in keys]\n";
    check_one_no_fix("setdefault-without-defaultdict", comp_sd);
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
    assert!(red_res.diagnostics.is_empty());

    // Unaliasing to a private __name referenced inside a class scope is withheld (Python mangling).
    let mangled_src =
        "from pkg import __value as v\nclass C:\n    def f(self):\n        return v\n";
    let mangled_res =
        xpx::check_source(mangled_src, Path::new("example.py"), &rules("import-alias"));
    assert_eq!(mangled_res.diagnostics.len(), 1);
    assert!(mangled_res.diagnostics[0].fix.is_none());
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

#[test]
fn front_pop_in_loop() {
    let rule = "front-pop-in-loop";
    for source in [
        "def f():\n    q = [1, 2]\n    while q:\n        q.pop(0)\n",
        "def f(items):\n    q = list(items)\n    while q:\n        item = q.pop(0)\n",
        "def f():\n    q: list = [(1, 2)]\n    while q:\n        a, b = q.pop(0)\n",
        "def f():\n    q = []\n    while q:\n        x: int = q.pop(0)\n",
        "from builtins import list as factory\ndef f(items):\n    q = factory(items)\n    while q:\n        q.pop(0)\n",
        "import builtins\ndef f(items):\n    q = builtins.list(items)\n    while q:\n        q.pop(0)\n",
    ] {
        assert_eq!(marked(rule, source), ["q.pop(0)"], "{source}");
        let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
        assert!(result.diagnostics[0].fix.is_none());
    }
    for source in [
        "q = [1]\nwhile q:\n    q.pop(0)\n",
        "def f(q):\n    while q:\n        q.pop(0)\n",
        "def f():\n    q = {}\n    while q:\n        q.pop(0)\n",
        "from collections import deque\ndef f():\n    q = deque()\n    while q:\n        q.pop(0)\n",
        "def f(list):\n    q = list()\n    while q:\n        q.pop(0)\n",
        "def f(use_dict):\n    if use_dict:\n        factory = dict.fromkeys\n    else:\n        from builtins import list as factory\n    q = factory([0])\n    while q:\n        q.pop(0)\n",
        "def configure():\n    global list\n    list = dict.fromkeys\ndef f():\n    q = list([0])\n    while q:\n        q.pop(0)\n",
        "from compat import *\ndef f():\n    q = list([0])\n    while q:\n        q.pop(0)\n",
        "def f():\n    q = list([0])\n    while q:\n        q.pop(0)\nlist = dict.fromkeys\n",
        "def f(flag):\n    if flag:\n        list = dict.fromkeys\n    else:\n        from builtins import list\n    q = list([0])\n    while q:\n        q.pop(0)\n",
        "import builtins\ndef configure():\n    global builtins\n    builtins = other\ndef f():\n    q = builtins.list([0])\n    while q:\n        q.pop(0)\n",
        "def f():\n    q = []\n    q = {}\n    while q:\n        q.pop(0)\n",
        "def f():\n    q = []\n    while ready:\n        q.pop(0)\n",
        "def f():\n    q = []\n    while q:\n        work()\n        q.pop(0)\n",
        "def f():\n    q = []\n    while q:\n        if ready: q.pop(0)\n",
        "def f():\n    q = []\n    while q:\n        consume(q.pop(0))\n",
        "def f():\n    q = []\n    while q:\n        a = b = q.pop(0)\n",
        "def f():\n    q = []\n    while q:\n        q.pop()\n",
        "def f():\n    q = []\n    while q:\n        q.pop(-1)\n",
        "def f():\n    q = []\n    while q:\n        q.pop(False)\n",
        "def f():\n    q = []\n    while q:\n        q.pop(0, extra=1)\n",
        "def f():\n    q = []\n    q.pop(0)\n",
        "def f():\n    q = []\n    def inner():\n        while q:\n            q.pop(0)\n",
        "def f():\n    global q\n    q = []\n    while q:\n        q.pop(0)\n",
    ] {
        assert!(marked(rule, source).is_empty(), "{source}");
    }
}

#[test]
fn tuple_concat_in_loop_reports_the_augmentation_without_a_fix() {
    let source = r#"def labels(values):
    out: tuple[str, ...] = ()
    for value in values:
        if not value:
            raise ValueError("empty")
        out += (str(value),)
    return out
"#;
    let rule = "tuple-concat-in-loop";
    assert_eq!(marked(rule, source), ["out += (str(value),)"]);
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.diagnostics[0].fix.is_none());

    let source =
        "def f(xs):\n    out = ()\n    for x in xs:\n        out += (x,)\n    return out\n";
    assert_eq!(marked(rule, source), ["out += (x,)"]);
}

#[test]
fn tuple_concat_in_loop_requires_repeatable_iterations() {
    let rule = "tuple-concat-in-loop";
    for source in [
        r"def first_valid(values):
    out = ()
    for v in values:
        if v is None:
            continue
        out += (v,)
        break
    return out
",
        "def f():\n    out = ()\n    for v in (1,):\n        out += (v,)\n    return out\n",
        "def f():\n    out = ()\n    for v in []:\n        out += (v,)\n    return out\n",
        "def f():\n    out = ()\n    for v in [1]:\n        out += (v,)\n    return out\n",
        "def f(xs):\n    out = ()\n    for v in xs:\n        out += (v,)\n        return None\n",
        "def f(xs):\n    out = ()\n    for v in xs:\n        out += (v,)\n        raise ValueError\n",
    ] {
        assert!(marked(rule, source).is_empty(), "{source}");
    }
    for source in [
        "def f():\n    out = ()\n    for v in (1, 2):\n        out += (v,)\n    return out\n",
        "def f(xs):\n    out = ()\n    for v in (*xs,):\n        out += (v,)\n    return out\n",
        "def f(xs):\n    out = ()\n    for v in xs:\n        out += (v,)\n        if v is None:\n            continue\n        break\n    return out\n",
    ] {
        assert_eq!(marked(rule, source), ["out += (v,)"], "{source}");
    }
}

#[test]
fn tuple_concat_in_loop_rejects_other_writes_and_observers() {
    let rule = "tuple-concat-in-loop";
    for source in [
        "out = ()\nfor x in xs:\n    out += (x,)\n",
        "class C:\n    out = ()\n    for x in xs:\n        out += (x,)\n",
        "async def f(xs):\n    out = ()\n    async for x in xs:\n        out += (x,)\n",
        "def f(xs):\n    out = ()\n    while xs:\n        out += (xs.pop(),)\n",
        "def f(xs):\n    out = []\n    for x in xs:\n        out += (x,)\n",
        "def f(xs):\n    out = (0,)\n    for x in xs:\n        out += (x,)\n",
        "def f(xs):\n    out = ()\n    before()\n    for x in xs:\n        out += (x,)\n",
        "def f(xs, out):\n    out = ()\n    for x in xs:\n        out += (x,)\n",
        "def f(xs):\n    out = ()\n    for x in xs:\n        out[0] += (x,)\n",
        "def f(xs):\n    out = ()\n    for x in xs:\n        if x:\n            out += (x,)\n",
        "def f(xs):\n    out = ()\n    for x in xs:\n        out += (x,)\n        out += (x,)\n",
        "def f(xs):\n    out = ()\n    for x in xs:\n        out += (x,)\n    out = None\n",
        "def f(xs):\n    out = ()\n    for x in xs:\n        out *= (x,)\n",
        "def f(xs):\n    out = ()\n    for x in xs:\n        out += (*x,)\n",
        "def f(xs):\n    out = ()\n    for x in xs:\n        out += (x, x)\n",
        "def f():\n    out = ()\n    for x in out:\n        out += (x,)\n",
        "def f(xs):\n    out = ()\n    for out in xs:\n        out += (out,)\n",
        "def f(xs, snapshots):\n    out = ()\n    for x in xs:\n        snapshots.append(out)\n        out += (x,)\n",
        "def f(xs, snapshots):\n    out = ()\n    for x in xs:\n        out += (x,)\n        snapshots.append(out)\n",
        "def f(xs):\n    out = ()\n    for x in xs:\n        out += (len(out),)\n",
        "def f(xs):\n    out = ()\n    for x in xs:\n        out += (x,)\n    else:\n        consume(out)\n",
        "def f(xs):\n    out = ()\n    for x in xs:\n        out += (x,)\n    return lambda: out\n",
        "def f(xs):\n    global out\n    out = ()\n    for x in xs:\n        out += (x,)\n",
        "def f(xs):\n    out = ()\n    def inner():\n        nonlocal out\n        out = ()\n        for x in xs:\n            out += (x,)\n",
        "def f(xs):\n    out = ()\n    for x in xs:\n        out += (x,)\n    def clear():\n        nonlocal out\n        out = ()\n",
    ] {
        assert!(marked(rule, source).is_empty(), "{source}");
    }
}

#[test]
fn exp_minus_one_reports_both_polarities_without_autofix() {
    let rule = "exp-minus-one";
    let source = "\
import math
import math as m
from math import exp
from math import exp as m_exp

def cases(x: float, half_life: float) -> tuple[float, ...]:
    y: float = math.exp(x) - 1.0
    return (
        y,
        1 - math.exp(-math.log(2.0) / half_life),
        m.exp(x) - 1,
        1.0 - m.exp(-x),
        exp(x) - 0x1,
        1e0 - m_exp(x),
        float(f\"{x=} {math.exp(x) - 1.:.3g}\"),
    )
";
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.syntax_error.is_none());
    let spans: Vec<&str> = result
        .diagnostics
        .iter()
        .map(|d| &source[usize::from(d.range.start())..usize::from(d.range.end())])
        .collect();
    assert_eq!(
        spans,
        [
            "math.exp(x) - 1.0",
            "1 - math.exp(-math.log(2.0) / half_life)",
            "m.exp(x) - 1",
            "1.0 - m.exp(-x)",
            "exp(x) - 0x1",
            "1e0 - m_exp(x)",
            "math.exp(x) - 1.",
        ]
    );
    assert!(
        result
            .diagnostics
            .iter()
            .all(|d| d.severity == xpx::registry::Severity::Info && d.fix.is_none())
    );
    assert_eq!(
        result.diagnostics[0].message,
        "For exponents near zero, `exp(x) - 1` can lose precision. Use `math.expm1(x)` with the same argument if rounding and the sign of zero may change."
    );
    assert_eq!(
        result.diagnostics[1].message,
        "For exponents near zero, `1 - exp(x)` can lose precision. Use `(-math.expm1(x))` with the same argument if rounding and the sign of zero may change."
    );
    assert_eq!(result.diagnostics[2].message, result.diagnostics[0].message);
    assert_eq!(result.diagnostics[3].message, result.diagnostics[1].message);
    assert_eq!(
        result.diagnostics[4].message,
        "For exponents near zero, `exp(x) - 1` can lose precision. Use `math.expm1(x)` with the same argument if rounding and the sign of zero may change. Import `expm1` from `math` if needed."
    );
    assert_eq!(
        result.diagnostics[5].message,
        "For exponents near zero, `1 - exp(x)` can lose precision. Use `(-math.expm1(x))` with the same argument if rounding and the sign of zero may change. Import `expm1` from `math` if needed."
    );
    assert_eq!(result.diagnostics[6].message, result.diagnostics[0].message);
    let summary = xpx::registry::all_rules()
        .iter()
        .find(|r| r.id == "python/exp-minus-one")
        .unwrap()
        .summary;
    assert!(summary.contains("-math.expm1(x)"), "{summary}");

    assert_eq!(
        marked(
            rule,
            "import math\nclass C:\n    def f(self, x):\n        return math.exp(x) - 1\n"
        ),
        ["math.exp(x) - 1"]
    );

    let (safe_out, safe_applied) = apply_fixes(source, &result.diagnostics, false);
    let (unsafe_out, unsafe_applied) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(safe_applied, 0);
    assert_eq!(unsafe_applied, 0);
    assert_eq!(safe_out, source);
    assert_eq!(unsafe_out, source);
}

#[test]
fn exp_minus_one_and_elapsed_sub_rules_gate_independently() {
    let source = "\
import math
import time

def work(x: float) -> tuple[float, float]:
    start = time.time()
    delta = math.exp(x) - 1
    return time.time() - start, delta
";
    let only_exp = rules("exp-minus-one");
    let only_elapsed = rules("elapsed-without-perf-counter");
    let both = RuleSet::from_selectors(
        &[
            "python/exp-minus-one".to_owned(),
            "python/elapsed-without-perf-counter".to_owned(),
        ],
        &[],
    )
    .unwrap();

    let ids = |set: &RuleSet| -> Vec<&'static str> {
        let res = xpx::check_source(source, Path::new("example.py"), set);
        assert!(res.syntax_error.is_none());
        res.diagnostics.iter().map(|d| d.rule.id).collect()
    };
    assert_eq!(ids(&only_exp), ["python/exp-minus-one"]);
    assert_eq!(ids(&only_elapsed), ["python/elapsed-without-perf-counter"]);
    assert_eq!(
        ids(&both),
        [
            "python/exp-minus-one",
            "python/elapsed-without-perf-counter",
        ]
    );
}

#[test]
fn exp_minus_one_stays_silent_on_adversarial_and_control_modules() {
    let rule = "exp-minus-one";
    let pre = "import math\nimport warnings\nimport numpy as np\n";
    for body in [
        "def f(bits, a, d):\n    import cmath\n    return {1, 2} - {1}, frozenset({1}) - frozenset(), (bits | 1) - 1, np.exp(a) - 1, cmath.exp(a) - 1, d.exp() - 1\n",
        "class Sub:\n    def __sub__(self, other): return 0\n    def __rsub__(self, other): return 0\ndef f(x):\n    return Sub() - 1, 1 - Sub()\n",
        "class Base:\n    def exp(self, x): return x\nclass Child(Base):\n    def exp(self, x): return 42\nclass Proxy:\n    def __getattr__(self, key): return getattr(math, key)\ndef f(x):\n    p = Proxy()\n    return Base().exp(x) - 1, 1 - Child().exp(x), Proxy().exp(x) - 1, p.exp(x) - 1\n",
        "from m import *\ndef f(x): return math.exp(x) - 1\n",
        "from math import exp\nfrom m import *\ndef f(x): return exp(x) - 1\n",
        "def f(math, x): return math.exp(x) - 1\n",
        "from math import exp\ndef f(exp, x): return exp(x) - 1\n",
        "def f(x):\n    y = math.exp(x) - 1\n    math = object()\n    return y\n",
        "def f(x): return 1 - math.exp(x)\ndef change(other):\n    global math\n    math = other\n",
        "def outer(x):\n    import math\n    def inner(other):\n        nonlocal math\n        math = other\n    return math.exp(x) - 1\n",
        "def f(flag, x):\n    if flag:\n        import math\n    else:\n        import cmath as math\n    return math.exp(x) - 1\n",
        "try:\n    from math import exp\nexcept ImportError:\n    def exp(x): return x\ndef f(x): return exp(x) - 1\n",
        "def f[math](x): return math.exp(x) - 1\n",
        "from math import exp\ndef f[exp](x): return exp(x) - 1\n",
        "def f[*math](x): return math.exp(x) - 1\n",
        "def f[**math](x): return math.exp(x) - 1\n",
        "class C[math]:\n    v = math.exp(x) - 1\n",
        "def f(x, xs, float):\n    return (\n        math.exp(x) - True,\n        math.exp(x) - 1j,\n        math.exp(x) - 2,\n        math.exp(x) - float(1),\n        math.exp(x) - (+1),\n        math.exp(x) - (1 + 0),\n        -math.exp(x) - 1,\n        math.exp(*xs) - 1,\n        math.exp(x=x) - 1,\n        math.exp(x, **xs) - 1,\n        math.exp() - 1,\n        math.exp(x, 2) - 1,\n        math.exp(-2) - 1,\n        math.exp(2) - 1,\n        math.exp(+0.5) - 1,\n        1 - math.exp(-0.0),\n        math.log(1 + x),\n    )\n",
        "def f(x: Foo[math.exp(y) - 1]) -> Bar[1 - math.exp(y)]:\n    z: Annotated[float, math.exp(y) - 1] = 0.0\n    return z\n",
        "type Alias = Foo[math.exp(x) - 1]\ndef f[T: Foo[math.exp(x) - 1]](a: T): return a\n",
        "def f(x):\n    return t\"{math.exp(x) - 1}\", t\"{1 - math.exp(x)}\", f\"{math.exp(x) - 1=}\", f\"{g(1 - math.exp(x))=}\", f\"{x:{math.exp(x) - 1=}}\"\n",
    ] {
        let source = format!("{pre}{body}");
        assert!(marked(rule, &source).is_empty(), "{source}");
    }
    for source in [
        "def f(x): return math.exp(x) - 1\n",
        "def f(x): return exp(x) - 1\n",
        "from . import math\ndef f(x): return math.exp(x) - 1\n",
        "math = object()\nclass C:\n    if flag:\n        import math\n    v = math.exp(x) - 1\n",
        "from __future__ import annotations\nimport math\nx: Foo[math.exp(y) - 1]\n",
        "import math as __m\nimport cmath as _C__m\nclass C:\n    def f(self, x):\n        return __m.exp(x) - 1\n",
        "from math import exp as __exp\nfrom cmath import exp as _C__exp\nclass C:\n    def f(self, x):\n        return 1 - __exp(x)\n",
        "import math as __m\nclass C:\n    v = __m.exp(x) - 1\n    def g(self, xs):\n        return [__m.exp(v) - 1 for v in xs]\n",
        "if flag:\n    from math import exp\n    y = exp(x) - 1\n",
        "def f(flag, x):\n    if flag:\n        import math\n        return math.exp(x) - 1\n    return 0.0\n",
        "try:\n    import math\nexcept ImportError:\n    pass\ny = math.exp(x) - 1\n",
        "math: object\nif flag:\n    import math\ny = math.exp(x) - 1\n",
    ] {
        assert!(marked(rule, source).is_empty(), "{source}");
    }
}

#[test]
fn catch_warnings_action_reports_exact_spans_and_messages_without_autofix() {
    let rule = "catch-warnings-action";
    let source = "\
import warnings
import warnings as w
from warnings import catch_warnings, simplefilter
from warnings import catch_warnings as cw, simplefilter as sf

with warnings.catch_warnings():
    warnings.simplefilter(\"ignore\", UserWarning)  # trailing comment
    warnings.warn(\"module\", stacklevel=2)

def capture() -> int:
    with warnings.catch_warnings(record=True) as caught:
        warnings.simplefilter(\"always\")
        warnings.warn(\"example\", stacklevel=2)
        return len(caught)

def direct_and_nested() -> None:
    with catch_warnings(record=False) as outer:
        simplefilter(\"default\", FutureWarning)
        with cw():
            sf(\"error\", ResourceWarning)
            warnings.simplefilter(\"ignore\")
            warnings.warn(\"nested\", stacklevel=2)
        assert outer is None

class Service:
    def check(self) -> None:
        with w.catch_warnings(record=True) as recorded:
            w.simplefilter(\"always\")
            warnings.warn(\"method\", stacklevel=2)
            assert recorded is not None

def loop_without_target() -> None:
    for _ in range(2):
        with warnings.catch_warnings():
            warnings.simplefilter(\"ignore\")
            warnings.warn(\"loop\", stacklevel=2)
";
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.syntax_error.is_none());
    let spans: Vec<&str> = result
        .diagnostics
        .iter()
        .map(|d| &source[usize::from(d.range.start())..usize::from(d.range.end())])
        .collect();
    assert_eq!(
        spans,
        [
            "warnings.simplefilter(\"ignore\", UserWarning)",
            "warnings.simplefilter(\"always\")",
            "simplefilter(\"default\", FutureWarning)",
            "sf(\"error\", ResourceWarning)",
            "w.simplefilter(\"always\")",
            "warnings.simplefilter(\"ignore\")",
        ]
    );
    assert!(
        result
            .diagnostics
            .iter()
            .all(|d| d.severity == xpx::registry::Severity::Info && d.fix.is_none())
    );
    assert_eq!(
        result.diagnostics[0].message,
        "On Python 3.11+, pass `action=\"ignore\", category=UserWarning` to `catch_warnings` and remove this `simplefilter` call. Keep any `record` setting and `as` target."
    );
    assert_eq!(
        result.diagnostics[1].message,
        "On Python 3.11+, pass `action=\"always\"` to `catch_warnings` and remove this `simplefilter` call. Keep any `record` setting and `as` target."
    );
    assert_eq!(
        result.diagnostics[2].message,
        "On Python 3.11+, pass `action=\"default\", category=FutureWarning` to `catch_warnings` and remove this `simplefilter` call. Keep any `record` setting and `as` target."
    );
    assert_eq!(
        result.diagnostics[3].message,
        "On Python 3.11+, pass `action=\"error\", category=ResourceWarning` to `catch_warnings` and remove this `simplefilter` call. Keep any `record` setting and `as` target."
    );
    assert_eq!(result.diagnostics[4].message, result.diagnostics[1].message);
    assert_eq!(
        result.diagnostics[5].message,
        "On Python 3.11+, pass `action=\"ignore\"` to `catch_warnings` and remove this `simplefilter` call. Keep any `record` setting and `as` target."
    );

    let (safe_out, safe_applied) = apply_fixes(source, &result.diagnostics, false);
    let (unsafe_out, unsafe_applied) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(safe_applied, 0);
    assert_eq!(unsafe_applied, 0);
    assert_eq!(safe_out, source);
    assert_eq!(unsafe_out, source);
}

#[test]
fn catch_warnings_action_stays_silent_on_adversarial_and_control_modules() {
    let rule = "catch-warnings-action";
    let pre = "import warnings\nimport math\nimport numpy as np\n";
    for body in [
        // Unrelated stdlib/user types, sets, frozensets, bitmasks, custom simplefilter methods.
        "class Filter:\n    def simplefilter(self, action): return action\ndef f(bits, obj):\n    return {1, 2} - {1}, frozenset({1}) - frozenset(), bits & 1, (bits | 1) - 1, {'a': 1}, Filter().simplefilter('always'), obj.simplefilter('ignore')\n",
        "class Filter:\n    def simplefilter(self, action): return action\ndef f():\n    flt = Filter()\n    with warnings.catch_warnings():\n        flt.simplefilter('always')\n        run()\n",
        // Subclass overriding __enter__.
        "class Custom(warnings.catch_warnings):\n    def __enter__(self): return self\n    def __exit__(self, *args): return True\ndef f():\n    with Custom() as current:\n        warnings.simplefilter('always')\n        run(current)\n",
        // Proxy category and conditional descriptors.
        "class Proxy:\n    def __getattr__(self, key): return UserWarning\ndef f(lookup):\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore', Proxy().category)\n        run()\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore', lookup.category)\n        run()\n",
        "class Desc:\n    def __get__(self, inst, owner): return UserWarning\nclass Holder:\n    cat = Desc()\ndef f():\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore', Holder().cat)\n        run()\n",
        // Star imports, shadowed parameters, external global/nonlocal rebinding, rebound from-imports, shadowed categories.
        "from m import *\ndef f():\n    with warnings.catch_warnings():\n        warnings.simplefilter('error')\n        run()\n",
        "from m import *\ndef f():\n    import warnings\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore')\n        run()\n",
        "from m import *\ndef f():\n    import warnings\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore', UserWarning)\n        run()\n",
        "def f(warnings):\n    with warnings.catch_warnings():\n        warnings.simplefilter('always')\n        run()\n",
        "def f():\n    with warnings.catch_warnings():\n        warnings.simplefilter('always')\n        run()\ndef change(other):\n    global warnings\n    warnings = other\n",
        "from warnings import catch_warnings, simplefilter\nsimplefilter = custom_filter\ndef f():\n    with catch_warnings():\n        simplefilter('always')\n        run()\n",
        "from warnings import catch_warnings, simplefilter\nfrom other import simplefilter\ndef f():\n    with catch_warnings():\n        simplefilter('always')\n        run()\n",
        "from warnings import simplefilter\ndel simplefilter\ndef f():\n    with warnings.catch_warnings():\n        simplefilter('always')\n        run()\n",
        "def f(UserWarning):\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore', UserWarning)\n        run()\n",
        "UserWarning = CustomWarning\ndef f():\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore', UserWarning)\n        run()\n",
        "def f():\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore', UserWarning)\n        run()\ndef change(other):\n    global UserWarning\n    UserWarning = other\n",
        "def f[UserWarning]():\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore', UserWarning)\n        run()\n",
        "def f[warnings]():\n    with warnings.catch_warnings():\n        warnings.simplefilter('always')\n        run()\n",
        "class C[warnings]:\n    def m(self):\n        with warnings.catch_warnings():\n            warnings.simplefilter('always')\n            run()\n",
        "class C[FutureWarning]:\n    def m(self):\n        with warnings.catch_warnings():\n            warnings.simplefilter('ignore', FutureWarning)\n            run()\n",
        // Class bodies.
        "class C:\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore')\n        x = run()\n",
        // Multiple managers, async with, unsafe/reused/module/global/nonlocal/colliding targets.
        "def f(noisy):\n    with warnings.catch_warnings(), noisy():\n        warnings.simplefilter('always')\n        run()\n    with noisy(), warnings.catch_warnings():\n        warnings.simplefilter('always')\n        run()\n",
        "async def f():\n    async with warnings.catch_warnings():\n        warnings.simplefilter('always')\n        run()\n",
        "def f(obj, items):\n    with warnings.catch_warnings() as obj.captured:\n        warnings.simplefilter('ignore')\n        run()\n    with warnings.catch_warnings() as items[0]:\n        warnings.simplefilter('ignore')\n        run()\n    with warnings.catch_warnings() as (a, b):\n        warnings.simplefilter('ignore')\n        run(a, b)\n",
        "with warnings.catch_warnings(record=True) as caught:\n    warnings.simplefilter('always')\n    run(caught)\n",
        "def f(caught):\n    with warnings.catch_warnings(record=True) as caught:\n        warnings.simplefilter('always')\n        run(caught)\n",
        "def f():\n    caught = None\n    with warnings.catch_warnings(record=True) as caught:\n        warnings.simplefilter('always')\n        run(caught)\n",
        "def f():\n    with warnings.catch_warnings(record=True) as caught:\n        warnings.simplefilter('always')\n        run(caught)\n    with warnings.catch_warnings(record=True) as caught:\n        warnings.simplefilter('always')\n        run(caught)\n",
        "def f():\n    for _ in range(2):\n        with warnings.catch_warnings(record=True) as caught:\n            warnings.simplefilter('always')\n            run(caught)\n",
        "def f(cond):\n    while cond():\n        with warnings.catch_warnings(record=True) as caught:\n            warnings.simplefilter('ignore')\n            run(caught)\n",
        "class C:\n    def probe(self, _C__w):\n        with warnings.catch_warnings(record=True) as __w:\n            warnings.simplefilter('ignore', ResourceWarning)\n            run(__w)\n",
        "class C:\n    def probe(self, __w):\n        with warnings.catch_warnings(record=True) as _C__w:\n            warnings.simplefilter('ignore', ResourceWarning)\n            run(_C__w)\n",
        "def f():\n    global caught\n    with warnings.catch_warnings(record=True) as caught:\n        warnings.simplefilter('always')\n        run(caught)\n",
        "def outer():\n    caught = None\n    def inner():\n        nonlocal caught\n        with warnings.catch_warnings(record=True) as caught:\n            warnings.simplefilter('always')\n            run(caught)\n",
        "def outer():\n    with warnings.catch_warnings(record=True) as caught:\n        warnings.simplefilter('always')\n        run(caught)\n    def inner():\n        nonlocal caught\n        caught = []\n",
        "def f():\n    with warnings.catch_warnings(record=True) as warnings:\n        warnings.simplefilter('always')\n        run()\n",
        "def f():\n    with warnings.catch_warnings(record=True) as UserWarning:\n        warnings.simplefilter('always', UserWarning)\n        run()\n",
        // Unsupported context call args and filter forms.
        "def f(mock, flag, action, args, kwargs):\n    with warnings.catch_warnings(module=mock):\n        warnings.simplefilter('ignore')\n        run()\n    with warnings.catch_warnings(action='error'):\n        warnings.simplefilter('ignore')\n        run()\n    with warnings.catch_warnings(record=flag):\n        warnings.simplefilter('ignore')\n        run()\n    with warnings.catch_warnings(record=1):\n        warnings.simplefilter('ignore')\n        run()\n    with warnings.catch_warnings(record=True, action='ignore'):\n        warnings.simplefilter('always')\n        run()\n    with warnings.catch_warnings(**kwargs):\n        warnings.simplefilter('ignore')\n        run()\n    with warnings.catch_warnings():\n        warnings.filterwarnings('ignore', message='partial')\n        run()\n    with warnings.catch_warnings():\n        run()\n        warnings.simplefilter('ignore')\n    with warnings.catch_warnings():\n        pass\n        warnings.simplefilter('ignore')\n        run()\n    with warnings.catch_warnings():\n        'docstring'\n        warnings.simplefilter('ignore')\n        run()\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore')\n    with warnings.catch_warnings():\n        warnings.simplefilter(action())\n        run()\n    with warnings.catch_warnings():\n        warnings.simplefilter('bad-action')\n        run()\n    with warnings.catch_warnings():\n        warnings.simplefilter('once')\n        run()\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore', DeprecationWarning)\n        run()\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore', CustomWarning)\n        run()\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore', UserWarning, 10)\n        run()\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore', lineno=0)\n        run()\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore', append=True)\n        run()\n    with warnings.catch_warnings():\n        warnings.simplefilter(action='ignore')\n        run()\n    with warnings.catch_warnings():\n        warnings.simplefilter(*args)\n        run()\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore', **kwargs)\n        run()\n",
    ] {
        let source = format!("{pre}{body}");
        assert!(marked(rule, &source).is_empty(), "{source}");
    }
    for source in [
        "def f():\n    with warnings.catch_warnings():\n        warnings.simplefilter('always')\n        run()\n",
        "from . import warnings\ndef f():\n    with warnings.catch_warnings():\n        warnings.simplefilter('always')\n        run()\n",
        "if flag:\n    import warnings\ndef f():\n    with warnings.catch_warnings():\n        warnings.simplefilter('always')\n        run()\n",
        "import warnings as __w\nclass C:\n    def f(self):\n        with __w.catch_warnings():\n            __w.simplefilter('always')\n            run()\n",
        "import warnings\ndef f():\n    with warnings.catch_warnings():\n        warnings.simplefilter('always')\n        run()\n    import warnings\n",
        "import builtins\nimport warnings\ndef f():\n    with warnings.catch_warnings():\n        warnings.simplefilter('ignore', builtins.UserWarning)\n        run()\n",
    ] {
        assert!(marked(rule, source).is_empty(), "{source}");
    }
}

#[test]
fn elapsed_without_perf_counter_saved_endpoints() {
    let rule = "elapsed-without-perf-counter";
    let expected_msg = "This measures a duration with the clock of the system, which can be set back. For elapsed time, use the time module's perf_counter() at both endpoints. Keep wall-clock readings for timestamps.";

    let spec_case = "\
import time
def duration(work):
    start = time.time()
    work()
    checkpoint = time.time()
    print(checkpoint - start)
    work()
    end = time.time()
    return end - start
";
    let res = xpx::check_source(spec_case, Path::new("example.py"), &rules(rule));
    assert!(res.syntax_error.is_none());
    let spans: Vec<&str> = res
        .diagnostics
        .iter()
        .map(|d| &spec_case[usize::from(d.range.start())..usize::from(d.range.end())])
        .collect();
    assert_eq!(spans, ["checkpoint - start", "end - start"]);
    assert!(res.diagnostics.iter().all(|d| d.message == expected_msg));
    assert!(res.diagnostics.iter().all(|d| d.fix.is_none()));

    // Loop progress + post-loop endpoint (matches scikit-learn _nmf.py pattern).
    let loop_case = "\
import time
def fit(work, verbose):
    start_time = time.time()
    for step in range(10):
        work()
        if verbose and step % 5 == 0:
            iter_time = time.time()
            print(iter_time - start_time)
    if verbose:
        end_time = time.time()
        print(end_time - start_time)
";
    assert_eq!(
        marked(rule, loop_case),
        ["iter_time - start_time", "end_time - start_time"]
    );

    // Aliased imports, from-imports, typed assignments, module/class scope, and same-line stmts.
    for src in [
        "import time as t\ndef f():\n    start = t.time()\n    end = t.time()\n    return end - start\n",
        "from time import time\ndef f():\n    start = time()\n    end = time()\n    return end - start\n",
        "from time import time as now\ndef f():\n    start = now()\n    end = now()\n    return end - start\n",
        "import time\ndef f() -> float:\n    start: float = time.time()\n    end: float = time.time()\n    return end - start\n",
        "import time\nstart = time.time()\nend = time.time()\nelapsed = end - start\n",
        "import time\nclass C:\n    start = time.time()\n    end = time.time()\n    elapsed = end - start\n",
        "import time\ndef f():\n    start = time.time(); end = time.time(); return end - start\n",
    ] {
        assert_eq!(marked(rule, src), ["end - start"], "{src}");
    }

    // Direct clock path retains its unsafe two-edit fix and original message alongside a saved hit.
    let mixed = "\
import time
def f():
    a = time.time()
    d1 = time.time() - a
    b = time.time()
    c = time.time()
    return d1 + (c - b)
";
    let res = xpx::check_source(mixed, Path::new("example.py"), &rules(rule));
    assert_eq!(res.diagnostics.len(), 2);
    assert!(res.diagnostics[0].fix.is_some());
    assert!(res.diagnostics[1].fix.is_none());
    assert_eq!(res.diagnostics[1].message, expected_msg);
    let (rewritten, applied) = apply_fixes(mixed, &res.diagnostics, true);
    assert_eq!(applied, 1);
    assert!(rewritten.contains("a = time.perf_counter()"));
    assert!(rewritten.contains("d1 = time.perf_counter() - a"));
    assert!(rewritten.contains("b = time.time()"));
}

#[test]
fn elapsed_without_perf_counter_saved_endpoints_negatives() {
    let rule = "elapsed-without-perf-counter";
    for src in [
        // Spec negative controls: mixed clocks, reassigned end, self-subtraction.
        "import time\ndef f():\n    start = time.time()\n    end = time.monotonic()\n    return end - start\n",
        "import time\ndef f():\n    start = time.monotonic()\n    end = time.time()\n    return end - start\n",
        "import time\ndef f():\n    start = time.time()\n    end = time.perf_counter()\n    return end - start\n",
        "import time\ndef f():\n    start = time.time()\n    end = time.time()\n    end = 0.0\n    return end - start\n",
        "import time\ndef f():\n    start = time.time()\n    end = time.time()\n    d = end - start\n    end = 0.0\n    return d\n",
        "import time\ndef f():\n    start = time.time()\n    return start - start\n",
        // Ordering controls.
        "import time\ndef f():\n    start = time.time()\n    end = time.time()\n    return start - end\n",
        "import time\ndef f(ready):\n    start = time.time()\n    for _ in range(2):\n        if ready:\n            print(end - start)\n        end = time.time()\n",
        // Scope, conditional class fallback, rebinding, non-simple targets, and external mutation.
        "import time\nstart = time.time()\ndef f():\n    end = time.time()\n    return end - start\n",
        "import time\nstart, end = 20, 33\nclass Window:\n    if False:\n        start = time.time()\n        end = time.time()\n    elapsed = end - start\n",
        "import time\ndef f():\n    start = time.time()\n    end = time.time()\n    return [end - start for _ in range(1)]\n",
        "import time\ndef f(start=None):\n    if start is None:\n        start = time.time()\n    end = time.time()\n    return end - start\n",
        "import time\ndef outer():\n    start = time.time()\n    end = time.time()\n    def mutate():\n        nonlocal end\n        end = 0.0\n    mutate()\n    return end - start\n",
        "import time\nstart = time.time()\nend = time.time()\ndef mutate():\n    global end\n    end = 0.0\nelapsed = end - start\n",
        "import time\ndef f():\n    start = time.time()\n    end = time.time()\n    end += 1.0\n    return end - start\n",
        "import time\ndef f():\n    start = end = time.time()\n    return end - start\n",
        "import time\ndef f():\n    _, start = 0, time.time()\n    end = time.time()\n    return end - start\n",
        // Import ambiguity, star imports, shadowing, PEP 695 type params, wrong module/function.
        "import time\nfrom compat import *\ndef f():\n    start = time.time()\n    end = time.time()\n    return end - start\n",
        "from time import *\ndef f():\n    start = time()\n    end = time()\n    return end - start\n",
        "import time\ndef f(time):\n    start = time.time()\n    end = time.time()\n    return end - start\n",
        "import time\ndef f():\n    start = time.time()\n    end = time.time()\n    return end - start\ndef patch(x):\n    global time\n    time = x\n",
        "if flag:\n    import time\nelse:\n    import fake as time\ndef f():\n    start = time.time()\n    end = time.time()\n    return end - start\n",
        "from time import time as now\ndef patch(x):\n    global now\n    now = x\ndef f():\n    start = now()\n    end = now()\n    return end - start\n",
        "import time\ndef f[time]():\n    start = time.time()\n    end = time.time()\n    return end - start\n",
        "import time\nclass Box[time]:\n    def m(self):\n        start = time.time()\n        end = time.time()\n        return end - start\n",
        "from datetime import time\ndef f():\n    start = time()\n    end = time()\n    return end - start\n",
        "import time\ndef f():\n    start = time.time_ns()\n    end = time.time_ns()\n    return end - start\n",
        "import time\ndef f():\n    start = time.time(1)\n    end = time.time(1)\n    return end - start\n",
        "if flag:\n    from time import time as float\nstart = float()\nend = float()\nelapsed = end - start\n",
        "import time\nclass C:\n    start = time.time()\n    end = time.time()\n    elapsed = end - start\n    time = object\n",
        // Self-referential / recursive code must not stack overflow.
        "import time\ndef f():\n    return f()\ndef g(x, y):\n    x = x.copy()\n    y = y.copy()\n    return y - x\n",
    ] {
        assert!(marked(rule, src).is_empty(), "unexpected hit:\n{src}");
    }
}

#[test]
fn list_slice_on_iterator_reports_supported_producers_and_bounds() {
    let rule = "list-slice-on-iterator";
    let expected_msg = "This slice collects the entire iterator first. If only a prefix is needed, and skipping tail side effects or errors and evaluating the stop bound up front are acceptable, apply itertools.islice before collecting it.";

    let spec_case = "\
def sample(names, scores):
    return list(zip(names, scores))[:5]
";
    let res = xpx::check_source(spec_case, Path::new("example.py"), &rules(rule));
    assert!(res.syntax_error.is_none());
    assert_eq!(res.diagnostics.len(), 1);
    let diag = &res.diagnostics[0];
    assert_eq!(
        &spec_case[usize::from(diag.range.start())..usize::from(diag.range.end())],
        "list(zip(names, scores))[:5]"
    );
    assert_eq!(diag.severity, xpx::registry::Severity::Info);
    assert_eq!(diag.message, expected_msg);
    assert!(diag.fix.is_none());

    let preamble = "\
import builtins as bi
from builtins import len as size, list as make_list, tuple as make_tuple, zip as pair
import itertools
import itertools as it
from itertools import chain, count as counter, cycle, dropwhile, filterfalse, repeat, takewhile
import numpy as np
import operator

LIMIT = 5
";
    for expr in [
        "tuple(zip(a, b))[:0]",
        "make_list(pair(*rows, strict=False))[:+5]",
        "bi.tuple(map(pow, a, b, strict=False))[:9223372036854775807]",
        "list(map(operator.add, a, b))[:5]",
        "list(map(np.sqrt, a))[:5]",
        "list(filter(pred, a))[:len(a)]",
        "tuple(enumerate(a, start=1))[:min(5, len(a))]",
        "list(x * 2 for x in a if pred(x))[:max(0, len(a))]",
        "make_tuple((x for row in rows for x in row))[:len(a) // 2]",
        "list(itertools.chain(a, b))[:len(a) % 5]",
        "list(chain.from_iterable(rows))[:LIMIT]",
        "list(it.count())[:bound]",
        "tuple(counter(1, 2))[:5]",
        "list(repeat(7))[:5]",
        "list(it.repeat(7, times=100))[:5]",
        "list(cycle(a))[:5]",
        "list(filterfalse(pred, a))[:5]",
        "list(takewhile(pred, a))[:5]",
        "list(dropwhile(pred, a))[:5]",
    ] {
        let src =
            format!("{preamble}def f(a, b, rows, pred):\n    bound = size(a)\n    return {expr}\n");
        assert_eq!(marked(rule, &src), [expr], "{src}");
    }

    for loop_expr in [
        "[list(zip(a, b))[:i] for i in range(5)]",
        "[list(zip(a, b))[:j] for j in range(1, len(a))]",
    ] {
        let src = format!("def f(a, b): return {loop_expr}\n");
        assert_eq!(marked(rule, &src).len(), 1, "{src}");
    }

    // Sharing Expr::Subscript dispatch with dict-str-any must emit both when selected together
    // and keep each working when the other is disabled.
    let shared = "\
def combine(cfg: dict[str, Any], names, scores):
    return list(zip(names, scores))[:5]
";
    let both = RuleSet::from_selectors(
        &[
            "python/dict-str-any".to_string(),
            "python/list-slice-on-iterator".to_string(),
        ],
        &[],
    )
    .unwrap();
    let both_res = xpx::check_source(shared, Path::new("example.py"), &both);
    let both_hits: Vec<(&str, &str)> = both_res
        .diagnostics
        .iter()
        .map(|d| {
            (
                d.rule.id,
                &shared[usize::from(d.range.start())..usize::from(d.range.end())],
            )
        })
        .collect();
    assert_eq!(
        both_hits,
        [
            ("python/dict-str-any", "dict[str, Any]"),
            (
                "python/list-slice-on-iterator",
                "list(zip(names, scores))[:5]"
            ),
        ]
    );
    assert_eq!(
        marked("list-slice-on-iterator", shared),
        ["list(zip(names, scores))[:5]"]
    );
    assert_eq!(marked("dict-str-any", shared), ["dict[str, Any]"]);

    // Class method does not see class attribute shadowing builtin `list`.
    let method_ok = "\
class C:
    list = object
    def sample(self, a, b):
        return list(zip(a, b))[:5]
";
    assert_eq!(marked(rule, method_ok), ["list(zip(a, b))[:5]"]);
}

#[test]
fn list_slice_on_iterator_rejects_unsafe_slices_and_non_matching_iterators() {
    let rule = "list-slice-on-iterator";
    for src in [
        // Slice shape & bound controls.
        "def f(a, b): return list(zip(a, b))[:5:1]\n",
        "def f(a, b): return list(zip(a, b))[:5:2]\n",
        "def f(a, b): return list(zip(a, b))[0:5]\n",
        "def f(a, b): return list(zip(a, b))[1:5]\n",
        "def f(a, b): return list(zip(a, b))[:]\n",
        "def f(a, b): return list(zip(a, b))[:None]\n",
        "def f(a, b): return list(zip(a, b))[0]\n",
        "def f(a, b): return list(zip(a, b))[:9223372036854775808]\n",
        "def f(a, b): return list(zip(a, b))[:5.0]\n",
        "def f(a, b): return list(zip(a, b))[:True]\n",
        "def f(a, b, n: int): return list(zip(a, b))[:n]\n",
        "def f(a, b): return list(zip(a, b))[:len(a) - 1]\n",
        "def f(a, b): return list(zip(a, b))[:len(a) + 1]\n",
        "def f(a, b, n): return list(zip(a, b))[:min(n, 5)]\n",
        "def f(a, b, n): return list(zip(a, b))[:max(0, n)]\n",
        "def f(a, b): return list(zip(a, b))[:len(a) // 0]\n",
        "def f(a, b): return list(zip(a, b))[:len(a) // -2]\n",
        "def f(a, b):\n    n = 5\n    n = -1\n    return list(zip(a, b))[:n]\n",
        "def f(a, b, flag):\n    if flag:\n        n = 2\n    else:\n        n = len(b)\n    return list(zip(a, b))[:n]\n",
        "def f(a, b):\n    n = 5\n    n += -10\n    return list(zip(a, b))[:n]\n",
        "n = 5\ndef patch(x):\n    global n\n    n = x\ndef f(a, b): return list(zip(a, b))[:n]\n",
        "def f(a, b):\n    for k in range(-5, 5):\n        list(zip(a, b))[:k]\n",
        "def f(a, b):\n    for k in range(5):\n        list(zip(a, b))[:k]\n        k = -1\n",
        "def f(a, b): list(zip(a, b))[:5] = []\n",
        "def f(a, b): del list(zip(a, b))[:5]\n",
        // Direct and wrapped strict zip/map and unsupported kwargs.
        "def f(a, b, flag): return list(zip(a, b, strict=flag))[:5]\n",
        "def f(a, b, kw): return list(zip(a, b, **kw))[:5]\n",
        "def f(fn, a, b): return list(map(fn, a, b, strict=True))[:5]\n",
        "def f(fn, a, b, flag): return list(map(fn, a, b, strict=flag))[:5]\n",
        "def f(fn, a, b, kw): return list(map(fn, a, b, **kw))[:5]\n",
        "def f(): return list(enumerate(zip([1, 2], [3], strict=True)))[:1]\n",
        "def f(fn, a, b, flag): return list(map(fn, zip(a, b, strict=flag)))[:5]\n",
        "def f(a, b, kw): return list(enumerate(zip(a, b, **kw)))[:1]\n",
        // Direct and wrapped async clauses and visible mutations/callbacks.
        "def f(xs, buf): return list(transform(x, out=buf) for x in xs)[:1]\n",
        "import numpy as np\ndef f(xs, buf): return list(np.add(buf, x, out=buf) for x in xs)[:1]\n",
        "import numpy as np\ndef f(xs, buf): return list(np.add(buf, x, buf) for x in xs)[:1]\n",
        "from numpy import add as plus\ndef f(xs, bufs): return list(map(plus, bufs, xs, bufs))[:1]\n",
        "import numpy as np\ndef f(xs, bufs):\n    op = np.multiply\n    return list(map(op, bufs, xs, bufs))[:1]\n",
        "from numpy import sqrt as root\ndef f(xs, buf): return list(root(x, buf) for x in xs)[:1]\n",
        "async def f(xs): return list(x async for x in xs)[:5]\n",
        "async def f(xs): return list(enumerate(x async for x in xs))[:1]\n",
        "async def f(xs, g): return list((await g(x)) for x in xs)[:5]\n",
        "def f(xs): return list((last := x) for x in xs)[:5]\n",
        "def f(xs, g): return list(x for x in xs if (y := g(x)))[:5]\n",
        "def f(xs, out): return list(out.append(x) for x in xs)[:5]\n",
        "def f(out): return list(enumerate(out.append(i) for i in range(3)))[:1]\n",
        "def f(out): return list(map(out.append, range(3)))[:len(out)]\n",
        "def f(xs, seen): return list(x for x in xs if not seen.add(x))[:5]\n",
        "def f(xs, seen): return list(map(seen.add, xs))[:5]\n",
        "def f(pairs, obj): return list(setattr(obj, k, v) for k, v in pairs)[:5]\n",
        "def f(objs, names, vals): return list(map(setattr, objs, names, vals))[:5]\n",
        "def f(xs, obj): return list(obj.x for obj.x in xs)[:5]\n",
        "def f(xs, arr): return list(arr[0] for arr[0] in xs)[:5]\n",
        // Non-fresh, materialized, bare streams, generic methods, arbitrary/unsupported calls.
        "def f(a, b):\n    it = zip(a, b)\n    return list(it)[:5]\n",
        "def f(xs): return list([x for x in xs])[:5]\n",
        "def f(): return list([1, 2, 3, 4, 5, 6])[:5]\n",
        "def f(d): return list(d.keys())[:5], list(d.items())[:5], list(d.values())[:5]\n",
        "def f(xs): return list(iter(xs))[:5], list(reversed(xs))[:5], list(range(10))[:5]\n",
        "def f(stream): return list(stream)[:5], list(custom_iter())[:5], zip(stream, stream)[:5]\n",
        "import itertools\ndef f(xs): return list(itertools.islice(xs, 10))[:5]\n",
        "def f(obj): return list(count())[:5], list(obj.count())[:5]\n",
        "from other import count\ndef f(): return list(count())[:5]\n",
        "from . import itertools\ndef f(): return list(itertools.count())[:5]\n",
        // Shadowing, wildcard imports, PEP 695 type params, rebound aliases, class-scope collisions.
        "from compat import *\ndef f(a, b): return list(zip(a, b))[:5]\n",
        "def f(list, a, b): return list(zip(a, b))[:5]\n",
        "def f(zip, a, b): return list(zip(a, b))[:5]\n",
        "def f(len, a, b): return list(zip(a, b))[:len(a)]\n",
        "def f(a, b): return list(zip(a, b))[:5]\ndef patch(x):\n    global list\n    list = x\n",
        "def f(a, b): return list(zip(a, b))[:5]\ndef patch(x):\n    global zip\n    zip = x\n",
        "from builtins import list as L\ndef patch(x):\n    global L\n    L = x\ndef f(a, b): return L(zip(a, b))[:5]\n",
        "import itertools\ndef patch(x):\n    global itertools\n    itertools = x\ndef f(): return list(itertools.count())[:5]\n",
        "def f[list](a, b): return list(zip(a, b))[:5]\n",
        "def f[zip](a, b): return list(zip(a, b))[:5]\n",
        "import itertools\nclass Box[itertools]:\n    def m(self): return list(itertools.count())[:5]\n",
        "import itertools as __it\nclass C:\n    def m(self): return list(__it.count())[:5]\n",
        "if flag:\n    import itertools\ndef f(): return list(itertools.count())[:5]\n",
        "class C:\n    list = object\n    xs = list(zip(a, b))[:5]\n",
        "class C:\n    xs = list(zip(a, b))[:5]\n    list = object\n",
        // Self-referential / recursive code must not stack overflow.
        "def f():\n    return f()\ndef g(x):\n    x = x.copy()\n    n = n\n    return list(zip(x, x))[:n]\n",
        "def h(x, y):\n    a = b\n    b = a\n    return list(zip(x, y))[:a]\n",
    ] {
        assert!(marked(rule, src).is_empty(), "unexpected hit:\n{src}");
    }
}

#[test]
fn any_eq_to_in_positives() {
    let rule = "any-eq-to-in";
    let expected_msg = "For stable values with ordinary equality, replace this equality generator with a membership test. Membership evaluates the needle once; keep the generator for observable descriptor reads or special comparison semantics.";

    let spec_case = "def known(name: str):\n    return any(item == name for item in (\"cat\", \"dog\", \"fox\"))\n";
    let res = xpx::check_source(spec_case, Path::new("example.py"), &rules(rule));
    assert!(res.syntax_error.is_none());
    assert_eq!(res.diagnostics.len(), 1);
    let diag = &res.diagnostics[0];
    assert_eq!(
        &spec_case[usize::from(diag.range.start())..usize::from(diag.range.end())],
        "any(item == name for item in (\"cat\", \"dog\", \"fox\"))"
    );
    assert_eq!(diag.message, expected_msg);
    assert!(diag.fix.is_none());

    // Shared function covering expression, operand-order, sequence, attribute, and proven-int range variants.
    let shared = "\
def check_variants(name, val, obj, raw, get_n, n: int):
    k = -5
    m = int(raw)
    p: int = get_n()
    return (
        any(name == item for item in ('cat', 'dog')),
        any(item == name for item in ['cat', 'dog']),
        any(item == name for item in ('cat',)),
        any(item == val for item in (-1, 0, +1)),
        any(item == val for item in ('a', 1)),
        any(item == obj.a.b for item in ('x', 'y')),
        any(obj.a == item for item in [1, 2]),
        any(item == 'cat' for item in ('cat', 'dog')),
        any(-1 == item for item in (-1, 0, 1)),
        any(i == 9999 for i in range(10000)),
        any(-1 == i for i in range(-5, 5, 2)),
        any(i == n for i in range(100)),
        any(i == k for i in range(10)),
        any(i == m for i in range(10)),
        any(i == p for i in range(10)),
    )
";
    assert_eq!(marked(rule, shared).len(), 15);

    // Independent scopes where imports, annotations, closures, or class scoping matter.
    for src in [
        "def f(n: int, /): return any(i == n for i in range(10))\n",
        "def f(*, n: int): return any(i == n for i in range(10))\n",
        "from __future__ import annotations\ndef f(n: int = 0):\n    return any(i == n for i in range(1, 10))\n",
        "import builtins\ndef f(n: builtins.int):\n    return builtins.any(i == n for i in builtins.range(10))\n",
        "import builtins as b\ndef f(name):\n    return b.any(x == name for x in ('a', 'b'))\n",
        "from builtins import any, int as Int, range as rng\ndef f(n: Int):\n    return any(i == n for i in rng(10))\n",
        "from builtins import any as any_fn\ndef f(name):\n    return any_fn(x == name for x in ('a', 'b'))\n",
        "N = 5\ndef f():\n    return any(i == N for i in range(10))\n",
        "def outer():\n    n = 5\n    def inner():\n        return any(i == n for i in range(10))\n    return inner\n",
        "class C:\n    any = object()\n    def m(self, name):\n        return any(x == name for x in ('a', 'b'))\n",
        "class C:\n    found = any(x == 'a' for x in ('a', 'b'))\n",
    ] {
        assert_eq!(marked(rule, src).len(), 1, "expected 1 hit:\n{src}");
    }
}

#[test]
fn any_eq_to_in_negatives() {
    let rule = "any-eq-to-in";
    // Shared function covering expression, needle, comparison, iterable, and range-argument controls.
    let shared = "\
def check_controls(name, arr, g, a, b, xs, obj, u, bounds):
    return (
        any(x == x for x in ('a', 'b')),
        any(x.attr == x for x in ('a', 'b')),
        any(x == arr[0] for x in ('a', 'b')),
        any(x == arr[0].attr for x in ('a', 'b')),
        any(x == g().attr for x in ('a', 'b')),
        any(x == a + b for x in (1, 2)),
        any(x == (y := name) for x in ('a', 'b')),
        any(x == True for x in (1, 2)),
        any(x == 1.0 for x in (1, 2)),
        any(x == None for x in ('a', 'b')),
        any(x == b'a' for x in ('a', 'b')),
        any(x == f'{a}' for x in ('a', 'b')),
        any(x != name for x in ('a', 'b')),
        any(x is name for x in ('a', 'b')),
        any(x == name == 'a' for x in ('a', 'b')),
        any(x == name for x in ('a',) for y in ('b',)),
        any(p == name for p, q in (('a', 1),)),
        any([x == name for x in ('a', 'b')]),
        any(x == name for x in ()),
        any(x == name for x in []),
        any(x == name for x in {'a', 'b'}),
        any(x == name for x in {'a': 1}),
        any(x == name for x in (*xs, 'a')),
        any(x == name for x in (1.0, 2.0)),
        any(x == name for x in (True, False)),
        any(x == name for x in (None, 'a')),
        any(x == name for x in b'abc'),
        any(i == u for i in range(10)),
        any(i == obj.n for i in range(10)),
        any(i == '5' for i in range(10)),
        any(i == 5 for i in range()),
        any(i == 5 for i in range(1, 2, 3, 4)),
        any(i == 5 for i in range(*bounds)),
        any(i == 5 for i in range(stop=10)),
    )
";
    assert!(marked(rule, shared).is_empty(), "unexpected hit in shared");

    // Independent scopes for mangling, availability, shadowing, aliasing, and recursion controls.
    for src in [
        // Class name mangling and implicit class locals.
        "class C:\n    def f(self, _C__x):\n        return any(__x == _C__x for __x in (1, 2))\n",
        "__module__ = 'a'\nclass C:\n    found = any(x == __module__ for x in ('a', 'b'))\n",
        "name = 'other'\nclass C:\n    name = 'cat'\n    found = any(x == name for x in ('cat', 'dog'))\n",
        "class C:\n    obj = object()\n    found = any(x == obj.attr for x in ('a', 'b'))\n",
        // Possibly unbound needle when range(limit) is empty.
        "def f(limit):\n    if limit:\n        n = 1\n    return any(i == n for i in range(limit))\n",
        "def f(limit):\n    for n in range(limit):\n        pass\n    return any(i == n for i in range(limit))\n",
        "if flag:\n    n = 1\ndef f(limit):\n    return any(i == n for i in range(limit))\n",
        "def outer(limit):\n    def inner():\n        return any(i == n for i in range(limit))\n    res = inner()\n    n = 1\n    return res\n",
        // Async generator, shadowed/rebound/PEP-695/star-import/conditional/mangled builtins.
        "async def f(name):\n    return any(x == name async for x in ('a', 'b'))\n",
        "def f(any, name):\n    return any(x == name for x in ('a', 'b'))\n",
        "def any(it):\n    return False\ndef f(name):\n    return any(x == name for x in ('a', 'b'))\n",
        "from compat import *\ndef f(name):\n    return any(x == name for x in ('a', 'b'))\n",
        "def f(name):\n    return any(x == name for x in ('a', 'b'))\ndef patch(x):\n    global any\n    any = x\n",
        "def f[any](name):\n    return any(x == name for x in ('a', 'b'))\n",
        "class Box[any]:\n    def m(self, name):\n        return any(x == name for x in ('a', 'b'))\n",
        "from builtins import any as a\ndef patch(x):\n    global a\n    a = x\ndef f(name):\n    return a(x == name for x in ('a', 'b'))\n",
        "if flag:\n    from builtins import any as a\ndef f(name):\n    return a(x == name for x in ('a', 'b'))\n",
        "import builtins as __b\nclass C:\n    def m(self, name):\n        return __b.any(x == name for x in ('a', 'b'))\n",
        "def f(name):\n    res = any(x == name for x in ('a', 'b'))\n    from builtins import any\n    return res\n",
        "def f(range):\n    return any(i == 5 for i in range(10))\n",
        "def f[range]():\n    return any(i == 5 for i in range(10))\n",
        // Invalid/ambiguous integer provenance for range.
        "n = 2 ** -1\nany(i == n for i in range(10))\n",
        "n: int = 2 ** -1\nany(i == n for i in range(10))\n",
        "def f(n: int = 1 / 2): return any(i == n for i in range(10))\n",
        "n = int(raw, unknown=True)\nany(i == n for i in range(10))\n",
        "def f(int, raw):\n    n = int(raw)\n    return any(i == n for i in range(10))\n",
        "def f(n: float):\n    return any(i == n for i in range(10))\n",
        "def f(n: int | None):\n    return any(i == n for i in range(10))\n",
        "def f(n: int = None):\n    return any(i == n for i in range(10))\n",
        "def f(*n: int):\n    return any(i == n for i in range(10))\n",
        "def f(**n: int):\n    return any(i == n for i in range(10))\n",
        "def f(n: int[str]):\n    return any(i == n for i in range(10))\n",
        "def f(n: int, other):\n    n = other\n    return any(i == n for i in range(10))\n",
        "def f(n: int):\n    del n\n    return any(i == n for i in range(10))\n",
        "def f():\n    n = 1\n    n += 0.5\n    return any(i == n for i in range(10))\n",
        "n = 5\ndef f(ready):\n    for _ in range(2):\n        if ready:\n            any(i == n for i in range(10))\n        n = 'str'\n",
        "def outer():\n    n = 5\n    def mutate():\n        nonlocal n\n        n = 'str'\n    return any(i == n for i in range(10))\n",
        "class C:\n    int = float\n    def f(self, n: int):\n        return any(i == n for i in range(10))\n",
        "def f[int](n: int):\n    return any(i == n for i in range(10))\n",
        // Self-referential / recursive code must not stack overflow.
        "def f():\n    return f()\ndef g(x):\n    x = x.copy()\n    return any(i == x for i in range(10))\n",
    ] {
        assert!(marked(rule, src).is_empty(), "unexpected hit:\n{src}");
    }
}

#[test]
fn list_wrapped_dict_view_positives() {
    let rule = "list-wrapped-dict-view";
    let expected_msg = "This membership test copies all keys into a list. For a hashable key and ordinary dict membership semantics, test the mapping directly.";

    let spec_case = "\
from collections import Counter
def unseen(key, data):
    counts = Counter(data)
    return key not in list(counts.keys())
";
    let res = xpx::check_source(spec_case, Path::new("example.py"), &rules(rule));
    assert!(res.syntax_error.is_none());
    assert_eq!(res.diagnostics.len(), 1);
    let diag = &res.diagnostics[0];
    assert_eq!(
        &spec_case[usize::from(diag.range.start())..usize::from(diag.range.end())],
        "list(counts.keys())"
    );
    assert_eq!(diag.message, expected_msg);
    assert_eq!(diag.severity, xpx::registry::Severity::Info);
    assert!(diag.fix.is_none());

    for (src, expected) in [
        (
            "from collections import Counter\ncounter = Counter(xs)\nassert DEFAULT_VALUE not in list(counter.keys())\n",
            "list(counter.keys())",
        ),
        (
            "def f(k, o): return k in list(o.data.keys())\n",
            "list(o.data.keys())",
        ),
        (
            "def f(xs, d): return [k for k in xs if k not in list(d.keys())]\n",
            "list(d.keys())",
        ),
        (
            "from builtins import list\ndef f(k, d): return k in list(d.keys())\n",
            "list(d.keys())",
        ),
        (
            "from builtins import list as L\ndef f(k, d): return k in L(d.keys())\n",
            "L(d.keys())",
        ),
        (
            "import builtins\ndef f(k, d): return k in builtins.list(d.keys())\n",
            "builtins.list(d.keys())",
        ),
        (
            "import builtins as bi\ndef f(k, d): return k in bi.list(d.keys())\n",
            "bi.list(d.keys())",
        ),
        (
            "class C:\n    list = tuple\n    def f(self, k, d): return k in list(d.keys())\n",
            "list(d.keys())",
        ),
        (
            "class Outer:\n    def __contains__(self, k): return False\n    class Plain(dict): pass\nd = Outer.Plain()\nassert k in list(d.keys())\n",
            "list(d.keys())",
        ),
        (
            "class PlainDict(dict):\n    pass\ndef f(k):\n    d = PlainDict()\n    return k in list(d.keys())\n",
            "list(d.keys())",
        ),
        (
            "def f(a, b, s: str, d): return (a, b) in list(d.keys()) or s[:2] in list(d.keys())\n",
            "list(d.keys())",
        ),
        (
            "from __future__ import annotations\ndef f(k: str, d: dict[str, int]) -> bool:\n    return k in list(d.keys())\n",
            "list(d.keys())",
        ),
    ] {
        let hits = marked(rule, src);
        assert!(
            !hits.is_empty() && hits.iter().all(|h| *h == expected),
            "unexpected hits for:\n{src}"
        );
    }
}

#[test]
fn list_wrapped_dict_view_negatives() {
    let rule = "list-wrapped-dict-view";
    let overrides = "\
class Fold(dict):
    def __contains__(self, key):
        return super().__contains__(key.lower())
    def has(self, key):
        return key in list(self.keys())

class Outer:
    class Inner(dict):
        def __contains__(self, key):
            return False

class Mid(Fold):
    pass

class Grand(Mid):
    pass

class Reg:
    @classmethod
    def keys(cls):
        return ['a']

def override_controls(key, annotated: Fold, maybe: Fold | dict[str, int]):
    chained = other = Fold(a=1)
    grand = Grand(a=1)
    Alias = Fold
    aliased = Alias(a=1)
    nested = Outer.Inner(a=1)
    Maybe = Fold
    if key:
        Maybe = dict
    return (
        key in list(Maybe(a=1).keys()),
        key in list(aliased.keys()),
        key in list(nested.keys()),
        key in list(chained.keys()),
        key in list(grand.keys()),
        key in list(Fold(a=1).keys()),
        key in list(annotated.keys()),
        key in list(maybe.keys()),
        key in list(Reg.keys()),
    )
";
    let unhashable_probes = "\
from __future__ import annotations
from collections import Counter

def unhashable_controls(
    d,
    xs,
    flag,
    typed: list[int] | None,
    nested: tuple[int, list[str]],
    default_list=[],
    **kwargs,
):
    seq = [1, 2]
    mapping = {'a': 1}
    branch = [1] if flag else 'a'
    return (
        [1, 2][:1] in list(d.keys()),
        seq[:1] in list(d.keys()),
        {}.copy() in list(d.keys()),
        mapping.copy() in list(d.keys()),
        [x for x in xs] in list(d.keys()),
        {'a': 1} in list(d.keys()),
        {1, 2} in list(d.keys()),
        list(xs) in list(d.keys()),
        bytearray(b'a') in list(d.keys()),
        Counter(xs) in list(d.keys()),
        ([1], 'a') in list(d.keys()),
        tuple([[]]) in list(d.keys()),
        ([1] if flag else 'a') in list(d.keys()),
        (p := [1]) in list(d.keys()),
        ([1] + [2]) in list(d.keys()),
        seq in list(d.keys()),
        branch in list(d.keys()),
        typed in list(d.keys()),
        nested in list(d.keys()),
        default_list in list(d.keys()),
        kwargs in list(d.keys()),
    )
";
    for src in [
        overrides,
        unhashable_probes,
        "def f(k, mapping, cond):\n    if cond: mapping = {}\n    return k in list(mapping.keys())\n",
        "def f(k, d): return k in list(d.values()) or k in tuple(d.keys()) or k in d.keys()\n",
        "def f(k, d): return k == list(d.keys()) or list(d.keys()) in k or k in list(d.keys()) == True\n",
        "def f(k, d): return k in list(d.keys(1)) or k in list(*d.keys()) or k in list(iterable=d.keys())\n",
        "def f(k, d):\n    snap = list(d.keys())\n    return k in snap\n",
        "def f(k, d, list): return k in list(d.keys())\n",
        "def f(k, d):\n    r = k in list(d.keys())\n    list = tuple\n    return r\n",
        "class C:\n    list = tuple\n    flag = k in list(d.keys())\n",
        "from compat import *\ndef f(k, d): return k in list(d.keys())\n",
        "def patch():\n    global list\n    list = tuple\ndef f(k, d): return k in list(d.keys())\n",
        "from builtins import list as L\nfrom compat import *\ndef f(k, d): return k in L(d.keys())\n",
        "from builtins import list as L\ndef patch():\n    global L\n    L = tuple\ndef f(k, d): return k in L(d.keys())\n",
        "def f[list](k, d): return k in list(d.keys())\n",
        "from builtins import list as L\ndef f[L](k, d): return k in L(d.keys())\n",
        "from builtins import list as __L\nclass C:\n    def f(self, k, d): return k in __L(d.keys())\n",
        "if flag:\n    from builtins import list as set\ndef f(k, d): return k in set(d.keys())\n",
    ] {
        assert!(marked(rule, src).is_empty(), "unexpected hit:\n{src}");
    }

    // Cyclic bases must terminate.
    assert_eq!(
        marked(
            rule,
            "class A(B):\n    pass\nclass B(A):\n    pass\ndef f(k):\n    return k in list(A().keys())\n",
        ),
        ["list(A().keys())"]
    );
}

#[test]
fn annotations_name_in_body_flags_class_and_module_reads() {
    let rule = "annotations-name-in-body";
    let source = "\
import builtins as b
from builtins import globals as g, locals as loc, vars as v

class Point:
    x: int
    y: int
    __slots__ = tuple(__annotations__)
    comp = tuple(k for k in __annotations__)
    __annotations__['z'] = str

class NestedAnnotated:
    if flag:
        x: int
    seen = locals().get('__annotations__', {})
    from_vars = vars().get('__annotations__')
    from_alias = loc().get('__annotations__')
    from_mod = b.vars().get('__annotations__', {})

    def method(self, default=__annotations__):
        return default

class BareAnnotationOnly:
    __annotations__: dict
    keys = list(__annotations__)

class LateAndSelfBinding:
    x: int
    first = list(__annotations__)
    __annotations__ = dict(__annotations__)

class AugAssignDoesNotBind:
    x: int
    __annotations__ |= {'y': int}
    keys = list(__annotations__)

class ModuleBindingDoesNotExemptClass:
    pass

__annotations__ = {'m': int}

class InnerStillBreaks:
    x: int
    __slots__ = tuple(__annotations__)
";
    assert_eq!(
        marked(rule, source),
        [
            "__annotations__",
            "__annotations__",
            "__annotations__",
            "locals().get('__annotations__', {})",
            "vars().get('__annotations__')",
            "loc().get('__annotations__')",
            "b.vars().get('__annotations__', {})",
            "__annotations__",
            "__annotations__",
            "__annotations__",
            "__annotations__",
            "__annotations__",
            "__annotations__",
        ]
    );
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.diagnostics.iter().all(|d| {
        d.severity == xpx::registry::Severity::Error
            && d.fix.is_none()
            && d.message
                .contains("Python 3.14 does not create __annotations__")
    }));

    let module_source = "\
from builtins import globals as g

if flag:
    limit: int = 1

A = tuple(__annotations__)
B = locals().get('__annotations__')
C = vars().get('__annotations__', {})
D = globals().get('__annotations__', {})
E = g().get('__annotations__')
";
    assert_eq!(
        marked(rule, module_source),
        [
            "__annotations__",
            "locals().get('__annotations__')",
            "vars().get('__annotations__', {})",
            "globals().get('__annotations__', {})",
            "g().get('__annotations__')",
        ]
    );
}

#[test]
fn annotations_name_in_body_respects_exemptions_and_guards() {
    let rule = "annotations-name-in-body";
    let quiet_cases = [
        // Future import preserves 3.13 behavior.
        "from __future__ import annotations\nclass C:\n    x: int\n    __slots__ = tuple(__annotations__)\n",
        "from __future__ import annotations\nx: int\nEXPORTED = tuple(__annotations__)\n",
        // Explicit __annotations__ bindings and descriptors in the same scope.
        "class C:\n    x: int\n    __annotations__ = {'x': int}\n    __slots__ = tuple(__annotations__)\n",
        "class C:\n    x: int\n    __annotations__: dict = {}\n    seen = locals().get('__annotations__')\n",
        "class C:\n    x: int\n    __annotations__ = Descriptor()\n    seen = locals().get('__annotations__')\n",
        "class C:\n    x: int\n    @property\n    def __annotations__(self): return {'x': int}\n    seen = locals().get('__annotations__')\n",
        "class C:\n    x: int\n    seen = (__annotations__ := {}) and list(__annotations__)\n",
        "x: int\n__annotations__ = {'x': int}\nEXPORTED = tuple(__annotations__)\n",
        // Post-body attribute access, functions, lambdas, and comprehension bodies.
        "class C:\n    x: int\nNAMES = tuple(C.__annotations__)\n",
        "def f():\n    x: int = 1\n    return locals().get('__annotations__'), vars().get('__annotations__')\n",
        "class C:\n    x: int\n    fn = lambda: locals().get('__annotations__')\n    comp = [locals().get('__annotations__') for _ in (1,)]\n",
        // No annotated simple names in the same scope.
        "class C:\n    __slots__ = tuple(__annotations__)\n    seen = locals().get('__annotations__')\n",
        "class C:\n    (x): int\n    obj.x: int\n    def f(self):\n        y: int = 1\n    seen = locals().get('__annotations__')\n",
        "class Inner:\n    x: int\nEXPORTED = tuple(__annotations__)\n",
        // globals() in class body, vars(arg), wrong key, or shadowed builtins.
        "class C:\n    x: int\n    a = globals().get('__annotations__')\n    b = vars(object).get('__annotations__')\n    c = locals().get('other')\n",
        "def locals(): return {}\nclass C:\n    x: int\n    seen = locals().get('__annotations__')\n",
        "class C:\n    x: int\n    locals = dict\n    seen = locals().get('__annotations__')\n",
        // sys.version_info guards (if, else, elif, alias, module flag, ternary, boolop, match, enclosing if).
        "import sys\nclass C:\n    x: int\n    if sys.version_info < (3, 14):\n        __slots__ = tuple(__annotations__)\n",
        "import sys\nclass C:\n    x: int\n    if sys.version_info >= (3, 14):\n        __slots__ = ('x',)\n    else:\n        __slots__ = tuple(__annotations__)\n",
        "from sys import version_info as vi\nclass C:\n    x: int\n    if flag:\n        pass\n    elif vi[:2] < (3, 14):\n        __slots__ = tuple(__annotations__)\n",
        "import sys\nPY314 = sys.version_info >= (3, 14)\nclass C:\n    x: int\n    if not PY314:\n        __slots__ = tuple(__annotations__)\n",
        "import sys\nclass C:\n    x: int\n    __slots__ = tuple(__annotations__) if sys.version_info < (3, 14) else ('x',)\n    other = sys.version_info < (3, 14) and locals().get('__annotations__')\n",
        "import sys\nclass C:\n    x: int\n    match sys.version_info[:2]:\n        case (3, 13):\n            __slots__ = tuple(__annotations__)\n",
        "import sys\nclass C:\n    x: int\n    match sys.platform:\n        case _ if sys.version_info < (3, 14):\n            __slots__ = tuple(__annotations__)\n        case _:\n            __slots__ = ('x',)\n",
        "import sys\nclass C:\n    x: int\n    while sys.version_info < (3, 14):\n        __slots__ = tuple(__annotations__)\n        break\n    else:\n        __slots__ = ('x',)\n",
        "import sys\nclass C:\n    x: int\n    while sys.version_info >= (3, 14):\n        __slots__ = ('x',)\n        break\n    else:\n        __slots__ = tuple(__annotations__)\n",
        "import sys\nif sys.version_info < (3, 14):\n    class C:\n        x: int\n        __slots__ = tuple(__annotations__)\n",
        // Deferred PEP 695 type alias values and type-parameter bounds do not run eagerly in the body.
        "x: int\ntype T = __annotations__['x']\n__annotations__ = {'x': int}\n",
        "x: int\ntype T = locals().get('__annotations__', {}).get('x', str)\n",
        "class C:\n    x: int\n    type T = tuple(__annotations__)\n    type U = vars().get('__annotations__', {})\n    def f[V: __annotations__](self, v: V) -> V: return v\n",
    ];
    for src in quiet_cases {
        assert!(marked(rule, src).is_empty(), "unexpected hit:\n{src}");
    }

    // Stub files (.pyi) stay quiet.
    let stub = xpx::check_source(
        "class C:\n    x: int\n    __slots__ = tuple(__annotations__)\n",
        Path::new("example.pyi"),
        &rules(rule),
    );
    assert!(stub.diagnostics.is_empty(), "stub file should stay quiet");

    // Unguarded branches/cases and eager defaults next to deferred aliases still report.
    let unguarded = "\
import sys
class C:
    x: int
    if flag:
        __slots__ = tuple(__annotations__)
    elif sys.version_info < (3, 14):
        pass
    match sys.platform:
        case 'linux' if sys.version_info < (3, 14):
            guarded = tuple(__annotations__)
        case _:
            sibling = locals().get('__annotations__')
    type Lazy = __annotations__['x']
    def eager(self, default=__annotations__):
        return default
    eager_body = vars().get('__annotations__')
";
    assert_eq!(
        marked(rule, unguarded),
        [
            "__annotations__",
            "locals().get('__annotations__')",
            "__annotations__",
            "vars().get('__annotations__')",
        ]
    );
}

#[test]
fn strptime_format_flag_detects_flagged_directives() {
    let rule = "strptime-format-flag";
    let positives = "\
import datetime
import datetime as dt
import time
import time as t
from datetime import date, datetime as DT, time as dtime
from time import strptime, strptime as parse_time

def parse_all(text: str):
    datetime.datetime.strptime(text, \"%-m/%-d/%Y\")
    dt.date.strptime(text, \"%#d %B %Y\")
    dt.time.strptime(text, \"%-H:%M\")
    DT.strptime(text, \"%_m-%02d-%4Y\")
    date.strptime(text, \"%%%-d %Y\")
    dtime.strptime(text, \"%0H:%-2M\")
    time.strptime(text, \"%--d %Y\")
    t.strptime(text, \"%0-d %Y\")
    strptime(text, \"%#-d %Y\")
    parse_time(text, r\"%-d \" \"%Y\")
    DT.strptime(text, \"%^b %-d %Y\")
    DT.strptime(text, \"%-Od %Y\")
    DT.strptime(text, \"日付 %-d %Y\")
    DT.strptime(text, \"%é%-d %Y\")
";
    let res = xpx::check_source(positives, Path::new("example.py"), &rules(rule));
    assert!(res.syntax_error.is_none());
    let spans: Vec<&str> = res
        .diagnostics
        .iter()
        .map(|d| &positives[usize::from(d.range.start())..usize::from(d.range.end())])
        .collect();
    assert_eq!(
        spans,
        [
            "\"%-m/%-d/%Y\"",
            "\"%#d %B %Y\"",
            "\"%-H:%M\"",
            "\"%_m-%02d-%4Y\"",
            "\"%%%-d %Y\"",
            "\"%0H:%-2M\"",
            "\"%--d %Y\"",
            "\"%0-d %Y\"",
            "\"%#-d %Y\"",
            "r\"%-d \" \"%Y\"",
            "\"%^b %-d %Y\"",
            "\"%-Od %Y\"",
            "\"日付 %-d %Y\"",
            "\"%é%-d %Y\"",
        ]
    );
    assert!(
        res.diagnostics
            .iter()
            .all(|d| d.fix.is_none() && d.severity == xpx::registry::Severity::Error)
    );
}

#[test]
fn strptime_format_flag_tailors_messages_by_directive() {
    let rule = "strptime-format-flag";
    let msg_cases = [
        (
            "\"%-m/%-d/%Y\"",
            "such as %-m.",
            "Write %m, which already reads a number without a leading zero.",
            None,
        ),
        ("\"%4Y\"", "such as %4Y.", "Write %Y instead.", None),
        ("\"%-b %Y\"", "such as %-b.", "Write %b instead.", None),
        ("\"%-Od %Y\"", "such as %-Od.", "Write %Od instead.", None),
        (
            "\"%3f\"",
            "such as %3f.",
            "Write %f to read 1 to 6 fractional digits",
            None,
        ),
        (
            "\"%3N\"",
            "such as %3N.",
            "use a supported strptime directive.",
            Some("Write %N"),
        ),
        (
            "\"%-h %-d %Y\"",
            "such as %-h.",
            "use a supported strptime directive.",
            Some("Write %h"),
        ),
        (
            "\"%-F\"",
            "such as %-F.",
            "Write %F on Python 3.15+, or %Y-%m-%d for compatibility with earlier Python versions.",
            Some("Write %F instead."),
        ),
        (
            "\"%-D\"",
            "such as %-D.",
            "Write %D on Python 3.15+, or %m/%d/%y for compatibility with earlier Python versions.",
            Some("Write %D instead."),
        ),
        (
            "\"%-n %Y\"",
            "such as %-n.",
            "Write %n on Python 3.15+",
            Some("Write %n instead."),
        ),
        (
            "\"%-t %Y\"",
            "such as %-t.",
            "Write %t on Python 3.15+",
            Some("Write %t instead."),
        ),
    ];
    for (lit, needle_raw, needle_advice, forbidden) in msg_cases {
        let src = format!("from datetime import datetime\ndatetime.strptime(text, {lit})\n");
        let out = xpx::check_source(&src, Path::new("example.py"), &rules(rule));
        assert_eq!(out.diagnostics.len(), 1, "{src}");
        let msg = &out.diagnostics[0].message;
        assert!(
            msg.contains(needle_raw),
            "missing `{needle_raw}` in `{msg}`"
        );
        assert!(
            msg.contains(needle_advice),
            "missing `{needle_advice}` in `{msg}`"
        );
        if let Some(bad) = forbidden {
            assert!(!msg.contains(bad), "unexpected `{bad}` in `{msg}`");
        }
        assert!(out.diagnostics[0].fix.is_none());
    }
}

#[test]
fn strptime_format_flag_ignores_valid_and_guarded_calls() {
    let rule = "strptime-format-flag";
    let valid_and_ignored = "\
import time
from datetime import datetime

def clean(text: str, fmt: str, sep: str, obj):
    datetime.strptime(text, \"%m/%d/%Y\")
    datetime.strptime(text, \"%Y-%m-%d %H:%M:%S\")
    datetime.strptime(text, \"%Od %Y\")
    datetime.strptime(text, \"%%-d %Y\")
    datetime.strptime(text, \"%%%%-d %Y\")
    datetime.strptime(text, \"%Y-%m-%dT%H:%M:%S%:z\")
    datetime.strptime(text, \"%^b %Y\")
    datetime.strptime(text, \"%-^d %Y\")
    datetime.strptime(text, \"%^-d %Y\")
    datetime.strptime(text, \"%2-d %Y\")
    datetime.strptime(text, \"%-\")
    datetime.strptime(text, \"%0\")
    datetime.strptime(text, \"%- %Y\")
    datetime.strptime(text, fmt)
    datetime.strptime(text, f\"%-d {sep}%Y\")
    datetime.strptime(text, b\"%-d %Y\")
    datetime.strptime(*pair)
    datetime.strptime(*args, \"%-d %Y\")
    datetime.strptime(text, format=\"%-d %Y\")
    time.strptime(text)
    datetime.now().strftime(\"%-d %B\")
    obj.strptime(text, \"%-d %Y\")
";
    assert_eq!(marked(rule, valid_and_ignored), [""; 0]);

    for src in [
        "datetime.strptime(text, \"%-d %Y\")\n",
        "from custom import datetime\ndatetime.strptime(text, \"%-d %Y\")\n",
        "from custom import *\nfrom datetime import datetime\ndatetime.strptime(text, \"%-d %Y\")\n",
        "from datetime import datetime\ndef f(datetime, text):\n    return datetime.strptime(text, \"%-d %Y\")\n",
        "from datetime import datetime\ndatetime = Custom\ndatetime.strptime(text, \"%-d %Y\")\n",
        "from datetime import datetime\ndef f(text):\n    x = datetime.strptime(text, \"%-d %Y\")\n    datetime = Custom\n    return x\n",
        "from datetime import datetime\ndef patch():\n    global datetime\n    datetime = Custom\ndef f(text):\n    return datetime.strptime(text, \"%-d %Y\")\n",
        "from datetime import datetime\nclass C:\n    x = datetime.strptime(text, \"%-d %Y\")\n    datetime = Custom\n",
        "from datetime import datetime as __dt\nclass C:\n    def f(self, text):\n        return __dt.strptime(text, \"%-d %Y\")\n",
        "from datetime import datetime\ndef f[datetime](text):\n    return datetime.strptime(text, \"%-d %Y\")\n",
        "if flag:\n    from time import strptime as format\nformat(text, \"%-d %Y\")\n",
        "import pytest\nfrom datetime import datetime\nwith pytest.raises(ValueError):\n    datetime.strptime(text, \"%-d %Y\")\n",
        "from datetime import datetime\nx: datetime.strptime(text, \"%-d %Y\") = None\n",
    ] {
        assert_eq!(marked(rule, src), [""; 0], "unexpected hit:\n{src}");
    }
}

#[test]
fn strptime_day_without_year_flags_d_as_error_and_e_as_warning() {
    use xpx::registry::Severity;

    let rule = "strptime-day-without-year";
    let source = "\
import datetime
import datetime as dt
import time
import time as tm
from datetime import UTC, date, datetime as DT, time as dtime
from time import strptime, strptime as parse_time

def parse(line: str) -> None:
    time.strptime(line, \"%b %d %H:%M:%S\")
    tm.strptime(line, \"%d.%m.\")
    strptime(line, \"%m/%d\")
    parse_time(line, \"%e %m\")
    datetime.datetime.strptime(line, \"%m/%d\").replace(tzinfo=UTC)
    dt.date.strptime(line, \"%d %B\")
    datetime.time.strptime(line, \"%H:%M %d\")
    DT.strptime(line, r\"%m/%d\")
    date.strptime(line, \"%m/\" \"%d\")
    dtime.strptime(line, \"%H:%M %e\")
    DT.strptime(line, \"%e %d\")
";
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.syntax_error.is_none());
    let spans: Vec<&str> = result
        .diagnostics
        .iter()
        .map(|d| &source[usize::from(d.range.start())..usize::from(d.range.end())])
        .collect();
    assert_eq!(
        spans,
        [
            "\"%b %d %H:%M:%S\"",
            "\"%d.%m.\"",
            "\"%m/%d\"",
            "\"%e %m\"",
            "\"%m/%d\"",
            "\"%d %B\"",
            "\"%H:%M %d\"",
            "r\"%m/%d\"",
            "\"%m/\" \"%d\"",
            "\"%H:%M %e\"",
            "\"%e %d\"",
        ]
    );
    let severities: Vec<Severity> = result.diagnostics.iter().map(|d| d.severity).collect();
    assert_eq!(
        severities,
        [
            Severity::Error,
            Severity::Error,
            Severity::Error,
            Severity::Warning,
            Severity::Error,
            Severity::Error,
            Severity::Error,
            Severity::Error,
            Severity::Error,
            Severity::Warning,
            Severity::Error,
        ]
    );
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()));
    assert!(
        result.diagnostics[0]
            .message
            .contains("Python 3.15 raises ValueError")
    );
    assert!(
        result.diagnostics[3]
            .message
            .contains("Python 3.15 deprecates %e")
    );
    assert!(
        result.diagnostics[10]
            .message
            .contains("Python 3.15 raises ValueError")
    );
}

#[test]
fn strptime_day_without_year_directive_parsing_and_guards() {
    use xpx::registry::Severity;

    let rule = "strptime-day-without-year";
    let positives = "\
from datetime import datetime

def tricky(s: str) -> None:
    datetime.strptime(s, \"%x %d\")
    datetime.strptime(s, \"%c %d\")
    datetime.strptime(s, \"%Oy %d\")
    datetime.strptime(s, \"%d %:z\")
    datetime.strptime(s, \"%%%d\")
    datetime.strptime(s, \"%-d %m\")
    datetime.strptime(s, \"%02d %m\")
    datetime.strptime(s, \"%d %-m\")
    datetime.strptime(s, \"%e %m\")
    datetime.strptime(s, \"%-e %m\")
    datetime.strptime(s, \"%02e %m\")
    datetime.strptime(s, \"%d日 %m月\")
";
    let pos_result = xpx::check_source(positives, Path::new("example.py"), &rules(rule));
    assert!(pos_result.syntax_error.is_none());
    let pos_spans: Vec<&str> = pos_result
        .diagnostics
        .iter()
        .map(|d| &positives[usize::from(d.range.start())..usize::from(d.range.end())])
        .collect();
    assert_eq!(
        pos_spans,
        [
            "\"%x %d\"",
            "\"%c %d\"",
            "\"%Oy %d\"",
            "\"%d %:z\"",
            "\"%%%d\"",
            "\"%-d %m\"",
            "\"%02d %m\"",
            "\"%d %-m\"",
            "\"%e %m\"",
            "\"%-e %m\"",
            "\"%02e %m\"",
            "\"%d日 %m月\"",
        ]
    );
    // Plain %d/%e get direct advice; supported-version flagged co-findings qualify after flag removal.
    assert!(!pos_result.diagnostics[0].message.contains("after removing"));
    assert_eq!(pos_result.diagnostics[5].severity, Severity::Error);
    assert!(pos_result.diagnostics[5].message.contains("after removing"));
    assert!(pos_result.diagnostics[6].message.contains("after removing"));
    assert!(pos_result.diagnostics[7].message.contains("after removing"));
    assert_eq!(pos_result.diagnostics[8].severity, Severity::Warning);
    assert!(!pos_result.diagnostics[8].message.contains("after removing"));
    assert_eq!(pos_result.diagnostics[9].severity, Severity::Warning);
    assert!(pos_result.diagnostics[9].message.contains("after removing"));
    assert_eq!(pos_result.diagnostics[10].severity, Severity::Warning);
    assert!(
        pos_result.diagnostics[10]
            .message
            .contains("after removing")
    );
}

#[test]
fn strptime_day_without_year_guards_and_coexistence() {
    let rule = "strptime-day-without-year";
    let negatives = [
        "from datetime import datetime\ndatetime.strptime(s, '%Y-%m-%d')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%y %m-%d')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%G-W%V-%u %d')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%-Y %d')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%^e')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%^d')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%^d %m')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%-^d %m')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%-^e %m')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%^Y %d')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%d %^b')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%0^d %m')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%2^d %m')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%%d %m')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%%%%d')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%j')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%m')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%H:%M')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%c')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%Od %m')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%O%d')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%E%d')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%:d')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%-%d')\n",
        "from datetime import datetime\ndatetime.strptime(s, r'%\\d %m')\n",
        "from datetime import datetime\ndatetime.strptime(s, '%')\n",
        "from datetime import datetime\ndatetime.strptime(s, fmt)\n",
        "from datetime import datetime\ndatetime.strptime(s, f'%m/{sep}%d')\n",
        "from datetime import datetime\ndatetime.strptime(s, b'%m/%d')\n",
        "from datetime import datetime\ndatetime.strptime(*parts, '%m/%d')\n",
        "import time\ntime.strptime(s)\n",
        "custom.strptime(s, '%m/%d')\n",
        "from mypkg import datetime\ndatetime.strptime(s, '%m/%d')\n",
        "import time\ndef f(time):\n    return time.strptime(s, '%m/%d')\n",
        "import time\ntime = Custom\ntime.strptime(s, '%m/%d')\n",
        "import time\ndef patch():\n    global time\n    time = Custom\ndef f(s):\n    return time.strptime(s, '%m/%d')\n",
        "from compat import *\nimport time\ntime.strptime(s, '%m/%d')\n",
        "import time\ndef f[time](s):\n    return time.strptime(s, '%m/%d')\n",
        "import time\nclass C:\n    time = Custom\n    x = time.strptime(s, '%m/%d')\n",
        "import pytest\nfrom datetime import datetime\nwith pytest.raises(ValueError):\n    datetime.strptime('02/29', '%m/%d')\nwith pytest.warns(DeprecationWarning):\n    datetime.strptime('5 03', '%e %m')\n",
    ];
    for src in negatives {
        assert!(marked(rule, src).is_empty(), "unexpected hit:\n{src}");
    }

    // Both strptime rules coexist without interfering when enabled together.
    let both = RuleSet::from_selectors(
        &[
            "python/strptime-day-without-year".to_owned(),
            "python/strptime-without-fromisoformat".to_owned(),
        ],
        &[],
    )
    .unwrap();
    let mixed = "\
from datetime import datetime

def both(s: str):
    a = datetime.strptime(s, '%m/%d')
    b = datetime.strptime(s, '%Y-%m-%d')
    return a, b
";
    let res = xpx::check_source(mixed, Path::new("example.py"), &both);
    let ids: Vec<&str> = res.diagnostics.iter().map(|d| d.rule.id).collect();
    assert_eq!(
        ids,
        [
            "python/strptime-day-without-year",
            "python/strptime-without-fromisoformat",
        ]
    );
}

#[test]
fn parenthesized_string_membership_flags_parenthesized_single_line_strings_without_fix() {
    let rule = "parenthesized-string-membership";
    let source = "\
def inspect(kind: str, cons: dict[str, str], mode: str, tag: str) -> tuple[bool, ...]:
    return (
        kind in (\"string\"),
        cons['type'] in ('ineq'),
        mode not in (\"legacy\"),
        kind in ((\"nested\")),
        kind in ( \"spaced\" ),
        kind in (r\"raw_text\"),
        kind in (u\"unicode\"),
        kind in (\"\"\"triple\"\"\"),
        f\"{tag}\" in (\"target\"),
        bool(kind in (\"inside_call\")),
        (kind in (\"inside_outer_parens\")),
        (kind) in (\"left_parens\"),
        not (kind in (\"negated\")),
        kind in (\"==\"),
        (
            kind
            in (\"multiline_cmp\")
        ),
    )
";
    assert_eq!(
        marked(rule, source),
        [
            "(\"string\")",
            "('ineq')",
            "(\"legacy\")",
            "((\"nested\"))",
            "( \"spaced\" )",
            "(r\"raw_text\")",
            "(u\"unicode\")",
            "(\"\"\"triple\"\"\")",
            "(\"target\")",
            "(\"inside_call\")",
            "(\"inside_outer_parens\")",
            "(\"left_parens\")",
            "(\"negated\")",
            "(\"==\")",
            "(\"multiline_cmp\")",
        ]
    );
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert_eq!(result.diagnostics.len(), 15);
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()));
    let in_msg = &result.diagnostics[0].message;
    assert!(in_msg.contains("True for empty strings and substrings"));
    assert!(in_msg.contains("If you intended a whole-string comparison, use `==`"));
    assert!(in_msg.contains("if a substring test is intended, remove the parentheses"));
    let not_in_msg = &result.diagnostics[2].message;
    assert!(not_in_msg.contains("False for empty strings and substrings"));
    assert!(not_in_msg.contains("If you intended a whole-string comparison, use `!=`"));
    assert!(not_in_msg.contains("if a substring test is intended, remove the parentheses"));
}

#[test]
fn parenthesized_string_membership_stays_quiet_on_controls() {
    let rule = "parenthesized-string-membership";
    let cases = [
        "def f(c): return c in \"abc\"\n",
        "def f(c): return c not in \"abc\"\n",
        "def f(c): return c in (\"abc\",)\n",
        "def f(c): return c in (\"abc\", \"def\")\n",
        "def f(c): return c in [\"abc\"] or c in {\"abc\"}\n",
        "def f(b): return b in (b\"abc\") or b in (rb\"abc\") or b in (br\"abc\")\n",
        "def f(x, y): return x in (f\"abc\") or x in (f\"{y}z\") or x in (t\"abc\")\n",
        "def f(x): return x in (\"\") or x in (\"a\") or x in (\"\\n\") or x in (\"é\")\n",
        "def f(): return \"a\" in (\"abc\") or (\"a\") in (\"abc\") or \"\" in (\"abc\")\n",
        "def f(x): return x in (\"foo\" \"bar\")\n",
        "def f(x):\n    return x in (\n        \"foo\"\n        \"bar\"\n    )\n",
        "def f(x):\n    return x in (\"\"\"line1\nline2\"\"\")\n",
        "def f(x):\n    return x in (\"line1\\\nline2\")\n",
        "def f(x):\n    return x in (\n        \"wrapped\"\n    )\n",
        "def f(x): return bool(x in \"abc\") or (x in \"abc\") or (x) in \"abc\"\n",
        "def f(a, c): return a in (\"abc\") in c or a == \"x\" in (\"abc\")\n",
        "def f(x): return x in (\"abc\") + \"def\" or x in (\"abc\").lower()\n",
        "def f(): return [ch for ch in (\"abc\")]\n",
    ];
    for src in cases {
        assert!(marked(rule, src).is_empty(), "unexpected hit:\n{src}");
    }
}

#[test]
fn exception_only_last_line_reports_direct_negative_one_subscripts() {
    let rule = "exception-only-last-line";
    let source = "\
import sys
import traceback
import traceback as tb
from traceback import format_exception_only
from traceback import format_exception_only as fmt

def summaries(err: BaseException):
    return (
        traceback.format_exception_only(err)[-1].strip(),
        tb.format_exception_only(type(err), err)[-1],
        format_exception_only(err)[-1],
        fmt(err, show_group=False)[-1],
        traceback.format_exception_only(*sys.exc_info()[:2])[-1],
        traceback.format_exception_only(err, colorize=True)[-1],
    )

def in_handler():
    try:
        work()
    except Exception as err:
        import traceback
        return traceback.format_exception_only(err)[-1]
";
    assert_eq!(
        marked(rule, source),
        [
            "traceback.format_exception_only(err)[-1]",
            "tb.format_exception_only(type(err), err)[-1]",
            "format_exception_only(err)[-1]",
            "fmt(err, show_group=False)[-1]",
            "traceback.format_exception_only(*sys.exc_info()[:2])[-1]",
            "traceback.format_exception_only(err, colorize=True)[-1]",
            "traceback.format_exception_only(err)[-1]",
        ]
    );
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.diagnostics.iter().all(|d| {
        d.fix.is_none()
            && d.severity == xpx::registry::Severity::Warning
            && d.message
                .contains("The last line is a note when the exception has one")
    }));
}

#[test]
fn exception_only_last_line_stays_quiet_on_safe_uses_and_shadowed_imports() {
    let rule = "exception-only-last-line";
    for src in [
        "import traceback\ndef f(e): return traceback.format_exception_only(e)[0]\n",
        "import traceback\ndef f(e): return traceback.format_exception_only(e)[1]\n",
        "import traceback\ndef f(e): return traceback.format_exception_only(e)[-2]\n",
        "import traceback\ndef f(e): return traceback.format_exception_only(e)[-1:]\n",
        "import traceback\ndef f(e): return traceback.format_exception_only(e)[:-1]\n",
        "import traceback\ndef f(e, idx): return traceback.format_exception_only(e)[idx]\n",
        "import traceback\ndef f(e): return traceback.format_exception_only(e)[-1.0]\n",
        "import traceback\ndef f(e): return traceback.format_exception_only(e)[-True]\n",
        "import traceback\ndef f(e): return ''.join(traceback.format_exception_only(e))\n",
        "import traceback\ndef f(e): return traceback.format_exception_only(e, show_group=True)[-1]\n",
        "import traceback\ndef f(e, flag): return traceback.format_exception_only(e, show_group=flag)[-1]\n",
        "import traceback\ndef f(e, opts): return traceback.format_exception_only(e, **opts)[-1]\n",
        "import traceback\ndef f(e):\n    lines = traceback.format_exception_only(e)\n    return lines[-1]\n",
        "import traceback\ndef f(e): traceback.format_exception_only(e)[-1] = 'x'\n",
        "import traceback\ndef f(e): del traceback.format_exception_only(e)[-1]\n",
        "import traceback\ndef f(): return traceback.format_exception_only()[-1]\n",
        "import traceback\ndef f(a, b, c): return traceback.format_exception_only(a, b, c)[-1]\n",
        "import traceback\ndef f(e): return traceback.format_exception_only(exc=e)[-1]\n",
        "from custom import traceback\ndef f(e): return traceback.format_exception_only(e)[-1]\n",
        "from . import traceback\ndef f(e): return traceback.format_exception_only(e)[-1]\n",
        "import traceback\nfrom other import *\ndef f(e): return traceback.format_exception_only(e)[-1]\n",
        "import traceback\ntraceback = custom\ndef f(e): return traceback.format_exception_only(e)[-1]\n",
        "import traceback\ndef f(traceback, e): return traceback.format_exception_only(e)[-1]\n",
        "if cond:\n    import traceback\nelse:\n    import other as traceback\ndef f(e): return traceback.format_exception_only(e)[-1]\n",
        "import traceback\ndef patch():\n    global traceback\n    traceback = other\ndef f(e): return traceback.format_exception_only(e)[-1]\n",
        "import traceback\ndef f[traceback](e): return traceback.format_exception_only(e)[-1]\n",
        "from traceback import format_exception_only as __fmt\nclass C:\n    def f(self, e): return __fmt(e)[-1]\n",
        "import traceback\nclass C:\n    line = traceback.format_exception_only(err)[-1]\n    traceback = custom\n",
        "import traceback\ndef f(e): return traceback.TracebackException.from_exception(e).format_exception_only()[-1]\n",
        "import traceback\nx: traceback.format_exception_only(err)[-1]\n",
    ] {
        assert!(marked(rule, src).is_empty(), "unexpected hit:\n{src}");
    }
}

#[test]
fn comparison_dunder_truth_test_flags_truth_positions_and_all_dunders() {
    let rule = "comparison-dunder-truth-test";
    let source = "\
import builtins as b

class AllDunders:
    NotImplemented = False

    def __eq__(self, other):
        if not isinstance(other, AllDunders):
            return NotImplemented
        return self.x == other.x

    def __ne__(self, other):
        return self.x != other.x if isinstance(other, AllDunders) else NotImplemented

    def __lt__(self, other):
        if not isinstance(other, AllDunders):
            return b.NotImplemented
        return self.x < other.x

    def __le__(self, other):
        if not isinstance(other, AllDunders):
            return NotImplemented
        return self.x <= other.x

    def __gt__(self, other):
        if not isinstance(other, AllDunders):
            return NotImplemented
        return self.x > other.x

    def __ge__(self, other):
        if not isinstance(other, AllDunders):
            return NotImplemented
        return self.x >= other.x

    def check_all(me, other, items, flag):
        if me.__eq__(other):
            pass
        elif me.__lt__(other):
            pass
        while me.__gt__(other):
            break
        assert me.__ge__(other)
        _ = 1 if me.__ne__(other) else 0
        _ = [x for x in items if me.__le__(x)]
        _ = not (me.__lt__(other) or me.__eq__(other))
        _ = (flag and me.__le__(other)) or flag
        _ = bool(me.__eq__(other))
        _ = b.bool(me.__lt__(other))
        _ = not bool(me.__gt__(other))
        if (res := me.__eq__(other)):
            _ = res
        if (me.__ge__(other) if flag else False):
            pass
        match other:
            case x if me.__ne__(x):
                pass
        _ = lambda x: not me.__eq__(x)

    async def check_async(self, other, /):
        return not self.__eq__(other)
";
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.syntax_error.is_none());
    let spans: Vec<&str> = result
        .diagnostics
        .iter()
        .map(|d| &source[usize::from(d.range.start())..usize::from(d.range.end())])
        .collect();
    assert_eq!(
        spans,
        [
            "me.__eq__(other)",
            "me.__lt__(other)",
            "me.__gt__(other)",
            "me.__ge__(other)",
            "me.__ne__(other)",
            "me.__le__(x)",
            "me.__lt__(other)",
            "me.__eq__(other)",
            "me.__le__(other)",
            "me.__eq__(other)",
            "me.__lt__(other)",
            "me.__gt__(other)",
            "me.__eq__(other)",
            "me.__ge__(other)",
            "me.__ne__(x)",
            "me.__eq__(x)",
            "self.__eq__(other)",
        ]
    );
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()));
    assert!(
        result.diagnostics[0]
            .message
            .contains("Write `self == other`")
    );
    assert!(
        result.diagnostics[1]
            .message
            .contains("Write `self < other`")
    );
    assert!(
        result.diagnostics[2]
            .message
            .contains("Write `self > other`")
    );
    assert!(
        result.diagnostics[3]
            .message
            .contains("Write `self >= other`")
    );
    assert!(
        result.diagnostics[4]
            .message
            .contains("Write `self != other`")
    );
    assert!(
        result.diagnostics[5]
            .message
            .contains("Write `self <= other`")
    );
}

#[test]
fn comparison_dunder_truth_test_tailors_trivial_ne_advice_and_base_caveat() {
    let rule = "comparison-dunder-truth-test";
    let source = "\
class Plain:
    def __eq__(self, other):
        return NotImplemented
    def __ne__(self, other):
        '''Return self != other.'''
        return not self.__eq__(other)

class ExplicitObject(object):
    def __eq__(self, other):
        return NotImplemented
    def __ne__(self, other):
        return not self.__eq__(other)

class Sub(Base):
    def __eq__(self, other):
        return NotImplemented
    def __ne__(self, other):
        return not self.__eq__(other)

class NonTrivial:
    def __eq__(self, other):
        return NotImplemented
    @wrap
    def __ne__(self, other):
        return not self.__eq__(other)

class ExtraArg:
    def __eq__(self, other):
        return NotImplemented
    def __ne__(self, other=None):
        return not self.__eq__(other)

class TransformedArg:
    def __eq__(self, other):
        return NotImplemented
    def __ne__(self, other):
        return not self.__eq__(other.norm())
";
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.syntax_error.is_none());
    let messages: Vec<&str> = result
        .diagnostics
        .iter()
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(messages.len(), 6);
    assert!(messages[0].ends_with("Delete `__ne__`; Python derives it from `__eq__`."));
    assert!(messages[1].ends_with("Delete `__ne__`; Python derives it from `__eq__`."));
    assert!(messages[2].contains("unless a base class overrides `__ne__`"));
    assert!(messages[3].contains("Write `self == other`"));
    assert!(messages[4].contains("Write `self == other`"));
    assert!(messages[5].contains("Write `self == other`"));
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()));
}

#[test]
fn comparison_dunder_truth_test_respects_guards_non_truth_positions_and_scoping() {
    let rule = "comparison-dunder-truth-test";
    let safe_cases = "\
class Guarded:
    def __eq__(self, other):
        if not isinstance(other, Guarded):
            return NotImplemented
        return self.x == other.x

    def __ne__(self, other):
        if not isinstance(other, Guarded):
            return NotImplemented
        return not self.__eq__(other)

    def ternary_guard(self, other):
        return NotImplemented if not isinstance(other, Guarded) else not self.__eq__(other)

    def non_truth_positions(self, other, items, flag, default):
        equal = self.__eq__(other)
        _ = equal if equal is NotImplemented else not equal
        _ = self.__eq__(other) is NotImplemented
        _ = self.__eq__(other) == True
        if (res := self.__eq__(other)) is NotImplemented:
            return res
        _ = [self.__eq__(x) for x in items]
        assert True, self.__eq__(other)
        _ = self.__eq__(other) if flag else False
        _ = default and (flag or self.__eq__(other))
        return default or self.__eq__(other)

    def wrong_receivers(self, other):
        _ = not other.__eq__(self)
        _ = not super().__eq__(other)
        _ = not self.inner.__eq__(other)
        _ = not Guarded.__eq__(self, other)
        _ = [x for self in [other] if self.__eq__(other)]
        _ = lambda self: not self.__eq__(other)
        _ = [x for bool in [other] if bool(self.__eq__(x))]
        _ = bool(*[self.__eq__(other)])

    def reassigned_self(self, other):
        self = other
        return not self.__eq__(other)

    @staticmethod
    def static_caller(self, other):
        return not self.__eq__(other)

    @classmethod
    def class_caller(cls, other):
        return not cls.__eq__(other)

    def nested_def_with_guard(self, other):
        def inner(val):
            if not isinstance(val, Guarded):
                return NotImplemented
            return not self.__eq__(val)
        return inner(other)

    class Inner:
        def __ne__(self, other):
            return not self.__eq__(other)

class CalleeVariants:
    def __eq__(self, other):
        def helper():
            return NotImplemented
        return self.x == other.x

    def __lt__(self, other):
        return NotImplemented
    def __lt__(self, other):
        return self.x < other.x

    def __gt__(self, other):
        return NotImplemented
    __gt__ = object.__gt__

    async def __le__(self, other):
        return NotImplemented

    def check(self, other):
        return not (self.__eq__(other) or self.__lt__(other) or self.__gt__(other) or self.__le__(other))
";
    let shadowing_cases = [
        "NotImplemented = False\nclass C:\n    def __eq__(self, other): return NotImplemented\n    def __ne__(self, other): return not self.__eq__(other)\n",
        "from compat import *\nclass C:\n    def __eq__(self, other): return NotImplemented\n    def __ne__(self, other): return not self.__eq__(other)\n",
        "def poison():\n    global NotImplemented\n    NotImplemented = False\nclass C:\n    def __eq__(self, other): return NotImplemented\n    def __ne__(self, other): return not self.__eq__(other)\n",
        "class C[NotImplemented]:\n    def __eq__(self, other): return NotImplemented\n    def __ne__(self, other): return not self.__eq__(other)\n",
        "class C:\n    def __eq__[NotImplemented](self, other): return NotImplemented\n    def __ne__(self, other): return not self.__eq__(other)\n",
        "class C:\n    def __eq__(self, other, NotImplemented=False): return NotImplemented\n    def __ne__(self, other): return not self.__eq__(other)\n",
        "bool = lambda x: x is True\nclass C:\n    def __eq__(self, other): return NotImplemented\n    def check(self, other): return bool(self.__eq__(other))\n",
        "from builtins import NotImplemented as __NI\nclass C:\n    def __eq__(self, other): return __NI\n    def __ne__(self, other): return not self.__eq__(other)\n",
        "if flag:\n    from builtins import NotImplemented as NI\nclass C:\n    def __eq__(self, other): return NI\n    def __ne__(self, other): return not self.__eq__(other)\n",
    ];
    assert!(
        marked(rule, safe_cases).is_empty(),
        "unexpected hit in safe_cases"
    );
    for src in shadowing_cases {
        assert!(marked(rule, src).is_empty(), "unexpected hit:\n{src}");
    }
    let replaced_or_generator_negatives = [
        "class C:\n    def __eq__(self, other): return NotImplemented\n    def __ne__(self, other): return not self.__eq__(other)\n    __eq__: object = lambda self, other: False\n",
        "class C:\n    def __eq__(self, other): return NotImplemented\n    def __ne__(self, other): return not self.__eq__(other)\n    __eq__, extra = (lambda self, other: False, 1)\n",
        "class C:\n    def __eq__(self, other): return NotImplemented\n    def __ne__(self, other): return not self.__eq__(other)\n    if flag:\n        def __eq__(self, other): return False\n",
        "class C:\n    def __eq__(self, other):\n        if other is None: return NotImplemented\n        yield other\n    def __ne__(self, other): return not self.__eq__(other)\n",
        "class C:\n    def __eq__(self, other):\n        if other is None: return NotImplemented\n        yield from (other,)\n    def __ne__(self, other): return not self.__eq__(other)\n",
        "class C:\n    def __eq__(self, other):\n        if other is None: return NotImplemented\n        return (yield other)\n    def __ne__(self, other): return not self.__eq__(other)\n",
    ];
    for src in replaced_or_generator_negatives {
        assert!(marked(rule, src).is_empty(), "unexpected hit:\n{src}");
    }
    assert_eq!(
        marked(
            rule,
            "class C:\n    def __eq__(self, other):\n        def helper():\n            yield self\n            yield from (other,)\n        if not isinstance(other, C): return NotImplemented\n        return list(helper()) == [other, self]\n    __eq__: object\n    def __ne__(self, other): return not self.__eq__(other)\n",
        ),
        ["self.__eq__(other)"]
    );
}

#[test]
fn counter_fromkeys_reports_direct_and_aliased_class_calls() {
    let rule = "counter-fromkeys";
    let source = "\
import collections
import collections as col
from collections import Counter
from collections import Counter as C

keys = 'abac'
a = Counter.fromkeys(keys, 0)
b = Counter.fromkeys(keys)
c = C.fromkeys(keys, 1)
d = C.fromkeys(keys)
e = collections.Counter.fromkeys(keys, 0)
f = col.Counter.fromkeys(keys)

def build(items):
    from collections import Counter as LocalCounter
    return LocalCounter.fromkeys(items, 0)
";
    assert_eq!(
        marked(rule, source),
        [
            "Counter.fromkeys(keys, 0)",
            "Counter.fromkeys(keys)",
            "C.fromkeys(keys, 1)",
            "C.fromkeys(keys)",
            "collections.Counter.fromkeys(keys, 0)",
            "col.Counter.fromkeys(keys)",
            "LocalCounter.fromkeys(items, 0)",
        ]
    );
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.diagnostics.iter().all(|d| {
        d.fix.is_none()
            && d.severity == xpx::registry::Severity::Error
            && d.message
                == "Counter.fromkeys() raises NotImplementedError. To seed counts, use Counter(dict.fromkeys(keys, 0)); to count occurrences, pass the iterable instead."
    }));
}

#[test]
fn counter_fromkeys_suppresses_explicit_not_implemented_error_handlers() {
    let rule = "counter-fromkeys";
    let suppressed = "\
import builtins
import contextlib
import pytest
import pytest as pt
from builtins import NotImplementedError as NIE
from collections import Counter
from pytest import raises

def tests(self, keys):
    with pytest.raises(NotImplementedError):
        Counter.fromkeys(keys, 0)
    with pt.raises(NotImplementedError, match='fromkeys'):
        Counter.fromkeys(keys)
    with raises(expected_exception=NotImplementedError):
        Counter.fromkeys(keys, 0)
    with pytest.raises((TypeError, builtins.NotImplementedError)):
        Counter.fromkeys(keys, 0)
    with self.assertRaises(NotImplementedError):
        Counter.fromkeys(keys, 0)
    with self.assertRaisesRegex(NIE, 'fromkeys'):
        Counter.fromkeys(keys)
    with contextlib.suppress(NotImplementedError):
        Counter.fromkeys(keys, 0)
    pytest.raises(NotImplementedError, lambda: Counter.fromkeys(keys, 0))
    self.assertRaises(NotImplementedError, lambda: Counter.fromkeys(keys, 0))
    self.assertRaisesRegex(NotImplementedError, 'fromkeys', lambda: Counter.fromkeys(keys))
    try:
        Counter.fromkeys(keys, 0)
    except NotImplementedError:
        pass
    try:
        Counter.fromkeys(keys)
    except (TypeError, NotImplementedError):
        pass
    try:
        Counter.fromkeys(keys, 0)
    except* NotImplementedError:
        pass
    with self.assertRaises(NotImplementedError):
        (lambda: Counter.fromkeys(keys))()
    try:
        (lambda: Counter.fromkeys(keys))()
    except NotImplementedError:
        pass
    with pytest.raises(NotImplementedError):
        (lambda: (lambda: Counter.fromkeys(keys))())()
    try:
        values = (x for x in Counter.fromkeys(keys))
        eager = list(Counter.fromkeys(s) for s in ['ab'])
    except NotImplementedError:
        pass
";
    assert!(marked(rule, suppressed).is_empty(), "{suppressed}");
}

#[test]
fn counter_fromkeys_reports_unprotected_handler_edge_cases() {
    let rule = "counter-fromkeys";
    let still_reported = "\
import pytest
from collections import Counter

def raises(exc):
    return contextlib.nullcontext()

def cases(self, keys):
    with pytest.raises(ValueError):
        Counter.fromkeys(keys, 1)
    with pytest.raises(Exception):
        Counter.fromkeys(keys, 2)
    with self.assertRaises(TypeError):
        Counter.fromkeys(keys, 3)
    with pytest.warns(UserWarning):
        Counter.fromkeys(keys, 4)
    with raises(NotImplementedError):
        Counter.fromkeys(keys, 5)
    try:
        Counter.fromkeys(keys, 6)
    except ValueError:
        pass
    try:
        Counter.fromkeys(keys, 7)
    except Exception:
        pass
    try:
        Counter.fromkeys(keys, 8)
    except:
        pass
    try:
        work()
    except NotImplementedError:
        Counter.fromkeys(keys, 9)
    else:
        Counter.fromkeys(keys, 10)
    finally:
        Counter.fromkeys(keys, 11)
    try:
        def inner(k):
            return Counter.fromkeys(k, 12)
    except NotImplementedError:
        pass
    with pytest.raises(NotImplementedError):
        fn = lambda k: Counter.fromkeys(k, 13)
    self.assertRaises(NotImplementedError, Counter.fromkeys(keys, 14))
    with pytest.raises(NotImplementedError, match=Counter.fromkeys(keys, 15)):
        pass
    try:
        stored = lambda: (lambda: Counter.fromkeys(keys, 17))()
        deferred_gen = (Counter.fromkeys(s, 18) for s in ['ab'])
    except NotImplementedError:
        pass
    (lambda: Counter.fromkeys(keys, 19))()

def shadowed_error(keys):
    NotImplementedError = ValueError
    try:
        return Counter.fromkeys(keys, 16)
    except NotImplementedError:
        return None
";
    assert_eq!(
        marked(rule, still_reported),
        [
            "Counter.fromkeys(keys, 1)",
            "Counter.fromkeys(keys, 2)",
            "Counter.fromkeys(keys, 3)",
            "Counter.fromkeys(keys, 4)",
            "Counter.fromkeys(keys, 5)",
            "Counter.fromkeys(keys, 6)",
            "Counter.fromkeys(keys, 7)",
            "Counter.fromkeys(keys, 8)",
            "Counter.fromkeys(keys, 9)",
            "Counter.fromkeys(keys, 10)",
            "Counter.fromkeys(keys, 11)",
            "Counter.fromkeys(k, 12)",
            "Counter.fromkeys(k, 13)",
            "Counter.fromkeys(keys, 14)",
            "Counter.fromkeys(keys, 15)",
            "Counter.fromkeys(keys, 17)",
            "Counter.fromkeys(s, 18)",
            "Counter.fromkeys(keys, 19)",
            "Counter.fromkeys(keys, 16)",
        ]
    );
}

#[test]
fn counter_fromkeys_respects_writes_after_the_alias_disappears() {
    for patch in [
        "from collections import Counter as C\nC.fromkeys = dict.fromkeys\ndel C",
        "import collections as col\ncol.Counter.fromkeys = dict.fromkeys\ncol = None",
        "class Patch:\n    from collections import Counter as C\n    C.fromkeys = dict.fromkeys",
    ] {
        let source =
            format!("{patch}\nfrom collections import Counter\nCounter.fromkeys('ab', 0)\n");
        assert!(marked("counter-fromkeys", &source).is_empty(), "{patch}");
    }
}

#[test]
fn counter_fromkeys_distinguishes_consumed_and_stored_generators() {
    let source = "\
from collections import Counter
from unittest import TestCase
with TestCase().assertRaises(NotImplementedError):
    values = [*(Counter.fromkeys(s) for s in ['ab'])]
with TestCase().assertRaises(NotImplementedError):
    value, = (Counter.fromkeys(s) for s in ['ab'])
with TestCase().assertRaises(NotImplementedError):
    values = [x for x in (Counter.fromkeys(s) for s in ['ab'])]
with TestCase().assertRaises(NotImplementedError):
    values = Counter(Counter.fromkeys(s) for s in ['ab'])
try:
    stored = (Counter.fromkeys(s, 0) for s in ['ab'])
except NotImplementedError:
    pass
next(stored)
";
    assert_eq!(
        marked("counter-fromkeys", source),
        ["Counter.fromkeys(s, 0)"]
    );
}

#[test]
fn counter_fromkeys_skips_exclusions_shadowing_and_replacements() {
    let rule = "counter-fromkeys";
    for src in [
        "from collections import Counter\ndict.fromkeys('ab', 0)\n",
        "from collections import Counter\nclass MyCounter(Counter):\n    pass\nMyCounter.fromkeys('ab')\n",
        "from collections import Counter\nobj.fromkeys('ab')\n",
        "from collections import Counter\nCounter().fromkeys('ab', 0)\n",
        "from collections import Counter\nc = Counter()\nc.fromkeys('ab', 0)\n",
        "from collections import Counter\nref = Counter.fromkeys\n",
        "from collections import Counter\nCounter.fromkeys(*args)\nCounter.fromkeys('ab', *rest)\n",
        "from collections import Counter\nCounter.fromkeys('ab', v=0)\nCounter.fromkeys(**kw)\n",
        "from collections import Counter\nCounter.fromkeys()\nCounter.fromkeys('a', 0, 1)\n",
        "from collections import Counter\ndef f(Counter):\n    return Counter.fromkeys('ab', 0)\n",
        "from collections import Counter\nCounter.fromkeys('ab', 0)\nCounter = Custom\n",
        "from collections import Counter\ndef patch():\n    global Counter\n    Counter = Custom\nCounter.fromkeys('ab', 0)\n",
        "if flag:\n    from collections import Counter\nCounter.fromkeys('ab', 0)\n",
        "from collections import Counter\nfrom other import *\nCounter.fromkeys('ab', 0)\n",
        "from collections import *\nCounter.fromkeys('ab', 0)\n",
        "from collections import Counter\nx: Counter.fromkeys('ab', 0)\ntype T = Counter.fromkeys('ab', 0)\n",
        "from collections import Counter\ndef f[Counter](keys):\n    return Counter.fromkeys(keys, 0)\n",
        "from collections import Counter as __C\nclass A:\n    def f(self):\n        return __C.fromkeys('ab', 0)\n",
        "from collections import Counter\nclass A:\n    x = Counter.fromkeys('ab', 0)\n    Counter = Custom\n",
        "class Counter:\n    @classmethod\n    def fromkeys(cls, keys, v=0):\n        return {}\nCounter.fromkeys('ab', 0)\n",
        "from collections import Counter\nCounter.fromkeys = custom\nCounter.fromkeys('ab', 0)\n",
        "from collections import Counter\nCounter.fromkeys = custom\ndef f(keys):\n    return Counter.fromkeys(keys, 0)\n",
        "import collections\ncollections.Counter.fromkeys = custom\ncollections.Counter.fromkeys('ab', 0)\n",
        "from collections import Counter\nfrom collections import Counter as C\nCounter.fromkeys = dict.fromkeys\nC.fromkeys('ab', 0)\n",
        "import collections\nfrom collections import Counter\ncollections.Counter.fromkeys = dict.fromkeys\nCounter.fromkeys('ab', 0)\n",
        "import collections\ncollections.Counter = dict\ncollections.Counter.fromkeys('ab', 0)\n",
        "import collections\nsetattr(collections, 'Counter', dict)\ncollections.Counter.fromkeys('ab', 0)\n",
        "from collections import Counter\ndef f():\n    Counter.fromkeys = dict.fromkeys\n    return [Counter.fromkeys(s, 0) for s in ['ab']]\n",
        "from collections import Counter\nclass Patch:\n    Counter.fromkeys = dict.fromkeys\nCounter.fromkeys('ab', 0)\n",
    ] {
        assert!(marked(rule, src).is_empty(), "unexpected hit:\n{src}");
    }

    let mut after_64_refs = String::from("from collections import Counter\n");
    for _ in 0..64 {
        after_64_refs.push_str("Counter()\n");
    }
    let mut over_budget = after_64_refs.clone();
    for _ in 0..200 {
        over_budget.push_str("Counter()\n");
    }
    over_budget.push_str("Counter.fromkeys('ab', 0)\n");
    assert_eq!(marked(rule, &over_budget), [] as [&str; 0]);

    let mut after_64_no_write = after_64_refs.clone();
    after_64_no_write.push_str("Counter.fromkeys('ab', 0)\n");
    assert_eq!(
        marked(rule, &after_64_no_write),
        ["Counter.fromkeys('ab', 0)"]
    );

    after_64_refs.push_str("Counter.fromkeys = dict.fromkeys\nCounter.fromkeys('ab', 0)\n");
    assert_eq!(marked(rule, &after_64_refs), [] as [&str; 0]);

    assert_eq!(
        marked(
            rule,
            "from collections import Counter\nCounter.fromkeys('ab', 0)\nCounter.fromkeys = custom\n",
        ),
        ["Counter.fromkeys('ab', 0)"]
    );
    assert_eq!(
        marked(
            rule,
            "from collections import Counter\ndef f():\n    x = [Counter.fromkeys(s, 0) for s in ['ab']]\n    Counter.fromkeys = dict.fromkeys\n    return x\n",
        ),
        ["Counter.fromkeys(s, 0)"]
    );
    assert_eq!(
        marked(
            rule,
            "from collections import Counter\ndef patch():\n    Counter.fromkeys = custom\nCounter.fromkeys('ab', 0)\n",
        ),
        ["Counter.fromkeys('ab', 0)"]
    );
    assert_eq!(
        marked(
            rule,
            "from collections import Counter\nclass Helper:\n    def patch(self):\n        Counter.fromkeys = custom\nCounter.fromkeys('ab', 0)\n",
        ),
        ["Counter.fromkeys('ab', 0)"]
    );
}

#[test]
fn json_unknown_keyword_reports_invalid_kwargs_without_fix() {
    let rule = "json-unknown-keyword";
    let source = "\
import io
import json
import json as j
from json import loads, load, dumps as encode_json, dump

def f(text: str, buf: io.StringIO) -> None:
    json.loads(text, encoding='utf-8')
    json.load(buf, encoding='latin-1')
    json.dumps(text, ensure_ascii=False, encoding='utf-8')
    json.dump(text, buf, use_decimal=True)
    j.loads(text, encoding='utf-8', use_decimal=True)
    loads(text, fp=buf)
    load(buf, s=text)
    encode_json(text, fp=buf, strict=False)
    dump(text, buf, s=text)
";
    assert_eq!(
        marked(rule, source),
        [
            "encoding='utf-8'",
            "encoding='latin-1'",
            "encoding='utf-8'",
            "use_decimal=True",
            "encoding='utf-8'",
            "use_decimal=True",
            "fp=buf",
            "s=text",
            "fp=buf",
            "strict=False",
            "s=text",
        ]
    );
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert_eq!(result.diagnostics.len(), 11);
    assert!(
        result
            .diagnostics
            .iter()
            .all(|d| { d.fix.is_none() && d.severity == xpx::registry::Severity::Error })
    );
    assert!(result.diagnostics[0].message.contains("JSONDecoder"));
    assert!(result.diagnostics[0].message.contains("non-UTF-8"));
    assert!(result.diagnostics[2].message.contains("JSONEncoder"));
    assert!(result.diagnostics[3].message.contains("JSONEncoder"));
    assert!(result.diagnostics[7].message.contains("json.loads"));
    assert!(result.diagnostics[7].message.contains("multiple values"));
    assert!(!result.diagnostics[7].message.contains("JSONDecoder"));
}

#[test]
fn json_unknown_keyword_gates_array_hook_by_target_version() {
    let rule = "json-unknown-keyword";
    let rule_set = rules(rule);
    let source = "\
import io
import json

def f(text: str, buf: io.StringIO) -> None:
    json.loads(text, array_hook=tuple)
    json.load(buf, array_hook=tuple)
    json.dumps([1], array_hook=tuple)
    json.dump([1], buf, array_hook=tuple)
";
    for version in [
        xpx::python_ast::PythonVersion::PY313,
        xpx::python_ast::PythonVersion::PY314,
    ] {
        let cfg = Config::default().with_target_version(version);
        let res = xpx::check_source_with_config(source, Path::new("example.py"), &rule_set, &cfg);
        assert_eq!(res.diagnostics.len(), 4, "{version:?}");
        assert!(res.diagnostics[0].message.contains("Python 3.15"));
        assert!(res.diagnostics[1].message.contains("Python 3.15"));
        assert!(res.diagnostics[2].message.contains("JSONEncoder"));
        assert!(res.diagnostics[3].message.contains("JSONEncoder"));
    }

    let cfg_315 = Config::default().with_target_version(xpx::python_ast::PythonVersion::PY315);
    let res_315 =
        xpx::check_source_with_config(source, Path::new("example.py"), &rule_set, &cfg_315);
    assert_eq!(res_315.diagnostics.len(), 2);
    assert!(
        res_315
            .diagnostics
            .iter()
            .all(|d| d.message.contains("JSONEncoder"))
    );

    let guarded = "\
import io
import json
import sys

if sys.version_info >= (3, 15):
    top_level = json.loads('[1]', array_hook=tuple)
else:
    top_level = tuple(json.loads('[1]'))

def f(text: str, buf: io.StringIO, flag: bool) -> None:
    if sys.version_info >= (3, 15):
        data = json.loads(text, array_hook=tuple)
        other = json.load(buf, array_hook=tuple)
    else:
        data = tuple(json.loads(text))
    if sys.version_info < (3, 15):
        fallback = tuple(json.loads(text))
    else:
        fallback = json.loads(text, array_hook=tuple)
    if (3, 15) <= sys.version_info and flag:
        json.loads(text, array_hook=tuple)
    if sys.version_info[:2] > (3, 14):
        json.loads(text, array_hook=tuple)
    if sys.version_info[:3] >= (3, 15, 0):
        json.loads(text, array_hook=tuple)
    if sys.version_info >= (3, 15) and json.loads('[1]', array_hook=tuple) == (1,):
        print('ok')
    if flag:
        pass
    elif sys.version_info >= (3, 15):
        json.loads(text, array_hook=tuple)
    inline = json.loads(text, array_hook=tuple) if sys.version_info >= (3, 15) else tuple(json.loads(text))
";
    let cfg_313 = Config::default().with_target_version(xpx::python_ast::PythonVersion::PY313);
    let res_guarded =
        xpx::check_source_with_config(guarded, Path::new("example.py"), &rule_set, &cfg_313);
    assert!(res_guarded.diagnostics.is_empty(), "{res_guarded:?}");

    let still_bad = "\
import io
import json
import sys

def f(text: str, buf: io.StringIO, flag: bool) -> None:
    if sys.version_info >= (3, 15):
        json.loads(text, encoding='utf-8')
        json.dumps([1], array_hook=tuple)
    else:
        json.loads(text, array_hook=tuple)
    if sys.version_info >= (3, 14):
        json.loads(text, array_hook=tuple)
    if sys.version_info > (3, 14):
        json.loads(text, array_hook=tuple)
    if sys.platform == 'linux':
        json.loads(text, array_hook=tuple)
    if sys.version_info >= (3, 15) or flag:
        json.loads(text, array_hook=tuple)
";
    let res_bad =
        xpx::check_source_with_config(still_bad, Path::new("example.py"), &rule_set, &cfg_313);
    let spans: Vec<&str> = res_bad
        .diagnostics
        .iter()
        .map(|d| &still_bad[usize::from(d.range.start())..usize::from(d.range.end())])
        .collect();
    assert_eq!(
        spans,
        [
            "encoding='utf-8'",
            "array_hook=tuple",
            "array_hook=tuple",
            "array_hook=tuple",
            "array_hook=tuple",
            "array_hook=tuple",
            "array_hook=tuple",
        ]
    );
    assert!(res_bad.diagnostics[1].message.contains("JSONEncoder"));
}

#[test]
fn json_unknown_keyword_checks_the_reachable_branch_of_version_flags() {
    let source = "\
import json, sys
PY315 = sys.version_info >= (3, 15)
def early(text):
    if sys.version_info < (3, 15): return tuple(json.loads(text))
    return json.loads(text, array_hook=tuple)
def named(text):
    if PY315: return json.loads(text, array_hook=tuple)
    return tuple(json.loads(text))
def probe(text):
    try: return json.loads(text, array_hook=tuple)
    except TypeError: return json.loads(text)
def nested(text, hook):
    if sys.version_info < (3, 15):
        if hook: return tuple(json.loads(text))
        else: return json.loads(text)
    return json.loads(text, array_hook=tuple)
def minor(text):
    if sys.version_info.minor >= 15: return json.loads(text, array_hook=tuple)
    return tuple(json.loads(text))
def chain(text):
    if sys.version_info < (3, 14): return ()
    elif sys.version_info < (3, 15): return ()
    return json.loads(text, array_hook=tuple)
def closure(text):
    if sys.version_info < (3, 15): return ()
    def parse(): return json.loads(text, array_hook=tuple)
    return parse()
def falls_through(text, skip):
    if skip: pass
    elif sys.version_info < (3, 15): return ()
    return json.loads(text, array_hook=bad)
def optional(text, skip):
    should_skip = sys.version_info < (3, 15) and skip
    if should_skip: return ()
    return json.loads(text, array_hook=dict)
def unsafe_fallback(text, skip):
    if not PY315 and skip: return ()
    return json.loads(text, array_hook=list)
def reversed_flag(text):
    if PY315: return ()
    return json.loads(text, array_hook=set)
";
    let config = Config::default().with_target_version(xpx::python_ast::PythonVersion::PY313);
    let result = xpx::check_source_with_config(
        source,
        Path::new("example.py"),
        &rules("json-unknown-keyword"),
        &config,
    );
    let spans: Vec<_> = result
        .diagnostics
        .iter()
        .map(|d| &source[usize::from(d.range.start())..usize::from(d.range.end())])
        .collect();
    assert_eq!(
        spans,
        [
            "array_hook=bad",
            "array_hook=dict",
            "array_hook=list",
            "array_hook=set"
        ]
    );
}

#[test]
fn json_unknown_keyword_stays_silent_on_valid_and_guarded_calls() {
    let rule = "json-unknown-keyword";
    let valid_calls = "\
import io
import json

def f(text: str, buf: io.StringIO, opts: dict, CustomDecoder, CustomEncoder) -> None:
    json.loads(s=text, object_hook=None, parse_float=float, parse_int=int, parse_constant=None, object_pairs_hook=None, strict=False, array_hook=tuple)
    json.load(fp=buf, object_hook=None, parse_float=float, parse_int=int, parse_constant=None, object_pairs_hook=None, strict=False, array_hook=tuple)
    json.dumps(obj=text, skipkeys=False, ensure_ascii=True, check_circular=True, allow_nan=True, indent=2, separators=(',', ':'), default=str, sort_keys=True)
    json.dump(obj=text, fp=buf, skipkeys=False, ensure_ascii=True, check_circular=True, allow_nan=True, indent=2, separators=(',', ':'), default=str, sort_keys=True)
    json.loads(text, cls=CustomDecoder, encoding='utf-8')
    json.dumps(text, cls=CustomEncoder, use_decimal=True)
    json.loads(text, **opts)
    json.loads(text, encoding='utf-8', **opts)
    json.dump(text, buf, use_decimal=True, **opts)
    json.load(open('data.json', encoding='utf-8'))
";
    assert!(marked(rule, valid_calls).is_empty(), "{valid_calls}");

    for source in [
        "import simplejson\nsimplejson.loads(text, use_decimal=True)\n",
        "import simplejson as json\njson.loads(text, use_decimal=True)\n",
        "try:\n    import simplejson as json\nexcept ImportError:\n    import json\njson.loads(text, use_decimal=True)\n",
        "try:\n    import json\nexcept ImportError:\n    import simplejson as json\njson.loads(text, use_decimal=True)\n",
        "import json\njson = other\njson.loads(text, encoding='utf-8')\n",
        "import json\ndef f(json):\n    json.loads(text, encoding='utf-8')\n",
        "from json import loads\ndef f(loads):\n    loads(text, encoding='utf-8')\n",
        "import json\nfrom compat import *\njson.loads(text, encoding='utf-8')\n",
        "import json\ndef f[json](x):\n    return json.loads(x, encoding='utf-8')\n",
        "import simplejson as json\nclass C:\n    if flag:\n        import json\n    x = json.loads(text, encoding='utf-8')\n",
        "import json as __j\nclass C:\n    def f(self, text):\n        return __j.loads(text, encoding='utf-8')\n",
        "import json\nimport pytest\nwith pytest.raises(TypeError):\n    json.loads('1', encoding='utf-8')\n",
        "json.loads(text, encoding='utf-8')\n",
    ] {
        assert!(marked(rule, source).is_empty(), "unexpected hit:\n{source}");
    }
}

#[test]
fn instance_annotations_access_flags_attribute_and_builtin_forms_with_severities() {
    use xpx::registry::Severity;

    let rule = "instance-annotations-access";
    let source = "\
import builtins
from builtins import hasattr as has_attr

class Model:
    x: int = 1

    def direct(self):
        return self.__annotations__

    def get_with_default(self):
        return getattr(self, '__annotations__', {})

    def get_no_default(self):
        return builtins.getattr(self, '__annotations__')

    def check_has(self):
        return has_attr(self, '__annotations__')

    def nested(self, /):
        def inner():
            return self.__annotations__
        fn = lambda: self.__annotations__
        return [k for k in self.__annotations__], inner(), fn()

    async def async_reader(self):
        return self.__annotations__
";
    let result = xpx::check_source(source, Path::new("example.py"), &rules(rule));
    assert!(result.syntax_error.is_none());
    let spans: Vec<(&str, Severity)> = result
        .diagnostics
        .iter()
        .map(|d| {
            (
                &source[usize::from(d.range.start())..usize::from(d.range.end())],
                d.severity,
            )
        })
        .collect();
    assert_eq!(
        spans,
        [
            ("self.__annotations__", Severity::Error),
            ("getattr(self, '__annotations__', {})", Severity::Warning),
            (
                "builtins.getattr(self, '__annotations__')",
                Severity::Warning
            ),
            ("has_attr(self, '__annotations__')", Severity::Warning),
            ("self.__annotations__", Severity::Error),
            ("self.__annotations__", Severity::Error),
            ("self.__annotations__", Severity::Error),
            ("self.__annotations__", Severity::Error),
        ]
    );
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()
        && d.message.contains("Python 3.14")
        && d.message.contains("inherited data")
        && d.message.contains("type(self).__annotations__")));
    assert!(result.diagnostics[0].message.contains("AttributeError"));
    assert!(result.diagnostics[1].message.contains("supplied default"));
    assert!(!result.diagnostics[1].message.contains("AttributeError"));
    assert!(result.diagnostics[2].message.contains("AttributeError"));
    assert!(result.diagnostics[3].message.contains("False"));
    assert!(!result.diagnostics[3].message.contains("AttributeError"));
}

#[test]
fn instance_annotations_access_does_not_exempt_broken_patterns() {
    let rule = "instance-annotations-access";
    let source = "\
import sys

class PostAssigned:
    x: int
    def keys(self): return list(self.__annotations__)
PostAssigned.__annotations__ = {'x': int}

class BareAnnotationDecl:
    __annotations__: dict
    def __init__(self): self.__annotations__: dict
    def keys(self): return list(self.__annotations__)

class BaseExplicit:
    __annotations__ = {'a': int}

class ChildUnexplicit(BaseExplicit):
    b: str
    def keys(self): return list(self.__annotations__)

class NewStoresOnCls:
    x: int
    def __new__(cls):
        cls.__annotations__ = {'x': int}
        return super().__new__(cls)
    def keys(self): return list(self.__annotations__)

class MyMeta(type):
    pass

class UsesMetaclass(metaclass=MyMeta):
    x: int
    def keys(self): return list(self.__annotations__)

class BadGuards:
    x: int
    def wrong_branch(self, flag):
        if flag: return self.__annotations__
        elif sys.version_info < (3, 14): return {}
    def wrong_order(self):
        if self.__annotations__ and sys.version_info < (3, 14): return True
        return False
    def read_before_return(self):
        val = self.__annotations__
        if sys.version_info >= (3, 14): return type(self).__annotations__
        return val
    def non_terminating_if(self, log):
        if sys.version_info >= (3, 14): log('3.14+')
        return self.__annotations__
    def comp_iter_before_filter(self):
        return [k for k in self.__annotations__ if sys.version_info < (3, 14)]
    def comp_filter_before_version(self):
        return [1 for _ in range(1) if self.__annotations__ if sys.version_info < (3, 14)]
";
    assert_eq!(marked(rule, source), ["self.__annotations__"; 11]);
}

#[test]
fn instance_annotations_access_distinguishes_inherited_stores_from_class_data() {
    let source = "\
class Base:
    __annotations__ = {'base': int}.copy()
class Changed(Base):
    own: str
    def read(self): return self.__annotations__

class Parent:
    def __init__(self): self.__annotations__ = {'stored': int}
class Child(Parent):
    own: str
    def __init__(self): self.own = 'abc'
    def read(self): return getattr(self, '__annotations__')
class Inherits(Parent):
    def read(self): return hasattr(self, '__annotations__')
class Delegates(Parent):
    def __init__(self): super().__init__()
    def read(self): return hasattr(self, '__annotations__')
class Direct(Parent):
    def __init__(self): Parent.__init__(self)
    def read(self): return hasattr(self, '__annotations__')
class Descriptor:
    def __get__(self, obj, owner): return {}
class UsesDescriptor:
    __annotations__ = Descriptor()
class InheritsDescriptor(UsesDescriptor):
    def read(self): return hasattr(self, '__annotations__')
";
    assert_eq!(
        marked("instance-annotations-access", source),
        ["self.__annotations__", "getattr(self, '__annotations__')"]
    );
}

#[test]
fn instance_annotations_access_tracks_each_explicit_parent_initializer() {
    let source = "\
class A:
    def __init__(self): self.a = 1
class B:
    def __init__(self): self.__annotations__ = {'s': int}
class Both(A, B):
    def __init__(self):
        A.__init__(self)
        B.__init__(self)
    def read(self): return self.__annotations__
class OnlyA(A, B):
    def __init__(self): A.__init__(self)
    def read(self): return getattr(self, '__annotations__')
class OnlyB(A, B):
    def __init__(self): B.__init__(self)
    def read(self): return self.__annotations__
";
    assert_eq!(
        marked("instance-annotations-access", source),
        ["getattr(self, '__annotations__')"]
    );
}

#[test]
fn instance_annotations_access_follows_inherited_initializer_on_named_base() {
    let source = "\
class Store:
    def __init__(self): self.__annotations__ = {'x': int}
class Mid(Store): pass
class Child(Mid):
    def __init__(self): Mid.__init__(self)
    def read(self): return self.__annotations__
class Override(Store):
    def __init__(self): pass
class Skipped(Override):
    def __init__(self): Override.__init__(self)
    def read(self): return hasattr(self, '__annotations__')
";
    assert_eq!(
        marked("instance-annotations-access", source),
        ["hasattr(self, '__annotations__')"]
    );
}

#[test]
fn instance_annotations_access_respects_indirect_guards_and_enclosing_exits() {
    let source = "\
import sys
V = sys.version_info
class Record:
    x: int
    def minor(self):
        if sys.version_info.minor < 14: return self.__annotations__
    def index(self):
        if sys.version_info[1] < 14: return self.__annotations__
    def alias(self):
        if V < (3, 14): return self.__annotations__
    def chain(self):
        if sys.version_info >= (3, 15): return {}
        elif sys.version_info >= (3, 14): return {}
        return self.__annotations__
    def closure(self):
        if sys.version_info >= (3, 14): return {}
        def inner(): return self.__annotations__
        return inner()
    def wrong_branch(self):
        if V >= (3, 14): return getattr(self, '__annotations__')
    def shadow(self, V):
        if V < (3, 14): return hasattr(self, '__annotations__')
";
    assert_eq!(
        marked("instance-annotations-access", source),
        [
            "getattr(self, '__annotations__')",
            "hasattr(self, '__annotations__')"
        ]
    );
}

#[test]
fn instance_annotations_access_recognizes_equivalent_early_exits() {
    for test in [
        "PY314",
        "sys.version_info[:2] >= (3, 14)",
        "sys.version_info >= (3, 14, 0)",
        "(3, 14) <= sys.version_info",
        "not sys.version_info < (3, 14)",
    ] {
        let source = format!(
            "\
import sys
PY314 = sys.version_info >= (3, 14)
class Record:
    x: int
    def names(self):
        if {test}: return type(self).__annotations__
        return self.__annotations__
"
        );
        assert!(
            marked("instance-annotations-access", &source).is_empty(),
            "{test}"
        );
    }
}

#[test]
fn compatibility_handlers_only_protect_matching_try_bodies() {
    let source = "\
import builtins, json
class C:
    x: int
    def read(self):
        try: return self.__annotations__
        except AttributeError: return type(self).__annotations__
    def probe(self):
        try: return getattr(self, '__annotations__')
        except (KeyError, builtins.AttributeError): return {}
    def unrelated(self):
        try: return self.__annotations__
        except TypeError: return {}
    def deferred(self):
        try:
            def later(): return getattr(self, '__annotations__')
            return later
        except AttributeError: return None
try:
    json.loads(text, encoding='handled')
    later = lambda: json.loads(text, encoding='lambda')
    items = (json.loads(t, encoding='deferred') for t in texts)
except (ValueError, TypeError):
    json.loads(text, encoding='handler')
else:
    json.loads(text, encoding='else')
finally:
    json.loads(text, encoding='finally')
";
    assert_eq!(
        marked("instance-annotations-access", source),
        ["self.__annotations__", "getattr(self, '__annotations__')"]
    );
    assert_eq!(
        marked("json-unknown-keyword", source),
        [
            "encoding='lambda'",
            "encoding='deferred'",
            "encoding='handler'",
            "encoding='else'",
            "encoding='finally'"
        ]
    );
}

#[test]
fn instance_annotations_access_requires_all_nested_paths_to_exit() {
    let source = "\
import sys
class C:
    x: int
    def branch(self, own):
        if sys.version_info >= (3, 14):
            if own: return type(self).__annotations__
            else: return {}
        return self.__annotations__
    def guarded(self):
        if sys.version_info >= (3, 14):
            try: return type(self).__annotations__
            except NameError: return {}
        return self.__annotations__
    def locked(self, lock):
        if sys.version_info >= (3, 14):
            with lock: return type(self).__annotations__
        return self.__annotations__
    def partial(self, own):
        if sys.version_info >= (3, 14):
            if own: return {}
        return getattr(self, '__annotations__')
    def fallthrough(self):
        if sys.version_info >= (3, 14):
            try: return type(self).__annotations__
            except NameError: pass
        return hasattr(self, '__annotations__')
";
    assert_eq!(
        marked("instance-annotations-access", source),
        [
            "getattr(self, '__annotations__')",
            "hasattr(self, '__annotations__')"
        ]
    );
}

#[test]
fn instance_annotations_access_considers_all_conditional_initializers_in_a_class() {
    let source = "\
import sys
class Record:
    x: int
    if sys.version_info >= (3, 14):
        def __init__(self): self.__annotations__ = type(self).__annotations__
    else:
        def __init__(self): pass
    def read(self): return self.__annotations__
class Direct(Record):
    def __init__(self): Record.__init__(self)
    def read(self): return self.__annotations__
class Override(Record):
    def __init__(self): pass
    def read(self): return getattr(self, '__annotations__')
";
    assert_eq!(
        marked("instance-annotations-access", source),
        ["getattr(self, '__annotations__')"]
    );
}

#[test]
fn instance_annotations_access_requires_the_version_alone_to_trigger_an_early_exit() {
    let source = "\
import sys
class Guard:
    x: int
    def conditional(self, skip=False):
        if sys.version_info >= (3, 14) and skip: return {}
        return self.__annotations__
    def unconditional(self):
        if sys.version_info >= (3, 14): return {}
        return getattr(self, '__annotations__')
";
    assert_eq!(
        marked("instance-annotations-access", source),
        ["self.__annotations__"]
    );
}

#[test]
fn instance_annotations_access_respects_scopes_future_stubs_and_metaclasses() {
    let rule = "instance-annotations-access";
    let future_src = "from __future__ import annotations\nclass C:\n    x: int\n    def f(self): return self.__annotations__\n";
    assert_eq!(marked(rule, future_src), [] as [&str; 0]);
    let stub_src = "class C:\n    x: int\n    def f(self): return self.__annotations__\n";
    assert_eq!(
        xpx::check_source(stub_src, Path::new("example.pyi"), &rules(rule))
            .diagnostics
            .len(),
        0
    );
    let star_src = "from other import *\nclass M(type):\n    def f(self): return self.__annotations__\nclass S:\n    @staticmethod\n    def f(self): return self.__annotations__\n";
    assert_eq!(marked(rule, star_src), [] as [&str; 0]);
    let cyclic_src =
        "class A(B):\n    def f(self): return self.__annotations__\nclass B(A):\n    pass\n";
    assert_eq!(marked(rule, cyclic_src), ["self.__annotations__"]);

    let scope_and_meta = "\
import abc, builtins, pytest

def standalone(self):
    return self.__annotations__

class ScopeAndReceiverChecks:
    x: int
    def unguarded(self): return self.__annotations__
    @staticmethod
    def s(self): return self.__annotations__
    @builtins.classmethod
    def c(self): return self.__annotations__
    def __new__(self): return self.__annotations__
    def __init_subclass__(self): return self.__annotations__
    def __class_getitem__(self, item): return self.__annotations__
    def second(a, self): return self.__annotations__
    def kwonly(*, self): return self.__annotations__
    def shadowed_inner(self):
        def inner(self): return self.__annotations__
        fn = lambda self: self.__annotations__
        return inner, fn, [self.__annotations__ for self in []]
    def reassigned(self, other):
        self = other
        return self.__annotations__
    def shadowed_builtins(self, getattr, hasattr):
        return getattr(self, '__annotations__', {}), hasattr(self, '__annotations__')
    def safe_reads(self, other):
        del self.__annotations__
        return type(self).__annotations__, self.__class__.__annotations__, other.__annotations__
    def raises_test(self):
        with pytest.raises(AttributeError):
            return self.__annotations__

from enum import EnumType
class MetaEnum(EnumType):
    def f(self): return self.__annotations__
class MetaDirect(type):
    def f(self): return self.__annotations__
class MetaAbc(abc.ABCMeta):
    def f(self): return self.__annotations__
class MetaByName(SomeBaseMeta):
    def f(self): return self.__annotations__
class MetaSub(MetaDirect):
    def f(self): return self.__annotations__
";
    assert_eq!(marked(rule, scope_and_meta), ["self.__annotations__"]);
}

#[test]
fn instance_annotations_access_respects_explicit_definitions_stores_and_guards() {
    let rule = "instance-annotations-access";
    let safe_cases = "\
import sys
from sys import version_info as vi

PY314 = sys.version_info >= (3, 14)

class ExplicitAssign:
    __annotations__ = {'x': int}
    def f(self): return self.__annotations__
class ExplicitAnnAssign:
    __annotations__: dict[str, object] = {}
    def f(self): return self.__annotations__
class PropertyDescriptor:
    @property
    def __annotations__(self): return {}
    def f(self): return self.__annotations__
class ChildOfProperty(PropertyDescriptor):
    def f(self): return self.__annotations__
class CustomDescriptor:
    __annotations__ = property(lambda self: {})
    def f(self): return self.__annotations__
class ChildOfDescriptor(CustomDescriptor):
    def f(self): return self.__annotations__
class GetAttrClass:
    def __getattr__(self, name): return {}
    def f(self): return self.__annotations__
class ChildOfGetAttr(GetAttrClass):
    def f(self): return self.__annotations__
class GetAttributeClass:
    def __getattribute__(self, name): return {}
    def f(self): return self.__annotations__
class StoreInSibling:
    def __init__(self): self.__annotations__ = {'field': int}
    def f(self): return self.__annotations__
class ChildOfStore(StoreInSibling):
    def read(self): return self.__annotations__
class AllocateInNew:
    def __new__(cls):
        self = super().__new__(cls)
        self.__annotations__ = {'field': int}
        return self
    def read(self): return self.__annotations__
class ChildOfNew(AllocateInNew):
    def read(self): return self.__annotations__
class SetAttrInSibling:
    def __init__(self): setattr(self, '__annotations__', {})
    def f(self): return self.__annotations__
class ObjectSetAttrInSibling:
    def __init__(self): object.__setattr__(self, '__annotations__', {})
    def f(self): return self.__annotations__
class SuperSetAttrInSibling:
    def __init__(self): super().__setattr__('__annotations__', {})
    def f(self): return self.__annotations__
class DictStoreInSibling:
    def __init__(self): self.__dict__['__annotations__'] = {}
    def f(self): return self.__annotations__
class DictSetDefaultInSibling:
    def __init__(self): self.__dict__.setdefault('__annotations__', {})
    def f(self): return self.__annotations__
class VersionGuarded:
    x: int
    def branch(self):
        if sys.version_info < (3, 14): return self.__annotations__
        return type(self).__annotations__
    def else_branch(self):
        if vi >= (3, 14): return type(self).__annotations__
        else: return self.__annotations__
    def early_return(self):
        if sys.version_info >= (3, 14): return type(self).__annotations__
        return self.__annotations__
    def flag_guard(self):
        if not PY314: return self.__annotations__
        return {}
    def expr_and_comp_guards(self):
        a = self.__annotations__ if sys.version_info < (3, 14) else {}
        b = sys.version_info < (3, 14) and self.__annotations__
        c = [self.__annotations__ for _ in range(1) if sys.version_info < (3, 14)]
        return a, b, c
";
    assert_eq!(marked(rule, safe_cases), [] as [&str; 0]);
}
