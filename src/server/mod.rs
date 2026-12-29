//! Stdio language server. Only this loop owns the open buffers. A completed
//! job stays queued until we have processed changes and cancellations that
//! arrived during analysis, so stale edits and diagnostics never get sent.
mod actions;
mod document;

use std::collections::{BTreeMap, VecDeque};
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
use serde_json::Value;

use document::Document;

pub fn run() -> Result<()> {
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
    let mut session = Session {
        versioned: init.pointer("/capabilities/workspace/workspaceEdit/documentChanges")
            == Some(&Value::Bool(true)),
        unsafe_fixes: unsafe_setting(&init["initializationOptions"]).unwrap_or_default(),
        ..Session::default()
    };
    if init.pointer("/capabilities/workspace/didChangeWatchedFiles/dynamicRegistration")
        == Some(&Value::Bool(true))
    {
        let options = DidChangeWatchedFilesRegistrationOptions {
            watchers: vec![FileSystemWatcher {
                glob_pattern: "**/{xpx.toml,pyproject.toml}".to_owned().into(),
                kind: None,
            }],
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
    session.serve(&connection)?;
    drop(connection);
    threads.join()?;
    Ok(())
}

fn unsafe_setting(settings: &Value) -> Option<bool> {
    let settings = settings.get("settings").unwrap_or(settings);
    let settings = settings.get("xpx").unwrap_or(settings);
    settings
        .get("unsafeFixes")
        .or_else(|| settings.get("unsafe-fixes"))
        .and_then(Value::as_bool)
}

#[derive(Default)]
struct Session {
    docs: BTreeMap<Url, Document>,
    jobs: VecDeque<Job>,
    queue: ReqQueue<(), ()>,
    versioned: bool,
    unsafe_fixes: bool,
}

struct Job {
    uri: Url,
    request: Option<(RequestId, Query)>,
    ready: Option<Message>,
}

enum Query {
    Hover(lsp_types::Position),
    Actions(Box<CodeActionParams>),
}

impl Session {
    fn serve(&mut self, connection: &Connection) -> Result<()> {
        loop {
            let input = if self.jobs.is_empty() {
                let Ok(message) = connection.receiver.recv() else {
                    break;
                };
                Some(message)
            } else {
                // The stdio reader uses a rendezvous channel. Allow a short
                // burst of edits to coalesce before starting or sending work.
                connection
                    .receiver
                    .recv_timeout(Duration::from_millis(1))
                    .ok()
            };
            match input {
                Some(Message::Request(req)) => {
                    if req.method == request::Shutdown::METHOD {
                        while !self.jobs.is_empty() {
                            self.advance(connection)?;
                        }
                    }
                    if connection.handle_shutdown(&req)? {
                        break;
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
        Ok(())
    }

    fn enqueue(&mut self, connection: &Connection, req: Request) -> Result<()> {
        let query = match req.method.as_str() {
            request::HoverRequest::METHOD => {
                serde_json::from_value::<TextDocumentPositionParams>(req.params)
                    .map(|p| (p.text_document.uri, Query::Hover(p.position)))
            }
            request::CodeActionRequest::METHOD => {
                serde_json::from_value::<CodeActionParams>(req.params)
                    .map(|p| (p.text_document.uri.clone(), Query::Actions(Box::new(p))))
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
                self.jobs.push_back(Job {
                    uri,
                    request: Some((req.id, query)),
                    ready: None,
                });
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
        } else if let Some((id, query)) = &job.request {
            let doc = self.docs.get(&job.uri);
            let response = match query {
                Query::Hover(position) => {
                    Response::new_ok(id.clone(), doc.and_then(|d| d.hover(*position)))
                }
                Query::Actions(params) => Response::new_ok(
                    id.clone(),
                    doc.map(|d| actions::actions(d, params, self.versioned)),
                ),
            };
            job.ready = Some(response.into());
        } else if let Some(doc) = self.docs.get_mut(&job.uri) {
            let diagnostics = match doc.refresh(self.unsafe_fixes) {
                Ok(list) => list,
                Err(error) => {
                    log_error(connection, &error)?;
                    Vec::new()
                }
            };
            job.ready = Some(publish(job.uri.clone(), Some(doc.version), diagnostics));
        } else {
            self.jobs.pop_front();
        }
        Ok(())
    }

    fn invalidate(&mut self, connection: &Connection, uri: Option<&Url>) -> Result<()> {
        let mut stale = Vec::new();
        self.jobs.retain(|job| {
            if uri.is_some_and(|uri| *uri != job.uri) {
                return true;
            }
            if let Some((id, _)) = &job.request {
                self.queue.incoming.complete(id);
                // Both hover and code actions permit a null response.
                stale.push(Response::new_ok(id.clone(), ()));
            }
            false
        });
        for response in stale {
            connection.sender.send(response.into())?;
        }
        self.jobs.extend(
            self.docs
                .keys()
                .filter(|key| uri.is_none_or(|uri| uri == *key))
                .map(|uri| Job {
                    uri: uri.clone(),
                    request: None,
                    ready: None,
                }),
        );
        Ok(())
    }

    fn notify(&mut self, connection: &Connection, note: Notification) -> Result<()> {
        let uri = match note.method.as_str() {
            notification::DidOpenTextDocument::METHOD => {
                let item =
                    serde_json::from_value::<DidOpenTextDocumentParams>(note.params)?.text_document;
                if is_config(&item.uri) || item.language_id != "python" {
                    return Ok(());
                }
                let path = item
                    .uri
                    .to_file_path()
                    .unwrap_or_else(|()| "untitled.py".into());
                let doc = Document::new(path, item.version, item.text)?;
                self.docs.insert(item.uri.clone(), doc);
                item.uri
            }
            notification::DidChangeTextDocument::METHOD => {
                let params: DidChangeTextDocumentParams = serde_json::from_value(note.params)?;
                let id = params.text_document;
                let Some(doc) = self.docs.get_mut(&id.uri) else {
                    return Ok(());
                };
                if id.version <= doc.version {
                    return Ok(());
                }
                doc.change(id.version, params.content_changes)?;
                id.uri
            }
            notification::DidSaveTextDocument::METHOD => {
                let params: DidSaveTextDocumentParams = serde_json::from_value(note.params)?;
                let uri = params.text_document.uri;
                if is_config(&uri) {
                    return self.invalidate(connection, None);
                }
                if let Some(doc) = self.docs.get_mut(&uri)
                    && let Some(text) = params.text
                {
                    *doc = Document::new(doc.path.clone(), doc.version, text)?;
                }
                uri
            }
            notification::DidCloseTextDocument::METHOD => {
                let uri = serde_json::from_value::<DidCloseTextDocumentParams>(note.params)?
                    .text_document
                    .uri;
                if self.docs.remove(&uri).is_some() {
                    connection
                        .sender
                        .send(publish(uri.clone(), None, Vec::new()))?;
                }
                uri
            }
            notification::DidChangeWatchedFiles::METHOD => {
                let params: DidChangeWatchedFilesParams = serde_json::from_value(note.params)?;
                if params.changes.iter().any(|change| is_config(&change.uri)) {
                    self.invalidate(connection, None)?;
                }
                return Ok(());
            }
            notification::DidChangeConfiguration::METHOD => {
                let params: DidChangeConfigurationParams = serde_json::from_value(note.params)?;
                if let Some(value) = unsafe_setting(&params.settings) {
                    self.unsafe_fixes = value;
                }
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
        matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some("xpx.toml" | "pyproject.toml")
        )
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
