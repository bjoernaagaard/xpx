use std::fs;
use std::io::{BufReader, Write as _};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use lsp_server::{Message, Notification, Request, Response};
use lsp_types::Url;
use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_xpx");
const RULE: &str = "pymc/removed-sd-parameter";
const TEXT: &str = "import pymc as pm\r\npm.Normal(\"é🐍\", sd=1)  # note\r\n";

struct Client {
    child: Child,
    messages: Receiver<Message>,
    root: PathBuf,
    uri: Url,
}

impl Client {
    fn new(name: &str, init: Value) -> Self {
        let root = std::env::temp_dir().join(format!("xpx lsp {} {name}", std::process::id()));
        fs::create_dir_all(&root).expect("create project");
        let uri = Url::from_file_path(root.join("new file.py")).expect("file URI");
        let mut child = Command::new(BIN)
            .arg("server")
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start server");
        let mut reader = BufReader::new(child.stdout.take().expect("piped stdout"));
        let (sender, messages) = mpsc::channel();
        std::thread::spawn(move || {
            while let Some(message) = Message::read(&mut reader).expect("valid server message") {
                if sender.send(message).is_err() {
                    break;
                }
            }
        });
        let mut client = Self {
            child,
            messages,
            root,
            uri,
        };
        let response = client.request(1, "initialize", init);
        assert_eq!(response["capabilities"]["positionEncoding"], "utf-16");
        assert_eq!(response["capabilities"]["textDocumentSync"]["change"], 2);
        client.notify("initialized", json!({}));
        client
    }

    fn send(&mut self, message: impl Into<Message>) {
        message
            .into()
            .write(self.child.stdin.as_mut().expect("piped stdin"))
            .expect("write LSP");
    }

    fn read(&self) -> Message {
        self.messages
            .recv_timeout(Duration::from_secs(10))
            .expect("timely response")
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(Notification::new(method.into(), params));
    }

    fn response(&self, id: i32) -> Response {
        let message = self.read();
        let Message::Response(response) = message else {
            panic!("expected response, got {message:?}")
        };
        assert_eq!(response.id, id.into());
        response
    }

    fn request(&mut self, id: i32, method: &str, params: Value) -> Value {
        self.send(Request::new(id.into(), method.into(), params));
        self.response(id)
            .response_result
            .expect("successful request")
    }

    fn diagnostics(&self, version: Option<i32>) -> Value {
        self.diagnostics_for(&self.uri, version)
    }

    fn diagnostics_for(&self, uri: &Url, version: Option<i32>) -> Value {
        let message = self.read();
        let Message::Notification(note) = message else {
            panic!("expected diagnostics, got {message:?}")
        };
        assert_eq!(note.method, "textDocument/publishDiagnostics", "{note:?}");
        assert_eq!(note.params["uri"], uri.as_str());
        assert_eq!(note.params["version"], json!(version));
        note.params["diagnostics"].clone()
    }

