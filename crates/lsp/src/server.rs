//! The protocol: what is offered and where each message goes.
use crate::features::*;
use crate::text;
use crate::workspace::Workspace;
use lsp_server::{Connection, Message, Notification, Request, Response};
use lsp_types::*;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};

fn capabilities() -> ServerCapabilities {
    ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Kind(TextDocumentSyncKind::INCREMENTAL)),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        completion_provider: Some(CompletionOptions {
            trigger_characters: Some(vec![".".into()]),
            ..Default::default()
        }),
        signature_help_provider: Some(SignatureHelpOptions {
            trigger_characters: Some(vec!["(".into(), ",".into()]),
            ..Default::default()
        }),
        definition_provider: Some(OneOf::Left(true)),
        type_definition_provider: Some(TypeDefinitionProviderCapability::Simple(true)),
        implementation_provider: Some(ImplementationProviderCapability::Simple(true)),
        references_provider: Some(OneOf::Left(true)),
        document_highlight_provider: Some(OneOf::Left(true)),
        document_symbol_provider: Some(OneOf::Left(true)),
        workspace_symbol_provider: Some(OneOf::Left(true)),
        call_hierarchy_provider: Some(CallHierarchyServerCapability::Simple(true)),
        code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
        code_lens_provider: Some(CodeLensOptions { resolve_provider: Some(false) }),
        rename_provider: Some(OneOf::Right(RenameOptions {
            prepare_provider: Some(true),
            work_done_progress_options: Default::default(),
        })),
        document_formatting_provider: Some(OneOf::Left(true)),
        document_range_formatting_provider: Some(OneOf::Left(true)),
        document_on_type_formatting_provider: Some(DocumentOnTypeFormattingOptions {
            first_trigger_character: "}".into(),
            more_trigger_character: None,
        }),
        folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
        selection_range_provider: Some(SelectionRangeProviderCapability::Simple(true)),
        inlay_hint_provider: Some(OneOf::Left(true)),
        semantic_tokens_provider: Some(SemanticTokensServerCapabilities::SemanticTokensOptions(
            SemanticTokensOptions {
                legend: tokens::legend(),
                full: Some(SemanticTokensFullOptions::Bool(true)),
                range: Some(true),
                ..Default::default()
            },
        )),
        workspace: Some(WorkspaceServerCapabilities {
            file_operations: Some(WorkspaceFileOperationsServerCapabilities {
                will_rename: Some(FileOperationRegistrationOptions {
                    filters: vec![FileOperationFilter {
                        scheme: Some("file".into()),
                        pattern: FileOperationPattern { glob: "**/*.ray".into(), matches: None, options: None },
                    }],
                }),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// Serves one editor over standard input and output.
pub fn run() -> Result<(), String> {
    ray_project::remember_parses();
    let (connection, threads) = Connection::stdio();
    let mut capabilities = serde_json::to_value(capabilities()).map_err(|e| e.to_string())?;
    // `lsp-types` has no field for it.
    capabilities["typeHierarchyProvider"] = true.into();
    let client = connection.initialize(capabilities).map_err(|e| e.to_string())?;
    let client: InitializeParams = serde_json::from_value(client).map_err(|e| e.to_string())?;
    #[allow(deprecated)] // editors with one folder still send only this
    let folders = client.workspace_folders.into_iter().flatten().map(|f| f.uri).chain(client.root_uri);
    serve(&connection, folders.filter_map(|u| u.to_file_path().ok()).collect())?;
    drop(connection);
    threads.join().map_err(|e| e.to_string())
}

fn serve(connection: &Connection, folders: Vec<std::path::PathBuf>) -> Result<(), String> {
    let mut workspace = Workspace::default();
    workspace.folders = folders;
    let mut stale: Vec<Url> = Vec::new();
    let mut published: HashMap<Url, Vec<Diagnostic>> = HashMap::new();
    let mut waiting: VecDeque<Message> = VecDeque::new();
    loop {
        // Everything that already arrived is read before working, so that a
        // cancellation is seen before the request it cancels.
        if waiting.is_empty() {
            match connection.receiver.recv() {
                Ok(message) => waiting.push_back(message),
                Err(_) => return Ok(()),
            }
        }
        waiting.extend(connection.receiver.try_iter());
        match waiting.pop_front() {
            Some(Message::Request(request)) => {
                if connection.handle_shutdown(&request).map_err(|e| e.to_string())? {
                    return Ok(());
                }
                let response = if cancelled(&waiting, &request.id) {
                    let code = lsp_server::ErrorCode::RequestCanceled as i32;
                    Response::new_err(request.id, code, "cancelled".into())
                } else {
                    answer(&mut workspace, request)
                };
                connection.sender.send(Message::Response(response)).map_err(|e| e.to_string())?;
            }
            Some(Message::Notification(notification)) => notice(&mut workspace, notification, &mut stale),
            Some(Message::Response(_)) | None => {}
        }
        // While more keystrokes wait, their diagnostics would already be old.
        if waiting.is_empty() && connection.receiver.is_empty() {
            for uri in stale.drain(..) {
                for report in diagnostics::publish(&mut workspace, &uri) {
                    // Only what changed: a project may have hundreds of files.
                    let before = published.get(&report.uri);
                    if before == Some(&report.diagnostics)
                        || (before.is_none() && report.diagnostics.is_empty() && report.uri != uri)
                    {
                        continue;
                    }
                    published.insert(report.uri.clone(), report.diagnostics.clone());
                    let notification = Notification::new("textDocument/publishDiagnostics".into(), report);
                    connection.sender.send(Message::Notification(notification)).map_err(|e| e.to_string())?;
                }
            }
        }
    }
}

/// Whether the editor has already given up on a request.
fn cancelled(waiting: &VecDeque<Message>, id: &lsp_server::RequestId) -> bool {
    waiting.iter().any(|m| match m {
        Message::Notification(n) if n.method == "$/cancelRequest" => {
            serde_json::from_value::<lsp_server::RequestId>(n.params["id"].clone()).is_ok_and(|c| c == *id)
        }
        _ => false,
    })
}

fn notice(workspace: &mut Workspace, notification: Notification, stale: &mut Vec<Url>) {
    let params = notification.params;
    let mut touched = |uri: Url| {
        if !stale.contains(&uri) {
            stale.push(uri);
        }
    };
    match notification.method.as_str() {
        "textDocument/didOpen" => {
            if let Ok(p) = serde_json::from_value::<DidOpenTextDocumentParams>(params) {
                if let Ok(path) = p.text_document.uri.to_file_path() {
                    workspace.set(path, p.text_document.text);
                    touched(p.text_document.uri);
                }
            }
        }
        "textDocument/didChange" => {
            if let Ok(p) = serde_json::from_value::<DidChangeTextDocumentParams>(params) {
                if let Ok(path) = p.text_document.uri.to_file_path() {
                    let mut content = workspace.open.get(&path).cloned().unwrap_or_default();
                    for change in p.content_changes {
                        apply(&mut content, change);
                    }
                    workspace.set(path, content);
                    touched(p.text_document.uri);
                }
            }
        }
        "textDocument/didClose" => {
            if let Ok(p) = serde_json::from_value::<DidCloseTextDocumentParams>(params) {
                if let Ok(path) = p.text_document.uri.to_file_path() {
                    workspace.close(&path);
                }
            }
        }
        "textDocument/didSave" | "workspace/didChangeWatchedFiles" | "workspace/didRenameFiles" => {
            workspace.invalidate();
        }
        _ => {}
    }
}

/// One edit the editor made: a range, or the whole text.
fn apply(content: &mut String, change: TextDocumentContentChangeEvent) {
    match change.range {
        Some(range) => {
            let (start, end) = (text::offset(content, range.start), text::offset(content, range.end));
            content.replace_range(start..end.max(start), &change.text);
        }
        None => *content = change.text,
    }
}

/// Decodes the parameters, runs the feature and encodes its answer.
fn reply<P: DeserializeOwned, R: Serialize>(
    workspace: &mut Workspace,
    request: Request,
    feature: impl FnOnce(&mut Workspace, P) -> Result<R, String>,
) -> Response {
    let id = request.id.clone();
    let result = serde_json::from_value(request.params)
        .map_err(|e| e.to_string())
        .and_then(|params| feature(workspace, params))
        .and_then(|result| serde_json::to_value(result).map_err(|e| e.to_string()));
    match result {
        Ok(value) => Response { id, result: Some(value), error: None },
        Err(message) => Response::new_err(id, lsp_server::ErrorCode::RequestFailed as i32, message),
    }
}

fn answer(workspace: &mut Workspace, request: Request) -> Response {
    // A panic in one feature must not take the server, and the editor's state, with it.
    let id = request.id.clone();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dispatch(workspace, request)));
    outcome.unwrap_or_else(|_| {
        workspace.invalidate();
        Response::new_err(id, lsp_server::ErrorCode::InternalError as i32, "the server failed on this request".into())
    })
}

fn dispatch(workspace: &mut Workspace, request: Request) -> Response {
    let method = request.method.clone();
    let w = workspace;
    match method.as_str() {
        "textDocument/hover" => reply(w, request, hover::hover),
        "textDocument/completion" => reply(w, request, completion::complete),
        "textDocument/signatureHelp" => reply(w, request, signature::help),
        "textDocument/definition" => reply(w, request, navigation::definition),
        "textDocument/typeDefinition" => reply(w, request, navigation::type_definition),
        "textDocument/implementation" => reply(w, request, navigation::implementation),
        "textDocument/references" => reply(w, request, navigation::references),
        "textDocument/documentHighlight" => reply(w, request, navigation::highlights),
        "textDocument/documentSymbol" => reply(w, request, structure::document_symbols),
        "workspace/symbol" => reply(w, request, structure::workspace_symbols),
        "textDocument/foldingRange" => reply(w, request, structure::folding),
        "textDocument/selectionRange" => reply(w, request, structure::selection),
        "textDocument/prepareCallHierarchy" => reply(w, request, hierarchy::prepare),
        "callHierarchy/incomingCalls" => reply(w, request, hierarchy::incoming),
        "callHierarchy/outgoingCalls" => reply(w, request, hierarchy::outgoing),
        "textDocument/prepareTypeHierarchy" => reply(w, request, hierarchy::prepare_types),
        "typeHierarchy/supertypes" => reply(w, request, hierarchy::supertypes),
        "typeHierarchy/subtypes" => reply(w, request, hierarchy::subtypes),
        "textDocument/codeAction" => reply(w, request, actions::actions),
        "textDocument/codeLens" => reply(w, request, lens::lenses),
        "textDocument/prepareRename" => reply(w, request, rename::prepare),
        "textDocument/rename" => reply(w, request, rename::rename),
        "workspace/willRenameFiles" => reply(w, request, rename::files),
        "textDocument/formatting" => reply(w, request, format::document),
        "textDocument/rangeFormatting" => reply(w, request, format::range),
        "textDocument/onTypeFormatting" => reply(w, request, format::on_type),
        "textDocument/inlayHint" => reply(w, request, hints::hints),
        "textDocument/semanticTokens/full" => reply(w, request, tokens::full),
        "textDocument/semanticTokens/range" => reply(w, request, tokens::range),
        _ => Response::new_err(request.id, lsp_server::ErrorCode::MethodNotFound as i32, "not supported".into()),
    }
}
