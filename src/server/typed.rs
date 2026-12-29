use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use clap::ValueEnum as _;
use lsp_types::Url;
use serde_json::Value;
use xpx::config::TypeCheckMode;
use xpx::types::overlay::OpenBuffers;

use super::Document;

#[derive(Default)]
pub(super) struct Typed {
    initial: TypeCheckMode,
    pub mode: TypeCheckMode,
    buffers: OnceLock<Arc<OpenBuffers>>,
}

fn setting(settings: &Value) -> Option<TypeCheckMode> {
    let settings = settings.get("xpx").unwrap_or(settings);
    let mode = settings
        .get("typeCheck")
        .or_else(|| settings.get("type-check"))?;
    TypeCheckMode::from_str(mode.as_str()?, false).ok()
}

pub(super) fn is_dependency(uri: &Url) -> bool {
    uri.to_file_path().is_ok_and(|path| {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("py") || ext.eq_ignore_ascii_case("pyi"))
            && !path.iter().any(|part| part == ".venv")
    })
}

impl Typed {
    pub fn new(options: &Value) -> Self {
        let initial = setting(options)
            .or_else(|| setting(&options["settings"]))
            .unwrap_or_default();
        Self {
            initial,
            mode: initial,
            buffers: OnceLock::new(),
        }
    }

    pub fn configure(&mut self, settings: &Value) {
        self.mode = setting(settings).unwrap_or(self.initial);
    }

    pub fn invalidate(&mut self) {
        self.buffers.take();
    }

    // Called by the engine only after its import gate admits a typed check.
    pub fn buffers(&self, docs: &BTreeMap<Url, Document>) -> Arc<OpenBuffers> {
        Arc::clone(
            self.buffers
                .get_or_init(|| Arc::new(docs.values().map(Document::buffer).collect())),
        )
    }
}

#[test]
fn type_check_settings_reset_to_initial_mode() {
    use serde_json::json;

    let mut typed = Typed::new(&json!({"settings":{"xpx":{"typeCheck":"off"}}}));
    assert_eq!(typed.mode, TypeCheckMode::Off);
    typed.configure(&json!({"xpx":{"typeCheck":"auto"}}));
    assert_eq!(typed.mode, TypeCheckMode::Auto);
    typed.configure(&json!({"xpx":{"type-check":"off"}}));
    assert_eq!(typed.mode, TypeCheckMode::Off);
    typed.configure(&json!({"type-check":"auto"}));
    assert_eq!(typed.mode, TypeCheckMode::Auto);
    typed.configure(&json!({}));
    assert_eq!(typed.mode, TypeCheckMode::Off);
    assert_eq!(Typed::new(&Value::Null).mode, TypeCheckMode::Auto);
}

#[test]
fn dependency_edit_replaces_pending_publication_and_cancels_stale_actions() {
    use lsp_server::{Connection, ErrorCode, Message, Request};
    use serde_json::json;

    let (server, client) = Connection::memory();
    let mut session = super::Session::default();
    let root = std::env::temp_dir();
    let consumer = Url::from_file_path(root.join("consumer.py")).expect("consumer URI");
    let helper = Url::from_file_path(root.join("helper.py")).expect("helper URI");
    for uri in [&consumer, &helper] {
        let doc =
            Document::new(uri.to_file_path().expect("path"), 1, String::new()).expect("document");
        session.docs.insert(uri.clone(), doc);
    }
    // A clean typed check still depends on imports. Simulate its publication
    // waiting for the next turn of the server loop.
    session
        .docs
        .get_mut(&consumer)
        .expect("consumer")
        .used_types = true;
    session.jobs.push_back(super::Job {
        uri: consumer.clone(),
        request: None,
        ready: Some(super::publish(consumer.clone(), Some(1), Vec::new())),
    });
    let cursor = json!({"line":0,"character":0});
    session
        .enqueue(
            &server,
            Request::new(
                1.into(),
                "textDocument/codeAction".into(),
                json!({
                    "textDocument":{"uri":consumer},
                    "range":{"start":cursor,"end":cursor},
                    "context":{"diagnostics":[]}
                }),
            ),
        )
        .expect("enqueue");
    session
        .change(
            &server,
            &json!({
                "textDocument":{"uri":helper,"version":2},
                "contentChanges":[{"text":"frame = 42"}]
            }),
        )
        .expect("change");
    let Message::Response(response) = client.receiver.try_recv().expect("cancel response") else {
        panic!("expected response")
    };
    assert_eq!(
        response.response_result.expect_err("stale action").code,
        ErrorCode::ContentModified as i32
    );
    assert_eq!(session.jobs.len(), 2);
    assert_eq!(session.jobs[0].uri, helper);
    assert_eq!(session.jobs[1].uri, consumer);
    assert!(
        session
            .jobs
            .iter()
            .all(|job| job.ready.is_none() && job.request.is_none())
    );
}