    fn open(&mut self, text: &str) -> Value {
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument": {
                "uri": self.uri, "languageId": "python", "version": 1, "text": text
            }}),
        );
        self.diagnostics(Some(1))
    }

    fn change(&mut self, version: i32, changes: &Value) {
        self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": {"uri": self.uri, "version": version}, "contentChanges": changes
            }),
        );
    }

    fn actions(&mut self, diagnostic: &Value, kind: &str) -> Value {
        self.actions_with_context(
            diagnostic,
            &json!({"diagnostics":[diagnostic], "only":[kind]}),
        )
    }

    fn actions_with_context(&mut self, diagnostic: &Value, context: &Value) -> Value {
        self.request(
            5,
            "textDocument/codeAction",
            json!({
                "textDocument": {"uri": self.uri}, "range": diagnostic["range"],
                "context": context
            }),
        )
    }

    fn cli(&self, source: &str, args: &[&str]) -> String {
        let mut child = Command::new(BIN)
            .args(["check", "-", "--stdin-filename"])
            .arg(self.uri.to_file_path().expect("file URI"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("xpx check");
        child
            .stdin
            .take()
            .expect("piped stdin")
            .write_all(source.as_bytes())
            .expect("write overlay");
        let output = child.wait_with_output().expect("check output");
        assert!(matches!(output.status.code(), Some(0 | 1)), "{output:?}");
        String::from_utf8(output.stdout).expect("CLI UTF-8")
    }

    fn shutdown(&mut self) {
        assert_eq!(self.request(9, "shutdown", Value::Null), Value::Null);
        self.notify("exit", Value::Null);
        assert!(self.child.wait().expect("server exit").success());
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn overlay_utf16_quickfix_hover_change_and_close() {
    let mut client = Client::new(
        "unicode",
        json!({"capabilities":{"workspace":{"workspaceEdit":{"documentChanges":true}}}}),
    );
    let path = client.uri.to_file_path().expect("file path");
    fs::write(&path, "pass\n").expect("disk version");
    let diagnostics = client.open(TEXT);
    let cli: Value =
        serde_json::from_str(&client.cli(TEXT, &["--format", "json"])).expect("CLI JSON");
    let d = &diagnostics[0];
    assert_eq!(d["code"], cli[0]["rule"]);
    assert_eq!(d["message"], cli[0]["message"]);
    assert_eq!(d["code"], RULE);
    assert_eq!(d["severity"], 1);
    assert_eq!(
        d["range"],
        json!({"start":{"line":1,"character":17},"end":{"line":1,"character":21}})
    );
    let href = d["codeDescription"]["href"]
        .as_str()
        .expect("offline rule link");
    assert!(href.starts_with("data:text/markdown") && href.contains(RULE));
    let url = Url::parse(href).expect("documentation URI");
    assert!(url.fragment().is_none() && url.query().is_none());
    assert!(url.path().contains("%0A%23%23%20Explanation"));
    let hover = client.request(
        2,
        "textDocument/hover",
        json!({
            "textDocument":{"uri":client.uri}, "position":d["range"]["start"]
        }),
    );
    assert_eq!(hover["range"], d["range"]);
    let docs = hover["contents"]["value"].as_str().expect("markdown");
    assert!(docs.contains(RULE) && docs.contains("## Explanation") && docs.contains("## Example"));
    let actions = client.actions_with_context(
        d,
        &json!({
            "triggerKind": 2,
            "diagnostics": [{"range":d["range"],"source":"other","message":"unrelated"}]
        }),
    );
    assert_eq!(actions.as_array().expect("quick fixes").len(), 2);
    assert_eq!(actions[0]["kind"], "quickfix");
    assert_eq!(actions[1]["kind"], "quickfix");
    let change = &actions[0]["edit"]["documentChanges"][0];
    assert_eq!(change["textDocument"]["version"], 1);
    let edit = &change["edits"][0];
    assert_eq!(edit["newText"], cli[0]["fix"]["edits"][0]["content"]);
    assert_eq!(edit["range"]["start"], d["range"]["start"]);
    assert_eq!(edit["range"]["end"]["character"], 19);
    client.change(2, &json!([{"range":edit["range"],"text":edit["newText"]}]));
    assert_eq!(client.diagnostics(Some(2)), json!([]));
    client.change(3, &json!([{"text":TEXT.replace("\r\n", "\n")}]));
    assert_eq!(client.diagnostics(Some(3)), diagnostics);
    client.change(2, &json!([{"text":"pass"}]));
    client.notify(
        "textDocument/didSave",
        json!({"textDocument":{"uri":client.uri}}),
    );
    assert_eq!(client.diagnostics(Some(3)), diagnostics);
    client.notify(
        "textDocument/didClose",
        json!({"textDocument":{"uri":client.uri}}),
    );
    assert_eq!(client.diagnostics(None), json!([]));
    assert_eq!(fs::read_to_string(path).expect("disk version"), "pass\n");
    client.shutdown();
}

#[test]
fn hover_includes_each_overlapping_rule_once() {
    let mut client = Client::new("overlap", json!({"capabilities":{}}));
    let diagnostics = client.open(
        "import pandas as pd\nimport pymc as pm\npm.Normal('x', sd=pm.Normal('y', sd=df['pair'].apply(pd.Series)))\n",
    );
    let inner = &diagnostics[2];
    assert_eq!(inner["code"], "pandas/apply-pd-series");
    let hover = client.request(
        2,
        "textDocument/hover",
        json!({
            "textDocument":{"uri":client.uri}, "position":inner["range"]["start"]
        }),
    );
    assert_eq!(hover["range"], inner["range"]);
    let docs = hover["contents"]["value"].as_str().expect("markdown");
    let headings: Vec<_> = docs.lines().filter(|line| line.starts_with("# ")).collect();
    assert_eq!(
        headings,
        [
            "# `pymc/removed-sd-parameter`",
            "# `pandas/apply-pd-series`"
        ]
    );
    client.shutdown();
}

#[test]
fn fix_all_matches_cli_and_unsafe_is_opt_in() {
    let mut client = Client::new(
        "fixes",
        json!({"capabilities":{}, "initializationOptions":{"unsafeFixes":true}}),
    );
    let source = format!("{TEXT}import pandas as pd\ndf[\"pair\"].apply(pd.Series)\n");
    let diagnostics = client.open(&source);
    let unsafe_diag = &diagnostics[1];
    let quick = client.actions(unsafe_diag, "quickfix");
    assert_eq!(quick[0]["isPreferred"], false);
    assert!(
        quick[0]["title"]
            .as_str()
            .expect("title")
            .contains("unsafe")
    );
    let all = client.actions(unsafe_diag, "source.fixAll");
    let uri = client.uri.as_str().to_owned();
    assert_eq!(all[0]["kind"], "source.fixAll.xpx");
    assert_eq!(
        all[0]["edit"]["changes"][&uri][0]["newText"],
        client.cli(&source, &["--fix", "--unsafe-fixes"])
    );
    client.notify(
        "workspace/didChangeConfiguration",
        json!({"settings":{"xpx":{"unsafeFixes":false},"settings":{}}}),
    );
    assert_eq!(client.diagnostics(Some(1)), diagnostics);
    let safe = client.actions(unsafe_diag, "source.fixAll.xpx");
    assert_eq!(
        safe[0]["edit"]["changes"][&uri][0]["newText"],
        client.cli(&source, &["--fix"])
    );
    let quick = client.actions(unsafe_diag, "quickfix");
    assert_eq!(quick.as_array().expect("quick fixes").len(), 1);
    assert!(
        quick[0]["title"]
            .as_str()
            .expect("ignore action")
            .starts_with("Ignore")
    );
    client.shutdown();
}

#[test]
fn ignore_edits_preserve_comments_and_use_real_python_tokens() {
    let mut client = Client::new("ignore", json!({"capabilities":{}}));
    let mut diagnostics = client.open(TEXT);
    let uri = client.uri.as_str().to_owned();
    let actions = client.actions(&diagnostics[0], "quickfix");
    let edit = &actions[1]["edit"]["changes"][&uri][0];
    assert_eq!(edit["newText"], format!("  # xpx: ignore[{RULE}]"));
    assert_eq!(
        edit["range"]["start"]["character"],
        "pm.Normal(\"é🐍\", sd=1)  # note".encode_utf16().count()
    );
    client.change(2, &json!([{"range":edit["range"], "text":edit["newText"]}]));
    assert_eq!(client.diagnostics(Some(2)), json!([]));
    let source = "import pymc as pm\npm.Normal('# xpx: ignore[fake]', sd=2)  # xpx: ignore[python/import-alias] -- keep\n";
    client.change(3, &json!([{"text":source}]));
    diagnostics = client.diagnostics(Some(3));
    let actions = client.actions(&diagnostics[0], "quickfix");
    let edit = &actions[1]["edit"]["changes"][&uri][0];
    assert_eq!(edit["newText"], format!(", {RULE}"));
    assert_eq!(
        edit["range"]["start"]["character"],
        source
            .lines()
            .nth(1)
            .expect("call")
            .rfind(']')
            .expect("directive end")
    );
    client.change(4, &json!([{"range":edit["range"], "text":edit["newText"]}]));
    let after = client.diagnostics(Some(4));
    assert!(
        after
            .as_array()
            .expect("diagnostics")
            .iter()
            .all(|d| d["code"] == "xpx/unused-suppression")
    );
    client.shutdown();
}

#[test]
fn config_reload_matches_stdin_for_each_open_file() {
    let mut client = Client::new(
        "config",
        json!({"capabilities":{"workspace":{"didChangeWatchedFiles":{"dynamicRegistration":true}}}}),
    );
    let Message::Request(watch) = client.read() else {
        panic!("expected watcher registration")
    };
    assert_eq!(watch.method, "client/registerCapability");
    assert_eq!(
        watch.params["registrations"][0]["method"],
        "workspace/didChangeWatchedFiles"
    );
    client.send(Response::new_ok(watch.id, ()));
    let config = client.root.join("xpx.toml");
    let pyproject = client.root.join("pyproject.toml");
    fs::write(&config, format!("[rules]\n\"{RULE}\" = \"warning\"\n"))
        .expect("write project config");
    let diagnostics = client.open(TEXT);
    let cli: Value =
        serde_json::from_str(&client.cli(TEXT, &["--format", "json"])).expect("CLI JSON");
    assert_eq!(cli[0]["severity"], "warning");
    assert_eq!(diagnostics[0]["severity"], 2);
    let other = Url::from_file_path(client.root.join("z.py")).expect("new file");
    let first = std::mem::replace(&mut client.uri, other);
    assert_eq!(client.open(TEXT), diagnostics);
    let second = std::mem::replace(&mut client.uri, first);
    fs::write(
        &config,
        format!("[per-file-ignores]\n\"new file.py\" = [\"{RULE}\"]\n"),
    )
    .expect("write ignores");
    client.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes":[{"uri":Url::from_file_path(&config).expect("config URI"),"type":2}]}),
    );
    assert_eq!(client.diagnostics(Some(1)), json!([]));
    assert_eq!(client.cli(TEXT, &["--format", "json"]).trim(), "[]");
    let first = std::mem::replace(&mut client.uri, second);
    assert_eq!(client.diagnostics(Some(1))[0]["severity"], 1);
    client.notify(
        "textDocument/didClose",
        json!({"textDocument":{"uri":client.uri}}),
    );
    assert_eq!(client.diagnostics(None), json!([]));
    client.uri = first;
    fs::remove_file(config).expect("switch to pyproject");
    fs::write(
        &pyproject,
        format!("[tool.xpx.rules]\n\"{RULE}\" = \"info\"\n"),
    )
    .expect("write pyproject");
    client.notify(
        "textDocument/didSave",
        json!({"textDocument":{"uri":Url::from_file_path(pyproject).expect("project URI")}}),
    );
    assert_eq!(client.diagnostics(Some(1))[0]["severity"], 3);
    client.shutdown();
}

#[test]
fn cancellation_stale_versions_and_malformed_edits_recover() {
    let mut client = Client::new("cancel", json!({"capabilities":{}}));
    let initial = client.open(TEXT);
    let hover = json!({"textDocument":{"uri":client.uri}, "position":initial[0]["range"]["start"]});
    for (note, expected) in [
        (
            Notification::new("$/cancelRequest".into(), json!({"id":4})),
            -32800,
        ),
        (
            Notification::new(
                "textDocument/didSave".into(),
                json!({"textDocument":{"uri":client.uri}}),
            ),
            -32801,
        ),
    ] {
        let mut batch = Vec::new();
        let request = Request::new(4.into(), "textDocument/hover".into(), hover.clone());
        for message in [Message::from(request), Message::from(note)] {
            message.write(&mut batch).expect("frame batch");
        }
        client
            .child
            .stdin
            .as_mut()
            .expect("piped stdin")
            .write_all(&batch)
            .expect("send batch");
        assert_eq!(
            client
                .response(4)
                .response_result
                .expect_err("stale or cancelled")
                .code,
            expected
        );
    }
    assert_eq!(client.diagnostics(Some(1)), initial);
    client.send(Request::new(
        6.into(),
        "textDocument/hover".into(),
        json!({"textDocument":{"uri":client.uri}}),
    ));
    assert_eq!(
        client
            .response(6)
            .response_result
            .expect_err("missing position")
            .code,
        -32602
    );
    // A surrogate split after a valid first edit invalidates the entire buffer.
    client.change(2, &json!([
        {"range":{"start":{"line":1,"character":20},"end":{"line":1,"character":21}},"text":"2"},
        {"range":{"start":{"line":1,"character":13},"end":{"line":1,"character":14}},"text":""}
    ]));
    let Message::Notification(error) = client.read() else {
        panic!("expected a recoverable error")
    };
    assert_eq!(error.method, "window/logMessage", "{error:?}");
    assert_eq!(client.diagnostics(Some(2)), json!([]));
    assert_eq!(client.actions(&initial[0], "quickfix"), json!([]));
    client.change(3, &json!([{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"text":"# new\n"}]));
    assert!(matches!(client.read(), Message::Notification(n) if n.method == "window/logMessage"));
    assert_eq!(client.diagnostics(Some(3)), json!([]));
    assert_eq!(client.actions(&initial[0], "source.fixAll"), json!([]));
    client.notify(
        "textDocument/didSave",
        json!({"textDocument":{"uri":client.uri}}),
    );
    assert_eq!(client.diagnostics(Some(3)), json!([]));
    client.change(4, &json!([{"text":TEXT.trim_end()}]));
    assert_eq!(client.diagnostics(Some(4)), initial);
    let eof = json!({"start":{"line":0,"character":0},"end":{"line":2,"character":0}});
    client.change(5, &json!([{"range":eof, "text":"a = '🐍'; )\n"}]));
    let syntax = client.diagnostics(Some(5));
    assert_eq!(
        syntax[0]["range"]["start"],
        json!({"line":0,"character":10})
    );
    client.change(3, &json!([{"text":TEXT}]));
    assert_eq!(client.request(7, "textDocument/hover", hover), Value::Null);
    client.shutdown();
}

#[test]
fn ignore_skips_continuations_and_multiline_literals() {
    let mut client = Client::new("multiline", json!({"capabilities":{}}));
    let uri = client.uri.as_str().to_owned();
    assert_eq!(client.open(""), json!([]));
    for (version, source, target) in [
        (2, "import pymc as pm\npm.Normal('x', sd=1 + \\\n 2)\n", 2),
        (4, "import pymc as pm\npm.Normal('x', sd='''a\nb''')\n", 2),
        (
            6,
            "\u{feff}import pymc as pm; pm.Normal(name, sd=1 + \\\n2)",
            1,
        ),
    ] {
        client.change(version, &json!([{"text":source}]));
        let diagnostics = client.diagnostics(Some(version));
        assert_eq!(diagnostics[0]["code"], RULE);
        let actions = client.actions(&diagnostics[0], "quickfix");
        let edit = &actions[1]["edit"]["changes"][&uri][0];
        assert_eq!(edit["range"]["start"]["line"], target);
        client.change(
            version + 1,
            &json!([{"range":edit["range"],"text":edit["newText"]}]),
        );
        assert_eq!(client.diagnostics(Some(version + 1)), json!([]));
    }
    client.shutdown();
}

#[test]
fn rejects_an_individual_fix_that_breaks_python() {
    let mut client = Client::new("invalid-fix", json!({"capabilities":{}}));
    let source = "import numpy as np\nif(np.sum(x > 0)) > 0:\n    pass\n";
    let diagnostics = client.open(source);
    assert_eq!(diagnostics[0]["code"], "numpy/count-nonzero");
    assert_eq!(client.cli(source, &["--fix"]), source);
    let actions =
        client.actions_with_context(&diagnostics[0], &json!({"triggerKind":1, "diagnostics":[]}));
    assert_eq!(actions.as_array().expect("only ignore").len(), 1);
    assert!(
        actions[0]["title"]
            .as_str()
            .expect("action")
            .starts_with("Ignore")
    );
    client.shutdown();
}

#[test]
fn malformed_suppressions_get_a_separate_directive() {
    let mut client = Client::new("malformed", json!({"capabilities":{}}));
    client.open("");
    for (version, suffix) in [
        (2, "[   ]"),
        (4, "[python/import-alias,]"),
        (6, "[python/import-alias]oops"),
        (8, "[unknown] -- reason"),
    ] {
        let source = TEXT.replace("# note", &format!("# xpx: ignore{suffix}"));
        client.change(version, &json!([{"text":source}]));
        let diagnostics = client.diagnostics(Some(version));
        assert_eq!(diagnostics[0]["code"], RULE);
        let actions = client.actions(&diagnostics[0], "quickfix");
        let edit = &actions[1]["edit"]["changes"][client.uri.as_str()][0];
        assert_eq!(edit["newText"], format!("  # xpx: ignore[{RULE}]"));
        client.change(
            version + 1,
            &json!([{"range":edit["range"],"text":edit["newText"]}]),
        );
        let after = client.diagnostics(Some(version + 1));
        // The malformed directive and any unused IDs must remain visible.
        assert_eq!(
            after.as_array().expect("after"),
            &diagnostics.as_array().expect("before")[1..],
            "{suffix}"
        );
    }
    client.shutdown();
}

#[test]
fn removing_unsafe_setting_restores_safe_default() {
    let mut client = Client::new("reset", json!({"capabilities":{}}));
    let diagnostics = client.open("import pandas as pd\ndf['pair'].apply(pd.Series)\n");
    for settings in [json!({"xpx":{}}), json!({})] {
        client.notify(
            "workspace/didChangeConfiguration",
            json!({"settings":{"xpx":{"unsafeFixes":true}}}),
        );
        assert_eq!(client.diagnostics(Some(1)), diagnostics);
        client.notify("workspace/didChangeConfiguration", json!({"settings":null}));
        let actions = client
            .actions_with_context(&diagnostics[0], &json!({"triggerKind":1,"diagnostics":[]}));
        assert!(
            actions
                .as_array()
                .expect("invoked actions")
                .iter()
                .any(|a| a["kind"] == "source.fixAll.xpx")
        );
        client.notify(
            "workspace/didChangeConfiguration",
            json!({"settings":settings}),
        );
        assert_eq!(client.diagnostics(Some(1)), diagnostics);
        assert_eq!(client.actions(&diagnostics[0], "source.fixAll"), json!([]));
        assert_eq!(
            client
                .actions(&diagnostics[0], "quickfix")
                .as_array()
                .expect("ignore only")
                .len(),
            1
        );
    }
    client.notify("exit", Value::Null);
    assert_eq!(client.child.wait().expect("server exit").code(), Some(1));
}

#[test]
fn standalone_files_do_not_inherit_exclusions_from_system_ancestors() {
    let temp = std::env::temp_dir();
    let root = temp.ancestors().last().expect("filesystem root");
    let unrelated = temp.join("unrelated-workspace");
    for workspace in [root, &unrelated] {
        let uri = Url::from_directory_path(workspace).expect("workspace URI");
        let mut client = Client::new("standalone", json!({"capabilities":{}, "rootUri":uri}));
        let dir = client.root.join("build");
        fs::create_dir_all(&dir).expect("standalone dir");
        client.uri = Url::from_file_path(dir.join("scratch.py")).expect("file URI");
        assert_eq!(client.open(TEXT)[0]["code"], RULE);
        client.shutdown();
    }
}

#[test]
fn excluded_files_never_offer_actions() {
    let mut client = Client::new("excluded", json!({"capabilities":{}}));
    let range = json!({"range":{"start":{"line":0,"character":0},"end":{"line":2,"character":0}}});
    for path in [
        ".venv/site-packages/pkg.py",
        "build/output.py",
        "gen/output.py",
        "vendor/dep.py",
    ] {
        if path == "gen/output.py" {
            fs::write(
                client.root.join("xpx.toml"),
                "exclude = ['vendor']\nextend-exclude = ['gen/**']\n",
            )
            .expect("project config");
        }
        let path = client.root.join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("create excluded dir");
        client.uri = Url::from_file_path(path).expect("excluded URI");
        assert_eq!(client.open(TEXT), json!([]));
        assert_eq!(
            client.actions_with_context(
                &range,
                &json!({"diagnostics":[],"only":["source.fixAll.xpx","quickfix"]})
            ),
            json!([])
        );
    }
    client.shutdown();
}

#[test]
fn notebook_cell_uris_are_ignored() {
    let mut client = Client::new("notebook", json!({"capabilities":{}}));
    let uri = "vscode-notebook-cell:/project/analysis.ipynb#cell";
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{
            "uri":uri,"languageId":"python","version":1,"text":TEXT
        }}),
    );
    client.notify("textDocument/didSave", json!({"textDocument":{"uri":uri}}));
    let hover = client.request(
        3,
        "textDocument/hover",
        json!({
            "textDocument":{"uri":uri},"position":{"line":1,"character":17}
        }),
    );
    assert_eq!(hover, Value::Null);
    client.shutdown();
}

