// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::common::TransportError;
use super::*;
use cairn_core::sort::{SortColumn, SortDirection, SortKey};
use cairn_protocol::message::{ClientRequest, Envelope};

#[test]
fn test_cli_args_custom_options() {
    let args = CliArgs::try_parse_from([
        "CairnCli",
        "my_query",
        "--status",
        "--json",
        "--max",
        "50",
        "--sort",
        "-size,+name",
        "--exclude-hidden",
        "--exclude-system",
        "--export-csv",
        "results.csv",
    ])
    .expect("parse custom args");

    assert_eq!(args.query, "my_query");
    assert!(args.status);
    assert!(args.json);
    assert_eq!(args.max, 50);
    assert_eq!(
        args.sort,
        SortSpec {
            keys: vec![
                SortKey::new(SortColumn::Size, SortDirection::Descending),
                SortKey::new(SortColumn::Name, SortDirection::Ascending),
            ]
        }
    );
    assert!(args.exclude_hidden);
    assert!(args.exclude_system);
    assert_eq!(args.export_csv, Some(PathBuf::from("results.csv")));
}

#[test]
fn cli_parses_platform_subcommands_and_rejects_invalid_volume_letter() {
    let args = CliArgs::try_parse_from(["CairnCli", "sources", "--json"]).expect("sources");
    assert!(args.json);
    assert!(matches!(args.command, Some(CliCommand::Sources)));

    let args = CliArgs::try_parse_from(["CairnCli", "add-folder", r"D:\Work"]).expect("add-folder");
    assert!(matches!(
        args.command,
        Some(CliCommand::AddFolder { ref path }) if path == r"D:\Work"
    ));

    let args =
        CliArgs::try_parse_from(["CairnCli", "remove-folder", r"D:\Work"]).expect("remove-folder");
    assert!(matches!(
        args.command,
        Some(CliCommand::RemoveFolder { ref path }) if path == r"D:\Work"
    ));

    let args = CliArgs::try_parse_from(["CairnCli", "rescan", "--volume", "c"]).expect("rescan");
    assert!(matches!(
        args.command,
        Some(CliCommand::Rescan { volume: Some('C') })
    ));
    assert!(
        CliArgs::try_parse_from(["CairnCli", "rescan", "--volume", "1"]).is_err(),
        "non-ASCII-letter volume must be refused at parse time"
    );

    let args =
        CliArgs::try_parse_from(["CairnCli", "rescan-source", "1000"]).expect("rescan-source");
    assert!(matches!(
        args.command,
        Some(CliCommand::RescanSource { source_id: 1000 })
    ));

    let args = CliArgs::try_parse_from(["CairnCli", "reload-config"]).expect("reload-config");
    assert!(matches!(args.command, Some(CliCommand::ReloadConfig)));

    let args = CliArgs::try_parse_from(["CairnCli", "property-index", "--enable"])
        .expect("property-index");
    assert!(matches!(
        args.command,
        Some(CliCommand::PropertyIndex {
            enable: true,
            disable: false
        })
    ));
    assert!(
        CliArgs::try_parse_from(["CairnCli", "property-index", "--enable", "--disable"]).is_err(),
        "--enable and --disable must conflict"
    );

    let args = CliArgs::try_parse_from([
        "CairnCli",
        "journal",
        "--after-seq",
        "42",
        "--limit",
        "25",
        "--json",
    ])
    .expect("journal");
    assert!(args.json);
    assert!(matches!(
        args.command,
        Some(CliCommand::Journal {
            after_seq: 42,
            limit: 25,
            enable: false,
            disable: false,
            export: None,
        })
    ));
}

#[test]
fn an_unknown_sort_column_is_refused_at_the_command_line() {
    assert!(
        CliArgs::try_parse_from(["CairnCli", "--sort", "bogus"]).is_err(),
        "an unknown column must be refused, not silently answered as name"
    );
}

#[test]
fn truncate_str_respects_utf8_boundaries_and_max_chars() {
    assert_eq!(truncate_str("hello", 10), "hello");
    assert_eq!(truncate_str("hello", 5), "hello");
    assert_eq!(truncate_str("hello world", 8), "hello...");
    assert_eq!(truncate_str("中文文档检索结果", 6), "中文文...");
    assert_eq!(truncate_str("abc", 2), "...");
}

