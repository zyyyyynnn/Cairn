// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![forbid(unsafe_code)]

//! `CairnService.exe`: Windows background service host for Cairn.

use cairn_service::security::{ServiceDataLayout, default_service_data_root, prepare_data_layout};
use cairn_service::service;
use cairn_service::service_log::RotatingLogWriter;
use cairn_service::startup::ServiceRuntime;
use clap::Parser;
use tracing::info;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

const MAX_SERVICE_LOG_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Parser, Debug)]
#[command(name = cairn_protocol::SERVICE_NAME, about = "Cairn Service")]
struct Cli {
    #[arg(
        short,
        long,
        help = "Run as a standalone console process (for development and testing)"
    )]
    console: bool,
}

fn init_logging(console: bool, layout: Option<&ServiceDataLayout>) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));

    if !console && let Some(layout) = layout {
        match RotatingLogWriter::open(layout.logs_dir.join("service.log"), MAX_SERVICE_LOG_BYTES) {
            Ok(log_writer) => {
                tracing_subscriber::registry()
                    .with(filter)
                    .with(
                        tracing_subscriber::fmt::layer()
                            .with_ansi(false)
                            .with_writer(log_writer),
                    )
                    .init();
                return;
            }
            Err(err) => {
                eprintln!("CairnService: failed to initialize service file log: {err}");
            }
        }
    }

    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .init();
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Cli::parse();
    let layout_result = prepare_data_layout(&default_service_data_root());
    if let Err(err) = &layout_result {
        eprintln!("CairnService: failed to prepare service data layout: {err}");
    }
    init_logging(args.console, layout_result.as_ref().ok());

    service::initialize_query_runtime()?;

    if args.console {
        info!("Running Cairn Service in interactive console mode...");
        let layout =
            layout_result.map_err(|err| -> Box<dyn std::error::Error> { Box::new(err) })?;
        let rt = tokio::runtime::Runtime::new()?;
        let runtime = ServiceRuntime::build_over_layout(&layout)?;
        rt.block_on(async move {
            let shutdown = async {
                let _ = tokio::signal::ctrl_c().await;
                info!("Ctrl+C received, shutting down gracefully...");
            };
            runtime.run(shutdown).await
        })?;
    } else {
        #[cfg(windows)]
        {
            service::run_service_with_layout(layout_result.ok())?;
        }
    }

    Ok(())
}
