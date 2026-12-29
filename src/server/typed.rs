use std::collections::BTreeMap;
use std::sync::Arc;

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
    buffers: Option<Arc<OpenBuffers>>,
}

fn setting(settings: &Value) -> Option<TypeCheckMode> {
    let settings = settings.get("xpx").unwrap_or(settings);
    TypeCheckMode::from_str(settings.get("typeCheck")?.as_str()?, false).ok()
}

impl Typed {
    pub fn new(options: &Value) -> Self {
        let initial = setting(options)
            .or_else(|| setting(&options["settings"]))
            .unwrap_or_default();
        Self {
            initial,
            mode: initial,
            buffers: None,
        }
    }

    pub fn configure(&mut self, settings: &Value) {
        self.mode = setting(settings).unwrap_or(self.initial);
    }

    pub fn invalidate(&mut self) {
        self.buffers = None;
    }

    // Materialize only after a burst of edits has coalesced. The session owns
    // the snapshot, so no completed job can keep an old generation alive.
    pub fn buffers(&mut self, docs: &BTreeMap<Url, Document>) -> &Arc<OpenBuffers> {
        self.buffers.get_or_insert_with(|| {
            if self.mode == TypeCheckMode::Off {
                return Arc::default();
            }
            Arc::new(docs.values().filter_map(Document::buffer).collect())
        })
    }
}

#[test]
fn type_check_settings_reset_to_initial_mode() {
    use serde_json::json;

    let mut typed = Typed::new(&json!({"settings":{"xpx":{"typeCheck":"off"}}}));
    assert_eq!(typed.mode, TypeCheckMode::Off);
    typed.configure(&json!({"xpx":{"typeCheck":"auto"}}));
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
    assert_eq!(session.jobs[0].uri, consumer);
    assert_eq!(session.jobs[1].uri, helper);
    assert!(
        session
            .jobs
            .iter()
            .all(|job| job.ready.is_none() && job.request.is_none())
    );
}