#[test]
fn test_export_to_csv() {
    let temp = tempfile::tempdir().expect("tempdir");
    let csv_path = temp.path().join("out.csv");

    let rows = vec![
        cairn_protocol::message::FileRowData {
            flags: 0,
            name_highlights: vec![],
            path_highlights: vec![],
            snippets: vec!["line one".to_string(), "line two".to_string()],
            properties: Some(cairn_protocol::message::RecordPropertyData {
                length_ms: Some(12_500),
                author: Some("Alice".to_string()),
                tags: Some("finance;q1".to_string()),
                dimensions: Some((1920, 1080)),
                framerate_mfps: Some(29_970),
            }),
            frn: 100,
            name: "file1.txt".to_string(),
            path: r"C:\test\file1.txt".to_string(),
            size: 2048,
            modified_ts: 1600000000,
            created_ts: 1500000000,
            is_dir: false,
            source_id: cairn_protocol::message::SourceId(0),
        },
        cairn_protocol::message::FileRowData {
            flags: 0,
            name_highlights: vec![],
            path_highlights: vec![],
            snippets: vec![],
            properties: None,
            frn: 101,
            name: "subfolder".to_string(),
            path: r"C:\test\subfolder".to_string(),
            size: 0,
            modified_ts: 1600000100,
            created_ts: 1500000100,
            is_dir: true,
            source_id: cairn_protocol::message::SourceId(0),
        },
    ];

    let mut writer = create_csv_writer(&csv_path).expect("create csv writer");
    for row in &rows {
        write_csv_row(&mut writer, row).expect("write csv row");
    }
    writer.flush().expect("flush csv writer");

    let content = std::fs::read_to_string(&csv_path).expect("read csv");
    assert!(content.contains("Name,Path,Size,Modified,Created,IsDir,Snippets,LengthMs,Author,Tags,Dimensions,FramerateMfps"));
    assert!(content.contains(r"file1.txt,C:\test\file1.txt,2048,1600000000,1500000000,false,line one | line two,12500,Alice,finance;q1,1920x1080,29970"));
    assert!(content.contains(r"subfolder,C:\test\subfolder,0,1600000100,1500000100,true,,,,,,"));
}

fn make_row(frn: u64, name: &str, path: &str, size: u64) -> cairn_protocol::message::FileRowData {
    cairn_protocol::message::FileRowData {
        flags: 0,
        name_highlights: vec![],
        path_highlights: vec![],
        snippets: vec![],
        properties: None,
        frn,
        name: name.to_string(),
        path: path.to_string(),
        size,
        modified_ts: 1700000000,
        created_ts: 1600000000,
        is_dir: false,
        source_id: cairn_protocol::message::SourceId(0),
    }
}

#[derive(Default)]
struct StubTransport {
    connect_error: Option<String>,
    query_error: Option<String>,
    query_response: Option<Envelope<ResponsePayload>>,
    control_response: Option<Envelope<ResponsePayload>>,
    reload_response: Option<Result<(bool, String), TransportError>>,
    pages: Vec<(usize, Vec<cairn_protocol::message::FileRowData>)>,
    rows_echo_delta: usize,
    recorded_offsets: std::cell::RefCell<Vec<(usize, usize)>>,
    recorded_queries: std::cell::RefCell<Vec<(String, QueryDefaults, SortSpec)>>,
    recorded_controls: std::cell::RefCell<Vec<String>>,
}

impl StubTransport {
    fn check_err(&self) -> Result<(), TransportError> {
        if let Some(msg) = &self.connect_error {
            return Err(TransportError::Connect(msg.clone()));
        }
        if let Some(msg) = &self.query_error {
            return Err(TransportError::Request(msg.clone()));
        }
        Ok(())
    }
}

