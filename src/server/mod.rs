//! Stdio language server. Only this loop owns the open buffers. A completed
//! job stays queued until we have processed changes and cancellations that
//! arrived during analysis, so stale edits and diagnostics never get sent.
mod actions;
mod document;
#[cfg(feature = "typed")]
mod typed;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Result;
use lsp_server::{
    Connection, ErrorCode, Message, Notification, ReqQueue, Request, RequestId, Response,
};
use lsp_types::notification::{self, Notification as _};
use lsp_types::request::{self, Request as _};
use lsp_types::{
    CancelParams, CodeActionKind, CodeActionOptions, CodeActionParams, Diagnostic,
    DidChangeConfigurationParams, DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
    DidChangeWatchedFilesRegistrationOptions, DidCloseTextDocumentParams,
    DidOpenTextDocumentParams, DidSaveTextDocumentParams, FileSystemWatcher,
    HoverProviderCapability, LogMessageParams, MessageType, NumberOrString, PositionEncodingKind,
    PublishDiagnosticsParams, Registration, RegistrationParams, ServerCapabilities,
    TextDocumentPositionParams, TextDocumentSyncKind, TextDocumentSyncOptions, Url,
};
use serde::Deserialize as _;
use serde_json::Value;

use document::Document;

const CONFIG_FILES: &[&str] = &[
    "xpx.toml",
    "pyproject.toml",
    "feature-engineering.json",
    "setup.cfg",
    "setup.py",
];

pub fn run() -> Result<ExitCode> {
    let (connection, threads) = Connection::stdio();
    let capabilities = ServerCapabilities {
        position_encoding: Some(PositionEncodingKind::UTF16),
        text_document_sync: Some(
            TextDocumentSyncOptions {
                open_close: Some(true),
                change: Some(TextDocumentSyncKind::INCREMENTAL),
                save: Some(true.into()),
                ..TextDocumentSyncOptions::default()
            }
            .into(),
        ),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        code_action_provider: Some(
            CodeActionOptions {
                code_action_kinds: Some(vec![CodeActionKind::QUICKFIX, actions::FIX_ALL]),
                ..CodeActionOptions::default()
            }
            .into(),
        ),
        ..ServerCapabilities::default()
    };
    let init = connection.initialize(serde_json::to_value(capabilities)?)?;
    let options = &init["initializationOptions"];
    let initial_unsafe_fixes = unsafe_setting(options)
        .or_else(|| unsafe_setting(&options["settings"]))
        .unwrap_or_default();
    let mut session = Session {
        #[cfg(feature = "typed")]
        typed: typed::Typed::new(options),
        roots: workspace_roots(&init),
        versioned: init.pointer("/capabilities/workspace/workspaceEdit/documentChanges")
            == Some(&Value::Bool(true)),
        initial_unsafe_fixes,
        unsafe_fixes: initial_unsafe_fixes,
        ..Session::default()
    };
    if init.pointer("/capabilities/workspace/didChangeWatchedFiles/dynamicRegistration")
        == Some(&Value::Bool(true))
    {
        let options = DidChangeWatchedFilesRegistrationOptions {
            watchers: vec![
                FileSystemWatcher {
                    glob_pattern: format!("**/{{{}}}", CONFIG_FILES.join(",")).into(),
                    kind: None,
                },
                #[cfg(feature = "typed")]
                FileSystemWatcher {
                    glob_pattern: "**/*.{py,pyi}".to_owned().into(),
                    kind: None,
                },
            ],
        };
        let request = session.queue.outgoing.register(
            request::RegisterCapability::METHOD.into(),
            RegistrationParams {
                registrations: vec![Registration {
                    id: "xpx-config".into(),
                    method: notification::DidChangeWatchedFiles::METHOD.into(),
                    register_options: Some(serde_json::to_value(options)?),
                }],
            },
            (),
        );
        connection.sender.send(request.into())?;
    }
    // Include quick-fix parsing and pure fallbacks in the stack guarantee.
    #[cfg(feature = "typed")]
    let status = xpx::types::build_ty_rayon_pool(1)?.install(|| session.serve(&connection))?;
    #[cfg(not(feature = "typed"))]
    let status = session.serve(&connection)?;
    drop(connection);
    threads.join()?;
    Ok(status)
}

fn workspace_roots(init: &Value) -> Vec<PathBuf> {
    let mut roots: Vec<_> = init["workspaceFolders"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|folder| &folder["uri"])
        .chain([&init["rootUri"]])
        .filter_map(|value| Url::deserialize(value).ok()?.to_file_path().ok())
        .collect();
    if roots.is_empty()
        && let Ok(cwd) = std::env::current_dir()
        && cwd.parent().is_some()
    {
        roots.push(cwd);
    }
    roots.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    roots
}

