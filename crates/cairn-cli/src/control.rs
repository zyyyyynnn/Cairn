// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::common::{CliCommand, CliTransport, TransportError};
use super::format::{
    render_sources_response, sanitize_terminal, unexpected_response, write_io_result,
    write_json_output, write_json_success_output, write_transport_error,
};
use cairn_client::client::CairnClient;
use cairn_core::property_store::SourceId;
use cairn_protocol::message::{ClientRequest, Envelope, ResponsePayload};
use std::cell::{Ref, RefCell, RefMut};
use std::io::{BufWriter, Write};
use std::process::ExitCode;

#[derive(Default)]
pub(super) struct PipeCliTransport {
    runtime: RefCell<Option<tokio::runtime::Runtime>>,
    client: RefCell<Option<CairnClient>>,
}

impl PipeCliTransport {
    fn ensure_ready(
        &self,
    ) -> Result<(Ref<'_, tokio::runtime::Runtime>, RefMut<'_, CairnClient>), TransportError> {
        if self.runtime.borrow().is_none() {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()
                .map_err(|e| TransportError::Connect(e.to_string()))?;
            *self.runtime.borrow_mut() = Some(rt);
        }

        let rt = Ref::map(self.runtime.borrow(), |opt| opt.as_ref().unwrap());
        if self.client.borrow().is_none() {
            let client = rt
                .block_on(CairnClient::connect())
                .map_err(|e| TransportError::Connect(e.to_string()))?;
            *self.client.borrow_mut() = Some(client);
        }
        let client = RefMut::map(self.client.borrow_mut(), |opt| opt.as_mut().unwrap());
        Ok((rt, client))
    }
}

impl CliTransport for PipeCliTransport {
    fn send(&self, req: ClientRequest) -> Result<Envelope<ResponsePayload>, TransportError> {
        let (rt, mut client) = self.ensure_ready()?;
        rt.block_on(client.send_request(&req))
            .map_err(|e| TransportError::Request(e.to_string()))
    }
}