impl CliTransport for StubTransport {
    fn send(&self, req: ClientRequest) -> Result<Envelope<ResponsePayload>, TransportError> {
        match req {
            ClientRequest::GetStatus => {
                self.check_err()?;
                Ok(self.control_response.clone().unwrap_or(Envelope {
                    volumes: Vec::new(),
                    payload: ResponsePayload::StatusAck,
                }))
            }
            ClientRequest::Query {
                raw_query,
                defaults,
                sort_spec,
                ..
            } => {
                self.check_err()?;
                self.recorded_queries
                    .borrow_mut()
                    .push((raw_query, defaults, sort_spec));
                Ok(self.query_response.clone().expect("query_response"))
            }
            ClientRequest::GetRows {
                session_id,
                offset,
                limit,
            } => {
                self.recorded_offsets.borrow_mut().push((offset, limit));
                let rows = self
                    .pages
                    .iter()
                    .find(|(page_off, _)| *page_off == offset)
                    .map(|(_, rows)| rows.clone())
                    .unwrap_or_default();
                Ok(Envelope {
                    volumes: vec![],
                    payload: ResponsePayload::RowsResult {
                        session_id,
                        offset: offset + self.rows_echo_delta,
                        rows,
                    },
                })
            }
            ClientRequest::ReloadConfig => {
                self.check_err()?;
                self.recorded_controls
                    .borrow_mut()
                    .push("reload_config".into());
                match self.reload_response.clone().expect("reload_response") {
                    Ok((success, message)) => Ok(Envelope {
                        volumes: Vec::new(),
                        payload: ResponsePayload::ReloadConfigAck { success, message },
                    }),
                    Err(error) => Err(error),
                }
            }
            ClientRequest::GetSources
            | ClientRequest::AddFolderSource { .. }
            | ClientRequest::RemoveFolderSource { .. }
            | ClientRequest::Rescan { .. }
            | ClientRequest::RescanSource { .. }
            | ClientRequest::GetPropertyIndexStatus
            | ClientRequest::SetPropertyIndexEnabled { .. }
            | ClientRequest::GetIndexJournal { .. }
            | ClientRequest::SetIndexJournalEnabled { .. } => {
                self.check_err()?;
                let label = match &req {
                    ClientRequest::GetSources => "get_sources".to_string(),
                    ClientRequest::AddFolderSource { path } => {
                        format!("add_folder:{path}")
                    }
                    ClientRequest::RemoveFolderSource { path } => {
                        format!("remove_folder:{path}")
                    }
                    ClientRequest::Rescan { volume_id } => {
                        format!("rescan:{volume_id:?}")
                    }
                    ClientRequest::RescanSource { source_id } => {
                        format!("rescan_source:{}", source_id.0)
                    }
                    ClientRequest::GetPropertyIndexStatus => {
                        "get_property_index_status".to_string()
                    }
                    ClientRequest::SetPropertyIndexEnabled { enabled } => {
                        format!("set_property_index:{enabled}")
                    }
                    ClientRequest::GetIndexJournal { after_seq, limit } => {
                        format!("get_index_journal:{after_seq}:{limit}")
                    }
                    ClientRequest::SetIndexJournalEnabled { enabled } => {
                        format!("set_index_journal:{enabled}")
                    }
                    _ => unreachable!(),
                };
                self.recorded_controls.borrow_mut().push(label);
                Ok(self.control_response.clone().expect("control_response"))
            }
            other => panic!("unexpected stub request: {other:?}"),
        }
    }
}
#[test]
fn execute_cli_returns_exit_code_2_on_connect_failure() {
    let args = CliArgs::try_parse_from(["CairnCli", "hello"]).unwrap();
    let transport = StubTransport {
        connect_error: Some("pipe not found".to_string()),
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = execute_cli(args, &transport, &mut out, &mut err);
    assert_eq!(code, ExitCode::from(2));
    let err_text = String::from_utf8(err).unwrap();
    assert!(err_text.contains("Cannot connect to Cairn Service"));
    assert!(out.is_empty());
}

#[test]
fn execute_cli_returns_exit_code_1_on_request_error() {
    let args = CliArgs::try_parse_from(["CairnCli", "hello"]).unwrap();
    let transport_err = StubTransport {
        query_error: Some("timeout\u{1b}[2J".to_string()),
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    assert_eq!(
        execute_cli(args, &transport_err, &mut out, &mut err),
        ExitCode::from(1)
    );
    let stderr = String::from_utf8(err).unwrap();
    assert!(stderr.contains("Query failed: timeout [2J"), "{stderr}");
    assert!(
        !stderr.contains('\u{1b}'),
        "a service message must not pass control characters to the terminal: {stderr}"
    );
}

#[test]
fn execute_cli_streams_paginated_json_and_csv_with_cjk_escaping() {
    let page1 = vec![
        make_row(1, "alpha.txt", r"C:\dir\alpha.txt", 10),
        make_row(
            2,
            "报告, \"第一版\".docx",
            r"C:\中文 目录\报告, 第一版.docx",
            2048,
        ),
    ];
    let page2 = vec![
        make_row(3, "beta.rs", r"C:\dir\beta.rs", 30),
        make_row(4, "gamma.md", r"C:\dir\gamma.md", 40),
    ];
    let page3 = vec![make_row(5, "delta.log", r"C:\dir\delta.log", 50)];

    let mk_transport = || StubTransport {
        query_response: Some(Envelope {
            volumes: vec![],
            payload: ResponsePayload::QueryResult {
                query_id: 1,
                session_id: 77,
                total_matches: 5,
                total_bytes: 2178,
                first_page: page1.clone(),
                applied_sort: SortSpec::default(),
                degraded: None,
                index_cursor: cairn_protocol::message::IndexCursor::ZERO,
            },
        }),
        pages: vec![(2, page2.clone()), (5, page3.clone())],
        ..Default::default()
    };

    let json_args =
        CliArgs::try_parse_from(["CairnCli", "--json", "--max", "5", "report"]).unwrap();
    let transport = mk_transport();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = execute_cli(json_args, &transport, &mut out, &mut err);
    assert_eq!(code, ExitCode::SUCCESS);
    let decoded: Vec<cairn_protocol::message::FileRowData> =
        serde_json::from_slice(&out).expect("valid streamed JSON");
    assert_eq!(decoded.len(), 5);
    assert_eq!(decoded[1].name, "报告, \"第一版\".docx");
    assert_eq!(decoded[4].frn, 5);
    assert_eq!(*transport.recorded_offsets.borrow(), vec![(2, 3), (5, 1)]);

    let temp = tempfile::tempdir().unwrap();
    let csv_path = temp.path().join("paginated.csv");
    let csv_args = CliArgs::try_parse_from([
        "CairnCli",
        "--max",
        "5",
        "--export-csv",
        csv_path.to_str().unwrap(),
        "report",
    ])
    .unwrap();
    let transport = mk_transport();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = execute_cli(csv_args, &transport, &mut out, &mut err);
    assert_eq!(code, ExitCode::SUCCESS);
    assert!(
        String::from_utf8(out)
            .unwrap()
            .contains("Exported 5 results")
    );

    let mut reader = csv::Reader::from_path(&csv_path).unwrap();
    let records: Vec<csv::StringRecord> = reader.records().map(Result::unwrap).collect();
    assert_eq!(records.len(), 5);
    assert_eq!(&records[1][0], "报告, \"第一版\".docx");
    assert_eq!(&records[1][1], r"C:\中文 目录\报告, 第一版.docx");
    assert_eq!(&records[4][0], "delta.log");
}

struct FlushFailingWriter;

impl Write for FlushFailingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Err(std::io::Error::other("stdout is closed"))
    }
}