fn unsafe_setting(settings: &Value) -> Option<bool> {
    let settings = settings.get("xpx").unwrap_or(settings);
    settings
        .get("unsafeFixes")
        .or_else(|| settings.get("unsafe-fixes"))
        .and_then(Value::as_bool)
}

#[derive(Default)]
struct Session {
    #[cfg(feature = "typed")]
    typed: typed::Typed,
    roots: Vec<PathBuf>,
    docs: BTreeMap<Url, Document>,
    jobs: VecDeque<Job>,
    queue: ReqQueue<(), ()>,
    versioned: bool,
    architecture_warned: BTreeSet<PathBuf>,
    initial_unsafe_fixes: bool,
    unsafe_fixes: bool,
}

struct Job {
    uri: Url,
    request: Option<(RequestId, Query)>,
    ready: Option<Message>,
}

enum Query {
    Hover(lsp_types::Position),
    Actions(Box<actions::Actions>),
}

impl Session {
    fn serve(&mut self, connection: &Connection) -> Result<ExitCode> {
        loop {
            let input = if self.jobs.is_empty() {
                let Ok(message) = connection.receiver.recv() else {
                    break;
                };
                Some(message)
            } else {
                // The stdio reader uses a rendezvous channel. Allow a short
                // burst of edits to coalesce before starting or sending work.
                match connection.receiver.recv_timeout(Duration::from_millis(1)) {
                    Ok(message) => Some(message),
                    Err(error) if error.is_disconnected() => break,
                    Err(_) => None,
                }
            };
            match input {
                Some(Message::Request(req)) => {
                    if connection.handle_shutdown(&req)? {
                        return Ok(ExitCode::SUCCESS);
                    }
                    self.enqueue(connection, req)?;
                }
                Some(Message::Notification(note)) => {
                    if note.method == notification::Exit::METHOD {
                        break;
                    }
                    if let Err(error) = self.notify(connection, note) {
                        log_error(connection, &error)?;
                    }
                }
                Some(Message::Response(response)) => {
                    self.queue.outgoing.complete(response.id);
                }
                None => self.advance(connection)?,
            }
        }
        Ok(ExitCode::FAILURE)
    }

    fn enqueue(&mut self, connection: &Connection, req: Request) -> Result<()> {
        let query = match req.method.as_str() {
            request::HoverRequest::METHOD => {
                serde_json::from_value::<TextDocumentPositionParams>(req.params)
                    .map(|p| (p.text_document.uri, Query::Hover(p.position)))
            }
            request::CodeActionRequest::METHOD => {
                serde_json::from_value::<CodeActionParams>(req.params).map(|p| {
                    (
                        p.text_document.uri.clone(),
                        Query::Actions(Box::new(actions::Actions::new(p))),
                    )
                })
            }
            _ => {
                connection.sender.send(
                    Response::new_err(req.id, ErrorCode::MethodNotFound as i32, req.method).into(),
                )?;
                return Ok(());
            }
        };
        match query {
            Ok((uri, query)) => {
                self.queue.incoming.register(req.id.clone(), ());
                // Wait for this document and earlier requests, but don't
                // queue an interactive query behind unrelated consumers.
                #[cfg(feature = "typed")]
                let at = self
                    .jobs
                    .iter()
                    .rposition(|job| job.request.is_some() || job.uri == uri)
                    .map_or(0, |last| last + 1);
                let job = Job {
                    uri,
                    request: Some((req.id, query)),
                    ready: None,
                };
                #[cfg(feature = "typed")]
                self.jobs.insert(at, job);
                #[cfg(not(feature = "typed"))]
                self.jobs.push_back(job);
            }
            Err(error) => connection.sender.send(
                Response::new_err(req.id, ErrorCode::InvalidParams as i32, error.to_string())
                    .into(),
            )?,
        }
        Ok(())
    }