#[test]
fn saving_references_refreshes_other_open_files() {
    let mut client = Client::new("references", json!({"capabilities":{}}));
    fs::create_dir_all(client.root.join("src")).expect("src directory");
    fs::write(
        client.root.join("xpx.toml"),
        r#"select = ["python/source-derived-name"]
[references]
name-paths = ["src"]
surname-reference-paths = ["src/refs.py"]
"#,
    )
    .expect("references config");
    let refs = client.root.join("src/refs.py");
    fs::write(&refs, "").expect("empty references");
    client.uri = Url::from_file_path(client.root.join("src/model.py")).expect("model URI");
    let source = "def muller_step():\n    pass\n";
    assert_eq!(client.open(source), json!([]));
    let model = std::mem::replace(
        &mut client.uri,
        Url::from_file_path(&refs).expect("references URI"),
    );
    assert_eq!(client.open(""), json!([]));
    let notes = "\"\"\"Model notes.\n\nReferences\n----------\n.. [1] Müller, A., & Lee, B. (2019). Study.\n\"\"\"\n";
    fs::write(&refs, notes).expect("new references");
    client.notify(
        "textDocument/didSave",
        json!({"textDocument":{"uri":client.uri},"text":notes}),
    );
    let refs = std::mem::replace(&mut client.uri, model);
    let diagnostics = client.diagnostics(Some(1));
    let cli: Value =
        serde_json::from_str(&client.cli(source, &["--format", "json"])).expect("CLI JSON");
    assert_eq!(cli[0]["rule"], "python/source-derived-name");
    assert_eq!(diagnostics[0]["code"], cli[0]["rule"]);
    client.uri = refs;
    assert_eq!(client.diagnostics(Some(1)), json!([]));
    client.shutdown();
}