#[test]
fn watched_dependencies_refresh_only_typed_consumers_once() {
    use lsp_server::{Connection, Notification};
    use serde_json::json;

    let (server, _client) = Connection::memory();
    let mut session = super::Session::default();
    let root = std::env::temp_dir();
    let uri = |name| Url::from_file_path(root.join(name)).expect("file URI");
    for name in ["consumer.py", "other.py"] {
        let mut doc = Document::new(root.join(name), 1, String::new()).expect("document");
        doc.used_types = name == "consumer.py";
        session.docs.insert(uri(name), doc);
    }
    for (file, jobs) in [
        (".venv/lib/site.py", 0),
        ("other.py", 0),
        ("external.pyi", 1),
        ("helper.py", 1),
    ] {
        let change = json!({"uri":uri(file),"type":2});
        session
            .notify(
                &server,
                Notification::new(
                    "workspace/didChangeWatchedFiles".into(),
                    json!({"changes":[change, change]}),
                ),
            )
            .expect("watch");
        assert_eq!(session.jobs.len(), jobs);
        if jobs > 0 {
            assert_eq!(
                session.jobs.pop_front().expect("consumer").uri,
                uri("consumer.py")
            );
        }
    }
}

#[test]
fn interactive_queries_follow_their_edit_even_after_a_disk_change() {
    use lsp_server::{Connection, Notification, Request};
    use serde_json::json;

    let (server, _client) = Connection::memory();
    let mut session = super::Session::default();
    let root = std::env::temp_dir();
    let uri = |name| Url::from_file_path(root.join(name)).expect("file URI");
    let edited = uri("z.py");
    for name in ["a.py", "z.py", "idle.py"] {
        let mut doc = Document::new(root.join(name), 1, String::new()).expect("document");
        doc.used_types = name != "idle.py";
        session.docs.insert(uri(name), doc);
    }
    session.invalidate(&server, Some(&edited)).expect("edit");
    session
        .notify(
            &server,
            Notification::new(
                "workspace/didChangeWatchedFiles".into(),
                json!({"changes":[{"uri":uri("external.py"),"type":2}]}),
            ),
        )
        .expect("disk change");
    let cursor = json!({"line":0,"character":0});
    let hover = json!({"textDocument":{"uri":edited},"position":cursor});
    let actions = json!({"textDocument":{"uri":uri("idle.py")},
        "range":{"start":cursor,"end":cursor},"context":{"diagnostics":[]}});
    session
        .enqueue(
            &server,
            Request::new(1.into(), "textDocument/hover".into(), hover),
        )
        .expect("hover");
    session
        .enqueue(
            &server,
            Request::new(2.into(), "textDocument/codeAction".into(), actions),
        )
        .expect("actions");
    assert_eq!(session.jobs.len(), 4);
    assert_eq!(session.jobs[0].uri, edited);
    assert!(session.jobs[0].request.is_none());
    assert_eq!(session.jobs[1].request.as_ref().expect("hover").0, 1.into());
    assert_eq!(
        session.jobs[2].request.as_ref().expect("actions").0,
        2.into()
    );
    assert_eq!(session.jobs[3].uri, uri("a.py"));
}