    fn advance(&mut self, connection: &Connection) -> Result<()> {
        let Some(job) = self.jobs.front_mut() else {
            return Ok(());
        };
        if let Some(message) = job.ready.take() {
            if let Message::Response(response) = &message {
                self.queue.incoming.complete(&response.id);
            }
            self.jobs.pop_front();
            connection.sender.send(message)?;
        } else if let Some((id, query)) = &mut job.request {
            let response = match (query, self.docs.get(&job.uri)) {
                (_, None) => Response::new_ok(id.clone(), ()),
                (Query::Hover(position), Some(doc)) => {
                    Response::new_ok(id.clone(), doc.hover(*position))
                }
                (Query::Actions(actions), Some(doc)) => {
                    let Some(result) = actions.advance(
                        doc,
                        self.versioned,
                        #[cfg(feature = "typed")]
                        &|| self.typed.buffers(&self.docs),
                    ) else {
                        return Ok(());
                    };
                    Response::new_ok(id.clone(), result)
                }
            };
            job.ready = Some(response.into());
        } else if let Some(doc) = self.docs.get_mut(&job.uri) {
            let version = doc.version;
            let prepared = doc.prepare(
                self.unsafe_fixes,
                &self.roots,
                #[cfg(feature = "typed")]
                self.typed.mode,
            );
            let diagnostics = prepared.and_then(|options| {
                let Some(options) = options else {
                    return Ok(Vec::new());
                };
                if let Some(message) = options
                    .config
                    .architecture_warning(&options.rule_set, options.type_check)
                    && self
                        .architecture_warned
                        .insert(options.config.project_root().to_path_buf())
                {
                    let params = LogMessageParams {
                        typ: MessageType::WARNING,
                        message: message.into(),
                    };
                    connection.sender.send(
                        Notification::new(notification::LogMessage::METHOD.into(), params).into(),
                    )?;
                }
                let result = self.docs[&job.uri].check(
                    &options,
                    #[cfg(feature = "typed")]
                    &|| self.typed.buffers(&self.docs),
                );
                self.docs
                    .get_mut(&job.uri)
                    .expect("document stays open during synchronous analysis")
                    .finish(options, result)
            });
            let diagnostics = match diagnostics {
                Ok(list) => list,
                Err(error) => {
                    log_error(connection, &error)?;
                    Vec::new()
                }
            };
            job.ready = Some(publish(job.uri.clone(), Some(version), diagnostics));
        } else {
            self.jobs.pop_front();
        }
        Ok(())
    }

    fn invalidate(&mut self, connection: &Connection, uri: Option<&Url>) -> Result<()> {
        if uri.is_none() {
            self.architecture_warned.clear();
            for doc in self.docs.values_mut() {
                doc.options = None;
            }
        }
        #[cfg(feature = "typed")]
        self.typed.invalidate();
        let affected = |key: &Url| {
            #[cfg(feature = "typed")]
            if self.docs.get(key).is_some_and(|doc| doc.used_types) {
                return true;
            }
            uri.is_none_or(|uri| uri == key)
        };
        // A disk change can supersede an edit's analysis while it is still
        // queued. Keep its place when rebuilding the consumer jobs.
        #[cfg(feature = "typed")]
        let priority = match uri {
            Some(key) if !self.docs.contains_key(key) => self
                .jobs
                .front()
                .filter(|job| job.request.is_none())
                .and_then(|job| self.docs.get_key_value(&job.uri))
                .map(|(key, _)| key),
            _ => uri,
        };
        #[cfg(not(feature = "typed"))]
        let priority = uri;
        let mut stale = Vec::new();
        self.jobs.retain(|job| {
            if !affected(&job.uri) {
                return true;
            }
            if let Some((id, _)) = &job.request {
                self.queue.incoming.complete(id);
                stale.push(Response::new_err(
                    id.clone(),
                    ErrorCode::ContentModified as i32,
                    "Document changed".into(),
                ));
            }
            false
        });
        for response in stale {
            connection.sender.send(response.into())?;
        }
        for key in self.docs.keys().filter(|key| affected(key)) {
            let job = Job {
                uri: key.clone(),
                request: None,
                ready: None,
            };
            // Publish the active edit before rechecking its consumers. Otherwise
            // each keystroke can cancel this refresh before it reaches the front.
            if Some(key) == priority {
                self.jobs.push_front(job);
            } else {
                self.jobs.push_back(job);
            }
        }
        Ok(())
    }

    fn change(&mut self, connection: &Connection, params: &Value) -> Result<()> {
        // Even a malformed range can carry a valid document ID. Losing that
        // change invalidates every subsequent delta against the old buffer.
        let (id, changes) = match DidChangeTextDocumentParams::deserialize(params) {
            Ok(p) => (p.text_document, Ok(p.content_changes)),
            Err(error) => (
                lsp_types::VersionedTextDocumentIdentifier::deserialize(&params["textDocument"])?,
                Err(error.into()),
            ),
        };
        let Some(doc) = self.docs.get_mut(&id.uri) else {
            return Ok(());
        };
        if id.version <= doc.version {
            return Ok(());
        }
        doc.version = id.version;
        if let Err(error) = changes.and_then(|edits| doc.change(edits)) {
            doc.desynchronize();
            log_error(connection, &error)?;
        }
        self.invalidate(connection, Some(&id.uri))
    }