#[test]
fn cancelling_a_large_selection_leaves_cursor_actions_responsive() {
    let mut client = Client::new("selection", json!({"capabilities":{}}));
    let text = format!(
        "import pymc as pm\n{}",
        "pm.Normal('x', sd=1)\n".repeat(1500)
    );
    let diagnostics = client.open(&text);
    assert_eq!(diagnostics.as_array().expect("findings").len(), 1500);
    client.send(Request::new(
        4.into(),
        "textDocument/codeAction".into(),
        json!({
            "textDocument":{"uri":client.uri},
            "range":{"start":{"line":0,"character":0},"end":{"line":1501,"character":0}},
            "context":{"diagnostics":[],"only":["quickfix"]}
        }),
    ));
    // Let validation start before cancelling the whole-file selection.
    std::thread::sleep(Duration::from_millis(20));
    client.notify("$/cancelRequest", json!({"id":4}));
    assert_eq!(
        client
            .response(4)
            .response_result
            .expect_err("cancelled")
            .code,
        -32800
    );
    let cursor = &diagnostics[0]["range"]["end"];
    let range = json!({"range":{"start":cursor,"end":cursor}});
    let actions =
        client.actions_with_context(&range, &json!({"diagnostics":[],"only":["quickfix"]}));
    assert_eq!(actions[0]["title"], format!("Fix {RULE}"));
    assert_eq!(actions.as_array().expect("actions").len(), 2);
    client.shutdown();
}