fn single_row_transport() -> StubTransport {
    StubTransport {
        query_response: Some(Envelope {
            volumes: vec![],
            payload: ResponsePayload::QueryResult {
                query_id: 1,
                session_id: 9,
                total_matches: 1,
                total_bytes: 10,
                first_page: vec![make_row(1, "alpha.txt", r"C:\dir\alpha.txt", 10)],
                applied_sort: SortSpec::default(),
                degraded: None,
                index_cursor: cairn_protocol::message::IndexCursor::ZERO,
            },
        }),
        ..Default::default()
    }
}

#[test]
fn execute_cli_turns_a_failed_text_flush_into_the_standard_error_exit() {
    let args = CliArgs::try_parse_from(["CairnCli", "hello"]).unwrap();
    let mut out = FlushFailingWriter;
    let mut err = Vec::new();
    assert_eq!(
        execute_cli(args, &single_row_transport(), &mut out, &mut err),
        ExitCode::from(1),
        "a closed stdout must not report success"
    );
    assert!(
        String::from_utf8(err)
            .unwrap()
            .contains("Failed to write output"),
        "the failure must be reported on the error stream"
    );
}

#[test]
fn execute_cli_reports_a_failed_json_tail_write_on_the_error_stream() {
    let args = CliArgs::try_parse_from(["CairnCli", "--json", "hello"]).unwrap();
    let mut out = FlushFailingWriter;
    let mut err = Vec::new();
    assert_eq!(
        execute_cli(args, &single_row_transport(), &mut out, &mut err),
        ExitCode::from(1),
        "a closed stdout must not report success for JSON output"
    );
    assert!(
        String::from_utf8(err).unwrap().contains("stdout is closed"),
        "the JSON path must name the write failure"
    );
}