    fn notify(&mut self, connection: &Connection, note: Notification) -> Result<()> {
        let uri = match note.method.as_str() {
            notification::DidOpenTextDocument::METHOD => {
                let item =
                    serde_json::from_value::<DidOpenTextDocumentParams>(note.params)?.text_document;
                if item.language_id != "python" || item.uri.scheme() != "file" {
                    return Ok(());
                }
                let Ok(path) = item.uri.to_file_path() else {
                    return Ok(());
                };
                let doc = Document::new(path, item.version, item.text)?;
                self.docs.insert(item.uri.clone(), doc);
                item.uri
            }
            notification::DidChangeTextDocument::METHOD => {
                return self.change(connection, &note.params);
            }
            notification::DidSaveTextDocument::METHOD => {
                let params: DidSaveTextDocumentParams = serde_json::from_value(note.params)?;
                let uri = params.text_document.uri;
                let Ok(path) = uri.to_file_path() else {
                    return Ok(());
                };
                let python = self.docs.contains_key(&uri)
                    || path.extension().is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("py") || ext.eq_ignore_ascii_case("pyi")
                    });
                let refresh_references = python
                    && self.docs.values().any(|doc| {
                        doc.options.as_ref().is_some_and(|options| {
                            options.config.has_filesystem_reference_config()
                                && path.starts_with(options.config.project_root())
                        })
                    });
                if let Some(doc) = self.docs.get_mut(&uri) {
                    doc.save(params.text)?;
                }
                if refresh_references || is_config(&uri) {
                    return self.invalidate(connection, None);
                }
                if !python {
                    return Ok(());
                }
                uri
            }
            notification::DidCloseTextDocument::METHOD => {
                let uri = serde_json::from_value::<DidCloseTextDocumentParams>(note.params)?
                    .text_document
                    .uri;
                if self.docs.remove(&uri).is_none() {
                    return Ok(());
                }
                connection
                    .sender
                    .send(publish(uri.clone(), None, Vec::new()))?;
                uri
            }
            notification::DidChangeWatchedFiles::METHOD => {
                let params: DidChangeWatchedFilesParams = serde_json::from_value(note.params)?;
                if params.changes.iter().any(|change| is_config(&change.uri)) {
                    return self.invalidate(connection, None);
                }
                #[cfg(feature = "typed")]
                if let Some(change) = params.changes.iter().find(|change| {
                    !self.docs.contains_key(&change.uri) && typed::is_dependency(&change.uri)
                }) {
                    // One invalidation covers the entire batch of disk changes.
                    return self.invalidate(connection, Some(&change.uri));
                }
                return Ok(());
            }
            notification::DidChangeConfiguration::METHOD => {
                let params: DidChangeConfigurationParams = serde_json::from_value(note.params)?;
                if params.settings.is_null() {
                    return Ok(());
                }
                #[cfg(feature = "typed")]
                self.typed.configure(&params.settings);
                self.unsafe_fixes =
                    unsafe_setting(&params.settings).unwrap_or(self.initial_unsafe_fixes);
                return self.invalidate(connection, None);
            }
            notification::Cancel::METHOD => {
                let params: CancelParams = serde_json::from_value(note.params)?;
                let id = match params.id {
                    NumberOrString::Number(n) => RequestId::from(n),
                    NumberOrString::String(s) => RequestId::from(s),
                };
                if let Some(response) = self.queue.incoming.cancel(id) {
                    self.jobs.retain(|job| {
                        job.request
                            .as_ref()
                            .is_none_or(|(id, _)| *id != response.id)
                    });
                    connection.sender.send(response.into())?;
                }
                return Ok(());
            }
            _ => return Ok(()),
        };
        self.invalidate(connection, Some(&uri))
    }
}

fn is_config(uri: &Url) -> bool {
    uri.to_file_path().is_ok_and(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| CONFIG_FILES.contains(&name))
    })
}

fn publish(uri: Url, version: Option<i32>, diagnostics: Vec<Diagnostic>) -> Message {
    Notification::new(
        notification::PublishDiagnostics::METHOD.into(),
        PublishDiagnosticsParams::new(uri, diagnostics, version),
    )
    .into()
}

fn log_error(connection: &Connection, error: &anyhow::Error) -> Result<()> {
    let params = LogMessageParams {
        typ: MessageType::ERROR,
        message: format!("{error:#}"),
    };
    connection
        .sender
        .send(Notification::new(notification::LogMessage::METHOD.into(), params).into())?;
    Ok(())
}