#[cfg(feature = "typed")]
#[test]
fn typed_server_handles_deep_actions_and_refreshes_open_imports() {
    let mut client = Client::new(
        "typed",
        json!({"capabilities":{}, "initializationOptions":{"typeCheck":"off"}}),
    );
    let config = client.root.join("xpx.toml");
    let select = format!("select = ['polars', '{RULE}']");
    fs::write(&config, format!("{select}\npython-version = '3.11'\n")).expect("initial config");
    let helper = client.root.join("helper.py");
    let disk = "frame = 42\n";
    fs::write(&helper, disk).expect("on-disk helper");
    client.uri = Url::from_file_path(&helper).expect("helper URI");
    let lazy = "import polars as pl\nframe = pl.LazyFrame()\n";
    assert_eq!(client.open(lazy), json!([]));
    let consumer = Url::from_file_path(client.root.join("consumer.py")).expect("consumer URI");
    let helper_uri = std::mem::replace(&mut client.uri, consumer);
    let source = format!(
        "{TEXT}import polars as pl\nfrom helper import frame\nfor _ in range(3):\n    frame.collect()\nx = 0{}\n",
        " + 1".repeat(2000)
    );
    let initial = client.open(&source);
    assert_eq!(initial[0]["code"], RULE);
    let actions = client.actions(&initial[0], "quickfix");
    assert_eq!(actions[0]["title"], format!("Fix {RULE}"));
    client.notify(
        "workspace/didChangeConfiguration",
        json!({"settings":{"xpx":{"typeCheck":"auto","unsafeFixes":true}}}),
    );
    let active = client.diagnostics(Some(1));
    assert_eq!(client.diagnostics_for(&helper_uri, Some(1)), json!([]));

    // The test probe lives only in the library test build. Once the production
    // rule is registered, exercise its actual published findings over stdio too.
    let collect = "polars/polars-collect-in-loop";
    let has_collect = xpx::registry::ALL_RULES
        .iter()
        .any(|rule| rule.id == collect);
    if has_collect {
        assert_eq!(active[1]["code"], collect);
        let actions = client.actions(&active[1], "quickfix");
        assert_eq!(actions[0]["title"], format!("Fix (unsafe) {collect}"));
        let all = client.actions(&active[1], "source.fixAll");
        let fixed = all[0]["edit"]["changes"][client.uri.as_str()][0]["newText"]
            .as_str()
            .expect("fixed source");
        assert!(fixed.contains("pl.collect_all("));
        assert!(fixed.contains("sigma=1"));
    }
    let consumer = std::mem::replace(&mut client.uri, helper_uri);
    for (version, text, expected) in [(2, disk, &initial), (3, lazy, &active)] {
        client.change(version, &json!([{"text":text}]));
        assert_eq!(client.diagnostics(Some(version)), json!([]));
        if has_collect {
            assert_eq!(client.diagnostics_for(&consumer, Some(1)), *expected);
        }
    }
    assert_eq!(fs::read_to_string(&helper).expect("unchanged disk"), disk);
    fs::write(
        &config,
        format!("{select}\npython-version = '3.12'\nignore = ['{RULE}']\n"),
    )
    .expect("reload config");
    client.notify(
        "textDocument/didSave",
        json!({"textDocument":{"uri": Url::from_file_path(&config).expect("config URI")}}),
    );
    let refreshed = client.diagnostics_for(&consumer, Some(1));
    assert_eq!(
        refreshed.as_array().expect("after reload"),
        &active.as_array().expect("initial findings")[1..]
    );
    assert_eq!(client.diagnostics(Some(3)), json!([]));
    // A malformed edit must hide stale evidence even when the file on disk
    // would produce a finding. A full replacement restores synchronization.
    fs::write(&helper, lazy).expect("stale disk version");
    let invalid = json!({"line":99,"character":0});
    client.change(
        4,
        &json!([{"range":{"start":invalid,"end":invalid},"text":"?"}]),
    );
    assert!(matches!(client.read(), Message::Notification(n) if n.method == "window/logMessage"));
    assert_eq!(client.diagnostics(Some(4)), json!([]));
    if has_collect {
        assert_eq!(client.diagnostics_for(&consumer, Some(1)), json!([]));
    }
    client.change(5, &json!([{"text":lazy}]));
    assert_eq!(client.diagnostics(Some(5)), json!([]));
    if has_collect {
        assert_eq!(client.diagnostics_for(&consumer, Some(1)), refreshed);
    }
    fs::write(&helper, disk).expect("revert disk version");
    client.notify(
        "textDocument/didClose",
        json!({"textDocument":{"uri":client.uri}}),
    );
    assert_eq!(client.diagnostics(None), json!([]));
    if has_collect {
        assert_eq!(client.diagnostics_for(&consumer, Some(1)), json!([]));
    }
    fs::write(&helper, lazy).expect("external edit");
    client.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes":[{"uri":client.uri,"type":2}]}),
    );
    if has_collect {
        assert_eq!(client.diagnostics_for(&consumer, Some(1)), refreshed);
    }
    client.shutdown();
}