#[test]
fn execute_cli_prints_snippets_properties_and_degraded_notice() {
    let mut row = make_row(9, "clip.mp4", r"D:\Media\clip.mp4", 10_240);
    row.snippets = vec!["matched transcript".to_string()];
    row.properties = Some(cairn_protocol::message::RecordPropertyData {
        length_ms: Some(95_000),
        author: Some("Director".to_string()),
        tags: Some("demo".to_string()),
        dimensions: Some((3840, 2160)),
        framerate_mfps: Some(60_000),
    });

    let args = CliArgs::try_parse_from([
        "CairnCli",
        "--sort",
        "-author,+name",
        "--exclude-hidden",
        "--exclude-system",
        "clip",
    ])
    .unwrap();
    let transport = StubTransport {
        query_response: Some(Envelope {
            volumes: vec![],
            payload: ResponsePayload::QueryResult {
                query_id: 1,
                session_id: 5,
                total_matches: 1,
                total_bytes: 10_240,
                first_page: vec![row],
                applied_sort: SortSpec::default(),
                degraded: Some(
                    cairn_protocol::message::QueryDegradedReason::PropertyIndexDisabled {
                        requested: vec![cairn_protocol::message::PropertyKind::Author],
                    },
                ),
                index_cursor: cairn_protocol::message::IndexCursor::ZERO,
            },
        }),
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    assert_eq!(
        execute_cli(args, &transport, &mut out, &mut err),
        ExitCode::SUCCESS
    );

    let recorded = transport.recorded_queries.borrow();
    assert_eq!(recorded.len(), 1);
    assert!(recorded[0].1.exclude_hidden);
    assert!(recorded[0].1.exclude_system);
    assert_eq!(recorded[0].2.keys.len(), 2);

    let err_text = String::from_utf8(err).unwrap();
    assert!(
        err_text.contains("author"),
        "degraded notice must mention requested property: {err_text}"
    );
    let out_text = String::from_utf8(out).unwrap();
    assert!(out_text.contains("matched transcript"));
    assert!(out_text.contains("Director"));
    assert!(out_text.contains("3840x2160"));
}

#[test]
fn execute_cli_dispatches_platform_subcommands_and_reports_refusals() {
    use cairn_protocol::message::SourceId;
    use cairn_protocol::status::{
        ContentIndexState, IndexJournalEntry, IndexJournalStatus, JournalChangeKind,
        PropertyIndexStatus, SourceKind, SourceStatusSummary, VolumeState,
    };

    let sample_source = SourceStatusSummary {
        source_id: SourceId(1_000),
        kind: SourceKind::Folder,
        root_path: r"D:\Work".to_string(),
        volume_guid: String::new(),
        status: VolumeState::Synced,
        indexed_count: 3,
        live_watch_enabled: true,
    };
    let transport = StubTransport {
        control_response: Some(Envelope {
            volumes: vec![],
            payload: ResponsePayload::SourcesResult {
                sources: vec![sample_source],
            },
        }),
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = execute_cli(
        CliArgs::try_parse_from(["CairnCli", "sources", "--json"]).unwrap(),
        &transport,
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::SUCCESS);
    let decoded: Vec<SourceStatusSummary> = serde_json::from_slice(&out).unwrap();
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].root_path, r"D:\Work");

    let denied_reload = StubTransport {
        reload_response: Some(Ok((false, "admin_only_query active".to_string()))),
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = execute_cli(
        CliArgs::try_parse_from(["CairnCli", "reload-config"]).unwrap(),
        &denied_reload,
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::from(1));
    assert!(
        String::from_utf8(err)
            .unwrap()
            .contains("admin_only_query active")
    );

    let journal_transport = StubTransport {
        control_response: Some(Envelope {
            volumes: vec![],
            payload: ResponsePayload::IndexJournalResult {
                status: IndexJournalStatus {
                    enabled: true,
                    entry_count: 1,
                    resident_bytes: 64,
                    max_entries: 200_000,
                    max_bytes: 33_554_432,
                    oldest_seq: 43,
                    newest_seq: 43,
                },
                entries: vec![IndexJournalEntry {
                    seq: 43,
                    timestamp_ts: 1_700_000_000,
                    source_id: SourceId(1_000),
                    frn: 8,
                    kind: JournalChangeKind::Modified,
                    path: r"D:\Work\notes.md".to_string(),
                    old_path: None,
                }],
            },
        }),
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = execute_cli(
        CliArgs::try_parse_from(["CairnCli", "journal", "--after-seq", "42", "--limit", "20"])
            .unwrap(),
        &journal_transport,
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::SUCCESS);
    assert!(
        String::from_utf8(out)
            .unwrap()
            .contains(r"D:\Work\notes.md")
    );

    let export_dir = tempfile::tempdir().unwrap();
    let export_path = export_dir.path().join("journal.json");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = execute_cli(
        CliArgs::try_parse_from([
            "CairnCli",
            "journal",
            "--export",
            export_path.to_str().unwrap(),
        ])
        .unwrap(),
        &journal_transport,
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::SUCCESS);
    let exported: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&export_path).unwrap()).unwrap();
    assert_eq!(exported["entries"][0]["path"], r"D:\Work\notes.md");

    let prop_transport = StubTransport {
        control_response: Some(Envelope {
            volumes: vec![],
            payload: ResponsePayload::PropertyIndexStatus {
                status: PropertyIndexStatus {
                    state: ContentIndexState::Ready,
                    enabled: true,
                    indexed_records: 5,
                    side_table_bytes: 256,
                    last_updated_ts: 1_700_000_000,
                },
            },
        }),
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = execute_cli(
        CliArgs::try_parse_from(["CairnCli", "property-index", "--enable"]).unwrap(),
        &prop_transport,
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::SUCCESS);
    assert!(String::from_utf8(out).unwrap().contains("ready"));
    assert_eq!(
        prop_transport.recorded_controls.borrow().as_slice(),
        &["set_property_index:true"]
    );

    let status_transport = StubTransport {
        control_response: Some(Envelope {
            volumes: vec![cairn_protocol::status::VolumeStatusSummary {
                drive_letter: 'C',
                status: VolumeState::Synced,
                indexed_count: 42,
                usn_enabled: true,
                volume_guid: String::new(),
            }],
            payload: ResponsePayload::StatusAck,
        }),
        ..Default::default()
    };
    let mut status_out = Vec::new();
    let mut status_err = Vec::new();
    let code = execute_cli(
        CliArgs::try_parse_from(["CairnCli", "--status", "--json"]).unwrap(),
        &status_transport,
        &mut status_out,
        &mut status_err,
    );
    assert_eq!(code, ExitCode::SUCCESS);
    let status_json: serde_json::Value = serde_json::from_slice(&status_out).unwrap();
    assert_eq!(status_json["volumes"][0]["drive_letter"], "C");
    assert_eq!(status_json["volumes"][0]["indexed_count"], 42);
}

#[test]
fn cli_parses_import_mft_subcommand_with_local_export() {
    let args = CliArgs::try_parse_from([
        "CairnCli",
        "import-mft",
        "image.mft",
        "--export-csv",
        "records.csv",
    ])
    .expect("import-mft");

    match args.command {
        Some(CliCommand::ImportMft { image, export_csv }) => {
            assert_eq!(image, PathBuf::from("image.mft"));
            assert_eq!(export_csv, Some(PathBuf::from("records.csv")));
        }
        other => panic!("expected import-mft, got {other:?}"),
    }
}

#[test]
fn import_mft_runs_locally_without_touching_the_transport() {
    let dir = tempfile::tempdir().expect("temp dir");
    let missing = dir.path().join("missing-image.bin");
    let transport = StubTransport::default();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = execute_cli(
        CliArgs::try_parse_from([
            "CairnCli".as_ref(),
            "import-mft".as_ref(),
            missing.as_os_str(),
        ])
        .unwrap(),
        &transport,
        &mut out,
        &mut err,
    );

    assert_eq!(code, ExitCode::from(1), "a missing image fails the import");
    let stderr = String::from_utf8(err).unwrap();
    assert!(stderr.contains("Error reading"), "{stderr}");
    assert!(
        transport.recorded_queries.borrow().is_empty()
            && transport.recorded_controls.borrow().is_empty(),
        "the offline import must not reach the service"
    );
}

#[test]
fn execute_cli_rejects_a_mismatched_query_echo() {
    let args = CliArgs::try_parse_from(["CairnCli", "report"]).unwrap();
    let transport = StubTransport {
        query_response: Some(Envelope {
            volumes: vec![],
            payload: ResponsePayload::QueryResult {
                query_id: 99,
                session_id: 77,
                total_matches: 0,
                total_bytes: 0,
                first_page: vec![],
                applied_sort: SortSpec::default(),
                degraded: None,
                index_cursor: cairn_protocol::message::IndexCursor::ZERO,
            },
        }),
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = execute_cli(args, &transport, &mut out, &mut err);
    assert_eq!(code, ExitCode::from(1), "a mismatched query_id must fail");
    assert!(
        String::from_utf8(err)
            .unwrap()
            .contains("Unexpected service response")
    );
}

#[test]
fn execute_cli_rejects_mismatched_paging_echoes() {
    let args = CliArgs::try_parse_from(["CairnCli", "--max", "2", "report"]).unwrap();
    let transport = StubTransport {
        query_response: Some(Envelope {
            volumes: vec![],
            payload: ResponsePayload::QueryResult {
                query_id: 1,
                session_id: 77,
                total_matches: 2,
                total_bytes: 0,
                first_page: vec![make_row(1, "a.txt", "C:\\a.txt", 1)],
                applied_sort: SortSpec::default(),
                degraded: None,
                index_cursor: cairn_protocol::message::IndexCursor::ZERO,
            },
        }),
        pages: vec![(1, vec![make_row(2, "b.txt", "C:\\b.txt", 1)])],
        rows_echo_delta: 1,
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = execute_cli(args, &transport, &mut out, &mut err);
    assert_eq!(
        code,
        ExitCode::from(1),
        "a mismatched paging offset must fail"
    );
}

#[test]
fn execute_cli_rejects_mismatched_rescan_echo() {
    let args = CliArgs::try_parse_from(["CairnCli", "rescan", "--volume", "c"]).unwrap();
    let transport = StubTransport {
        control_response: Some(Envelope {
            volumes: vec![],
            payload: ResponsePayload::RescanAck {
                volume_id: Some(9),
                success: true,
            },
        }),
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = execute_cli(args, &transport, &mut out, &mut err);
    assert_eq!(
        code,
        ExitCode::from(1),
        "a mismatched rescan volume must fail"
    );
    assert!(
        String::from_utf8(err)
            .unwrap()
            .contains("Unexpected service response")
    );
}

#[test]
fn execute_cli_rejects_mismatched_rescan_source_echo() {
    let args = CliArgs::try_parse_from(["CairnCli", "rescan-source", "1000"]).unwrap();
    let transport = StubTransport {
        control_response: Some(Envelope {
            volumes: vec![],
            payload: ResponsePayload::RescanSourceAck {
                source_id: cairn_core::property_store::SourceId(999),
                success: true,
            },
        }),
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = execute_cli(args, &transport, &mut out, &mut err);
    assert_eq!(
        code,
        ExitCode::from(1),
        "a mismatched rescan source must fail"
    );
    assert!(
        String::from_utf8(err)
            .unwrap()
            .contains("Unexpected service response")
    );
}
