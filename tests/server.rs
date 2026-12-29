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
        let message = self.read();
        let Message::Notification(note) = message else {
            panic!("expected diagnostics, got {message:?}")
        };
        assert_eq!(note.method, "textDocument/publishDiagnostics", "{note:?}");
        assert_eq!(note.params["uri"], self.uri.as_str());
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
        self.request(
            5,
            "textDocument/codeAction",
            json!({
                "textDocument": {"uri": self.uri}, "range": diagnostic["range"],
                "context": {"diagnostics": [diagnostic], "only": [kind]}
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
    let actions = client.actions(d, "quickfix");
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
        json!({"settings":{"xpx":{"unsafeFixes":false}}}),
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
    let mut batch = Vec::new();
    for message in [
        Message::from(Request::new(
            4.into(),
            "textDocument/hover".into(),
            hover.clone(),
        )),
        Message::from(Notification::new("$/cancelRequest".into(), json!({"id":4}))),
    ] {
        message.write(&mut batch).expect("frame batch");
    }
    client
        .child
        .stdin
        .as_mut()
        .expect("piped stdin")
        .write_all(&batch)
        .expect("cancel request");
    assert_eq!(
        client.response(4).response_result.expect_err("cancel").code,
        -32800
    );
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
    // Split the emoji after a valid first edit. Neither edit may be committed.
    client.change(2, &json!([
        {"range":{"start":{"line":1,"character":17},"end":{"line":1,"character":19}},"text":"sigma"},
        {"range":{"start":{"line":1,"character":13},"end":{"line":1,"character":14}},"text":""}
    ]));
    let Message::Notification(error) = client.read() else {
        panic!("expected a recoverable error")
    };
    assert_eq!(error.method, "window/logMessage", "{error:?}");
    client.notify(
        "textDocument/didSave",
        json!({"textDocument":{"uri":client.uri}}),
    );
    assert_eq!(client.diagnostics(Some(1)), initial);
    client.change(4, &json!([{"text":"a = '🐍'; )\n"}]));
    let syntax = client.diagnostics(Some(4));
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
    for (version, argument) in [(2, "sd=1 + \\\n 2"), (4, "sd='''a\nb'''")] {
        let source = format!("import pymc as pm\npm.Normal('x', {argument})\n");
        client.change(version, &json!([{"text":source}]));
        let diagnostics = client.diagnostics(Some(version));
        assert_eq!(diagnostics[0]["code"], RULE);
        let actions = client.actions(&diagnostics[0], "quickfix");
        let edit = &actions[1]["edit"]["changes"][&uri][0];
        assert_eq!(edit["range"]["start"]["line"], 2);
        client.change(
            version + 1,
            &json!([{"range":edit["range"],"text":edit["newText"]}]),
        );
        assert_eq!(client.diagnostics(Some(version + 1)), json!([]));
    }
    client.shutdown();
}