pub(super) fn execute_subcommand(
    command: CliCommand,
    json: bool,
    transport: &impl CliTransport,
    out: &mut impl Write,
    err: &mut impl Write,
) -> ExitCode {
    match command {
        CliCommand::ImportMft { image, export_csv } => {
            super::import_mft::run_import(&image, export_csv.as_deref(), json, out, err)
        }
        CliCommand::Sources | CliCommand::AddFolder { .. } | CliCommand::RemoveFolder { .. } => {
            let (context, req) = match &command {
                CliCommand::Sources => ("Error listing sources", ClientRequest::GetSources),
                CliCommand::AddFolder { path } => (
                    "Error adding folder source",
                    ClientRequest::AddFolderSource { path: path.clone() },
                ),
                CliCommand::RemoveFolder { path } => (
                    "Error removing folder source",
                    ClientRequest::RemoveFolderSource { path: path.clone() },
                ),
                _ => unreachable!(),
            };
            let env = match transport.send(req) {
                Ok(env) => env,
                Err(error) => return write_transport_error(err, context, error),
            };
            render_sources_response(env.payload, json, out, err)
        }
        CliCommand::Rescan { volume } => {
            let volume_id = volume.map(|letter| (letter as u8 - b'A') as u16);
            let env = match transport.send(ClientRequest::Rescan { volume_id }) {
                Ok(env) => env,
                Err(error) => return write_transport_error(err, "Error requesting rescan", error),
            };
            let ResponsePayload::RescanAck {
                volume_id: echoed_volume_id,
                success,
            } = env.payload
            else {
                return unexpected_response(err);
            };
            if echoed_volume_id != volume_id {
                return unexpected_response(err);
            }
            if json {
                return write_json_success_output(
                    &serde_json::json!({ "volume_id": volume_id, "success": success }),
                    success,
                    out,
                    err,
                );
            }
            if !success {
                let _ = writeln!(err, "Rescan request was refused or volume not found.");
                return ExitCode::from(1);
            }
            write_io_result(
                writeln!(out, "Rescan scheduled (volume_id={volume_id:?})."),
                err,
            )
        }
        CliCommand::RescanSource { source_id } => {
            let env = match transport.send(ClientRequest::RescanSource {
                source_id: SourceId(source_id),
            }) {
                Ok(env) => env,
                Err(error) => {
                    return write_transport_error(err, "Error requesting source rescan", error);
                }
            };
            let ResponsePayload::RescanSourceAck {
                source_id: echoed_source_id,
                success,
            } = env.payload
            else {
                return unexpected_response(err);
            };
            if echoed_source_id.0 != source_id {
                return unexpected_response(err);
            }
            if json {
                return write_json_success_output(
                    &serde_json::json!({ "source_id": source_id, "success": success }),
                    success,
                    out,
                    err,
                );
            }
            if !success {
                let _ = writeln!(err, "Source {source_id} was not found or cannot rescan.");
                return ExitCode::from(1);
            }
            write_io_result(
                writeln!(out, "Rescan scheduled for source {source_id}."),
                err,
            )
        }
        CliCommand::ReloadConfig => {
            let env = match transport.send(ClientRequest::ReloadConfig) {
                Ok(env) => env,
                Err(error) => {
                    return write_transport_error(err, "Error reloading config", error);
                }
            };
            let ResponsePayload::ReloadConfigAck { success, message } = env.payload else {
                return unexpected_response(err);
            };
            if json {
                return write_json_success_output(
                    &serde_json::json!({ "success": success, "message": message }),
                    success,
                    out,
                    err,
                );
            }
            if !success {
                let _ = writeln!(err, "Reload config failed: {}", sanitize_terminal(&message));
                return ExitCode::from(1);
            }
            write_io_result(writeln!(out, "{}", sanitize_terminal(&message)), err)
        }
        CliCommand::PropertyIndex { enable, disable } => {
            let req = if enable {
                ClientRequest::SetPropertyIndexEnabled { enabled: true }
            } else if disable {
                ClientRequest::SetPropertyIndexEnabled { enabled: false }
            } else {
                ClientRequest::GetPropertyIndexStatus
            };
            let env = match transport.send(req) {
                Ok(env) => env,
                Err(error) => {
                    return write_transport_error(err, "Error reading property index", error);
                }
            };
            let ResponsePayload::PropertyIndexStatus { status } = env.payload else {
                return unexpected_response(err);
            };
            if json {
                return write_json_output(&serde_json::json!(status), out, err);
            }
            let mut buf = BufWriter::new(out);
            let res = (|| -> std::io::Result<()> {
                writeln!(
                    buf,
                    "enabled={} state={} indexed_records={} side_table_bytes={} last_updated_ts={}",
                    status.enabled,
                    status.state.state_key(),
                    status.indexed_records,
                    status.side_table_bytes,
                    status.last_updated_ts
                )?;
                buf.flush()
            })();
            write_io_result(res, err)
        }
        CliCommand::Journal {
            after_seq,
            limit,
            enable,
            disable,
            export,
        } => {
            if enable || disable {
                let env = match transport
                    .send(ClientRequest::SetIndexJournalEnabled { enabled: enable })
                {
                    Ok(env) => env,
                    Err(error) => {
                        return write_transport_error(err, "Error updating index journal", error);
                    }
                };
                let ResponsePayload::IndexJournalStatus { status } = env.payload else {
                    return unexpected_response(err);
                };
                if json {
                    return write_json_output(&serde_json::json!(status), out, err);
                }
                return write_io_result(
                    writeln!(
                        out,
                        "enabled={} entry_count={} resident_bytes={} oldest_seq={} newest_seq={}",
                        status.enabled,
                        status.entry_count,
                        status.resident_bytes,
                        status.oldest_seq,
                        status.newest_seq
                    ),
                    err,
                );
            }
            if let Some(path) = export {
                let page_size = 10_000usize;
                let mut cursor = after_seq;
                let mut all_entries = Vec::new();
                let status = loop {
                    let env = match transport.send(ClientRequest::GetIndexJournal {
                        after_seq: cursor,
                        limit: page_size,
                    }) {
                        Ok(env) => env,
                        Err(error) => {
                            return write_transport_error(
                                err,
                                "Error reading index journal",
                                error,
                            );
                        }
                    };
                    let ResponsePayload::IndexJournalResult {
                        status: page_status,
                        entries,
                    } = env.payload
                    else {
                        return unexpected_response(err);
                    };
                    let fetched = entries.len();
                    let last_seq = entries.last().map(|entry| entry.seq);
                    all_entries.extend(entries);
                    if fetched < page_size || last_seq.is_none_or(|last_seq| last_seq <= cursor) {
                        break page_status;
                    }
                    cursor = last_seq.unwrap_or(cursor);
                };
                let document = serde_json::json!({ "status": status, "entries": all_entries });
                let encoded = match serde_json::to_vec_pretty(&document) {
                    Ok(encoded) => encoded,
                    Err(error) => {
                        let _ = writeln!(
                            err,
                            "Failed to encode journal export: {}",
                            sanitize_terminal(&error.to_string())
                        );
                        return ExitCode::from(1);
                    }
                };
                if let Err(error) = std::fs::write(&path, encoded) {
                    let _ = writeln!(
                        err,
                        "Failed to write journal export {}: {}",
                        sanitize_terminal(&path.display().to_string()),
                        sanitize_terminal(&error.to_string())
                    );
                    return ExitCode::from(1);
                }
                return write_io_result(
                    writeln!(
                        out,
                        "Exported {} journal entries to {}.",
                        all_entries.len(),
                        sanitize_terminal(&path.display().to_string())
                    ),
                    err,
                );
            }
            let env = match transport.send(ClientRequest::GetIndexJournal { after_seq, limit }) {
                Ok(env) => env,
                Err(error) => {
                    return write_transport_error(err, "Error reading index journal", error);
                }
            };
            let ResponsePayload::IndexJournalResult { status, entries } = env.payload else {
                return unexpected_response(err);
            };
            if json {
                return write_json_output(
                    &serde_json::json!({ "status": status, "entries": entries }),
                    out,
                    err,
                );
            }
            let mut buf = BufWriter::new(out);
            let res = (|| -> std::io::Result<()> {
                writeln!(
                    buf,
                    "Journal enabled={} entries={} (shown={}) seq={}..={}",
                    status.enabled,
                    status.entry_count,
                    entries.len(),
                    status.oldest_seq,
                    status.newest_seq
                )?;
                for entry in entries {
                    let path = sanitize_terminal(&entry.path);
                    let old_path = entry.old_path.as_deref().map(sanitize_terminal);
                    if let Some(old_path) = old_path {
                        writeln!(
                            buf,
                            "{:>8} {:<18} src={} frn={} {} <- {}",
                            entry.seq,
                            entry.kind.key(),
                            entry.source_id.0,
                            entry.frn,
                            path,
                            old_path
                        )?;
                    } else {
                        writeln!(
                            buf,
                            "{:>8} {:<18} src={} frn={} {}",
                            entry.seq,
                            entry.kind.key(),
                            entry.source_id.0,
                            entry.frn,
                            path
                        )?;
                    }
                }
                buf.flush()
            })();
            write_io_result(res, err)
        }
    }
}
