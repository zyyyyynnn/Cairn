// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! IPC background task orchestration: connection monitoring, explicit service start, and scoped
//! configuration submission.

use crate::app::CairnApp;
use crate::search::ResultSetChange;
use crate::service::config_submission::{
    self, IndexScopeChange, SubmissionOutcome, SubmissionState,
};
use crate::service::service_issue::{ServiceIssue, should_try_silent_start};
use cairn_client::client::ClientError;
use cairn_protocol::message::{Envelope, ResponsePayload};
use cairn_protocol::status::{ContentIndexState, VolumeStatusSummary};
use gpui_kit::gpui::{AsyncApp, Context};
use std::sync::LazyLock;
use std::time::Duration;

const SUBSYSTEM_BACKFILL_POLL_INTERVAL: Duration = Duration::from_millis(700);

pub fn get_tokio_runtime() -> &'static tokio::runtime::Runtime {
    static RT: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(4)
            .enable_all()
            .build()
            .expect("Failed to initialize Tokio runtime")
    });
    &RT
}

async fn wait_for_service_pipe(
    session: &cairn_client::ServiceSession,
) -> (Result<Vec<VolumeStatusSummary>, ClientError>, bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if let Ok(envelope) = session.get_status().await {
            return (Ok(envelope.volumes), true);
        }
    }
    let installed =
        tokio::task::spawn_blocking(crate::service::service_control::service_is_installed)
            .await
            .unwrap_or(false);
    (
        Err(ClientError::ConnectFailed(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            "Service did not answer after starting",
        ))),
        installed,
    )
}

fn finish_subsystem_load<S>(
    state: &mut crate::service::SubsystemState<S>,
    generation: u64,
    result: Option<Result<Envelope<ResponsePayload>, ClientError>>,
    task_label: &str,
    extract: impl FnOnce(ResponsePayload) -> Result<S, String>,
) -> Option<bool> {
    match result {
        Some(Ok(envelope)) => match extract(envelope.payload) {
            Ok(value) => state
                .finish_load_if_current(generation, value)
                .then_some(true),
            Err(msg) => {
                tracing::warn!(task = task_label, error = %msg, "service request failed");
                state.fail_load_if_current(generation, msg).then_some(false)
            }
        },
        Some(Err(err)) => {
            tracing::warn!(task = task_label, error = %err, "service request failed");
            state
                .fail_load_if_current(generation, err.to_string())
                .then_some(false)
        }
        None => {
            tracing::warn!(task = task_label, "service request stopped");
            state
                .fail_load_if_current(generation, format!("{task_label} task stopped"))
                .then_some(false)
        }
    }
}

impl CairnApp {
    pub fn check_service_connection(&mut self, cx: &mut Context<'_, Self>) {
        if self.service.active_probe.is_some() {
            return;
        }
        let runtime = get_tokio_runtime();
        let session = self.service.session.clone();
        let probe_gen = self.service.next_probe_generation();
        self.service.active_probe = Some(probe_gen);
        self.service.connection.set_probing(true);
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let (tx, rx) = tokio::sync::oneshot::channel();
            crate::shell::perf::mark("probe start");
            runtime.spawn(async move {
                let started = std::time::Instant::now();
                let res = session.get_status().await;
                let outcome = match &res {
                    Ok(_) => "ok",
                    Err(_) => "failed",
                };
                crate::shell::perf::mark(&format!(
                    "probe {outcome} {:.3}ms",
                    started.elapsed().as_secs_f64() * 1000.0
                ));
                let _ = tx.send(res);
            });

            let outcome = rx.await;
            let _ = this.update(cx, |this: &mut CairnApp, cx| {
                if this.service.active_probe == Some(probe_gen) {
                    this.service.active_probe = None;
                }
                if this.service.probe_generation != probe_gen {
                    return;
                }
                this.service.connection.set_probing(false);
                match outcome {
                    Ok(Ok(envelope)) => {
                        this.apply_service_connected(envelope.volumes, cx);
                    }
                    Ok(Err(e)) => {
                        let issue = ServiceIssue::from_client_error(&e);
                        let installed = this.service.connection.is_installed();
                        let attempted = this.service.connection.silent_start_attempted();
                        this.service
                            .connection
                            .mark_disconnected(installed, issue, false, attempted);
                        this.handle_probe_failure(probe_gen, issue, cx);
                    }
                    Err(e) => {
                        tracing::warn!("Cairn connection probe task lost: {e}");
                        this.service.connection.mark_lost_running();
                        this.handle_probe_failure(probe_gen, ServiceIssue::NotRunning, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn apply_service_connected(
        &mut self,
        volumes: Vec<VolumeStatusSummary>,
        cx: &mut Context<'_, Self>,
    ) {
        self.service.connection.mark_connected();
        self.apply_volume_statuses(volumes, cx);
        self.reconcile_index_watch(cx);
        if !self.location_profile().is_local_listing {
            self.request_result_set(ResultSetChange::Probe, cx);
        }
        self.refresh_content_status(cx);
        self.refresh_property_index_status(cx);
        self.refresh_index_journal_status(cx);
        self.refresh_sources(cx);
    }

    fn handle_probe_failure(
        &mut self,
        probe_gen: u64,
        issue: ServiceIssue,
        cx: &mut Context<'_, Self>,
    ) {
        if self.service.probe_generation != probe_gen {
            return;
        }
        if issue != ServiceIssue::NotRunning {
            let installed = self.service.connection.is_installed();
            let probing = self.service.connection.is_probing();
            let attempted = self.service.connection.silent_start_attempted();
            self.service
                .connection
                .mark_disconnected(installed, issue, probing, attempted);
            cx.notify();
            return;
        }
        let try_silent = !self.service.connection.silent_start_attempted();
        let installed = self.service.connection.is_installed();
        self.service.active_probe = Some(probe_gen);
        self.service
            .connection
            .mark_disconnected(installed, ServiceIssue::NotRunning, true, true);
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let (tx, rx) = tokio::sync::oneshot::channel();
            get_tokio_runtime().spawn_blocking(move || {
                let installed = crate::service::service_control::service_is_installed();
                let resolved_issue = if installed {
                    ServiceIssue::NotRunning
                } else {
                    ServiceIssue::NotInstalled
                };
                let silent_started = should_try_silent_start(resolved_issue, !try_silent)
                    && crate::service::service_control::try_start_installed_service().is_ok();
                let _ = tx.send((installed, silent_started));
            });
            let (installed, silent_started) = rx.await.unwrap_or((false, false));
            let _ = this.update(cx, |this: &mut CairnApp, cx| {
                if this.service.active_probe == Some(probe_gen) {
                    this.service.active_probe = None;
                }
                if this.service.probe_generation != probe_gen {
                    return;
                }
                this.service.connection.set_probing(false);
                if silent_started {
                    this.poll_service_until_ready(cx);
                    return;
                }
                let issue = if installed {
                    ServiceIssue::NotRunning
                } else {
                    ServiceIssue::NotInstalled
                };
                this.service
                    .connection
                    .mark_disconnected(installed, issue, false, true);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn retry_service_connection(&mut self, cx: &mut Context<'_, Self>) {
        if self.service.active_probe.is_some() {
            return;
        }
        self.check_service_connection(cx);
        cx.notify();
    }

    pub fn start_service(&mut self, cx: &mut Context<'_, Self>) {
        if self.service.active_probe.is_some() {
            return;
        }
        let probe_gen = self.service.next_probe_generation();
        self.service.active_probe = Some(probe_gen);
        self.service.connection.set_probing(true);
        cx.notify();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let (tx, rx) = tokio::sync::oneshot::channel();
            get_tokio_runtime().spawn_blocking(move || {
                let _ = tx.send(crate::service::service_control::service_is_installed());
            });
            let installed = rx.await.unwrap_or(false);
            let _ = this.update(cx, |this: &mut CairnApp, cx| {
                if this.service.active_probe == Some(probe_gen) {
                    this.service.active_probe = None;
                }
                if this.service.probe_generation != probe_gen {
                    return;
                }
                if !installed {
                    let attempted = this.service.connection.silent_start_attempted();
                    this.service.connection.mark_disconnected(
                        false,
                        ServiceIssue::NotInstalled,
                        false,
                        attempted,
                    );
                    cx.notify();
                    return;
                }
                this.launch_elevated_service_then_poll(cx);
            });
        })
        .detach();
    }

    fn launch_elevated_service_then_poll(&mut self, cx: &mut Context<'_, Self>) {
        self.spawn_service_connection_task(cx, move |session| async move {
            let launched = tokio::task::spawn_blocking(
                crate::service::service_control::start_service_elevated,
            )
            .await;
            if !matches!(launched, Ok(Ok(()))) {
                let installed = tokio::task::spawn_blocking(
                    crate::service::service_control::service_is_installed,
                )
                .await
                .unwrap_or(false);
                return (
                    Err(ClientError::ConnectFailed(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "Service start was cancelled or refused",
                    ))),
                    installed,
                );
            }
            wait_for_service_pipe(&session).await
        });
    }

    fn poll_service_until_ready(&mut self, cx: &mut Context<'_, Self>) {
        self.spawn_service_connection_task(cx, |session| async move {
            wait_for_service_pipe(&session).await
        });
    }

    fn spawn_service_connection_task<F, Fut>(&mut self, cx: &mut Context<'_, Self>, work: F)
    where
        F: FnOnce(cairn_client::ServiceSession) -> Fut + Send + 'static,
        Fut:
            Future<Output = (Result<Vec<VolumeStatusSummary>, ClientError>, bool)> + Send + 'static,
    {
        let probe_gen = self.service.next_probe_generation();
        self.service.active_probe = Some(probe_gen);
        self.service.connection.set_probing(true);
        cx.notify();

        let runtime = get_tokio_runtime();
        let session = self.service.session.clone();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let (tx, rx) = tokio::sync::oneshot::channel();
            runtime.spawn(async move {
                let _ = tx.send(work(session).await);
            });

            let outcome = rx.await;
            let _ = this.update(cx, |this: &mut CairnApp, cx| {
                if this.service.active_probe == Some(probe_gen) {
                    this.service.active_probe = None;
                }
                if this.service.probe_generation != probe_gen {
                    return;
                }
                this.service.connection.set_probing(false);
                match outcome {
                    Ok((Ok(volumes), _)) => {
                        this.apply_service_connected(volumes, cx);
                    }
                    Ok((Err(_), installed)) => {
                        let issue = if installed {
                            ServiceIssue::NotRunning
                        } else {
                            ServiceIssue::NotInstalled
                        };
                        let attempted = this.service.connection.silent_start_attempted();
                        this.service
                            .connection
                            .mark_disconnected(installed, issue, false, attempted);
                    }
                    Err(_) => {
                        this.service.connection.mark_lost_running();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn spawn_service_task<T, Fut, OnDone>(
        &mut self,
        cx: &mut Context<'_, Self>,
        work: impl FnOnce(cairn_client::ServiceSession) -> Fut + Send + 'static,
        on_done: OnDone,
    ) where
        T: Send + 'static,
        Fut: Future<Output = T> + Send + 'static,
        OnDone: FnOnce(&mut CairnApp, Option<T>, &mut Context<'_, Self>) + 'static,
    {
        let session = self.service.session.clone();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let (tx, rx) = tokio::sync::oneshot::channel();
            get_tokio_runtime().spawn(async move {
                let _ = tx.send(work(session).await);
            });
            let result = rx.await.ok();
            let _ = this.update(cx, |this: &mut CairnApp, cx| {
                on_done(this, result, cx);
            });
        })
        .detach();
    }

    pub(crate) fn schedule_delayed_refresh(
        &mut self,
        cx: &mut Context<'_, Self>,
        refresh: fn(&mut CairnApp, &mut Context<'_, Self>),
    ) {
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(SUBSYSTEM_BACKFILL_POLL_INTERVAL)
                .await;
            let _ = this.update(cx, |this: &mut CairnApp, cx| {
                if this.service_polling_allowed() {
                    refresh(this, cx);
                }
            });
        })
        .detach();
    }

    pub fn refresh_content_status(&mut self, cx: &mut Context<'_, Self>) {
        let Some(generation) = self.service.content.begin_load() else {
            return;
        };
        self.spawn_service_task(
            cx,
            |session| async move { session.get_content_index_status().await },
            move |this, result, cx| {
                let Some(ok) = finish_subsystem_load(
                    &mut this.service.content,
                    generation,
                    result,
                    "content-index status",
                    |payload| match payload {
                        ResponsePayload::ContentIndexStatus { status } => Ok(status),
                        _ => Err("the service answered with a different payload".to_string()),
                    },
                ) else {
                    return;
                };
                let follow_up = ok
                    && matches!(
                        this.service.content.value.state,
                        ContentIndexState::Backfilling { .. }
                    );
                this.repaint_shell_and_overlays(cx);
                if follow_up {
                    this.schedule_delayed_refresh(cx, Self::refresh_content_status);
                }
            },
        );
    }

    pub fn set_content_index_enabled(&mut self, enabled: bool, cx: &mut Context<'_, Self>) {
        let Some(_action_gen) = self.service.content.begin_action() else {
            return;
        };
        self.repaint_shell_and_overlays(cx);

        let session = self.service.session.clone();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let (tx, rx) = tokio::sync::oneshot::channel();
            get_tokio_runtime().spawn(async move {
                let outcome: Result<(), String> =
                    async {
                        let state = config_submission::submit_index_scope(
                            &session,
                            IndexScopeChange::SetContentIndex { enabled },
                        )
                        .await;
                        match state {
                            SubmissionState::Finished {
                                outcome: SubmissionOutcome::Applied,
                                ..
                            } => Ok(()),
                            SubmissionState::Finished { detail, .. } => Err(detail
                                .unwrap_or_else(|| "the service rejected the change".to_string())),
                        }
                    }
                    .await;
                let _ = tx.send(outcome);
            });

            let outcome = rx.await;
            this.update(cx, |this: &mut CairnApp, cx| {
                let result = match outcome {
                    Ok(value) => value,
                    Err(panic) => Err(format!("the content-index action task stopped: {panic}")),
                };
                match result {
                    Ok(()) => {
                        let _ = this.service.content.finish_action_ok();
                        this.refresh_if_active(cx, Self::refresh_content_status);
                        if this.has_query() {
                            this.refresh_if_active(cx, Self::refresh_results);
                        }
                    }
                    Err(err) => {
                        tracing::warn!("content index action failed: {err}");
                        if this.service.content.finish_action_err(err) {
                            this.schedule_delayed_refresh(cx, Self::refresh_content_status);
                        }
                    }
                }
                this.repaint_shell_and_overlays(cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn refresh_property_index_status(&mut self, cx: &mut Context<'_, Self>) {
        let Some(generation) = self.service.property.begin_load() else {
            return;
        };
        self.spawn_service_task(
            cx,
            |session| async move { session.get_property_index_status().await },
            move |this, result, cx| {
                let Some(ok) = finish_subsystem_load(
                    &mut this.service.property,
                    generation,
                    result,
                    "property index status",
                    |payload| match payload {
                        ResponsePayload::PropertyIndexStatus { status } => Ok(status),
                        _ => Err("unexpected property index status payload".to_string()),
                    },
                ) else {
                    return;
                };
                let follow_up = ok
                    && matches!(
                        this.service.property.value.state,
                        ContentIndexState::Backfilling { .. }
                    );
                this.repaint_shell_and_overlays(cx);
                if follow_up {
                    this.schedule_delayed_refresh(cx, Self::refresh_property_index_status);
                }
            },
        );
    }

    pub fn refresh_index_journal_status(&mut self, cx: &mut Context<'_, Self>) {
        let Some(generation) = self.service.journal.begin_load() else {
            return;
        };
        self.spawn_service_task(
            cx,
            |session| async move { session.get_index_journal(0, 0).await },
            move |this, result, cx| {
                if finish_subsystem_load(
                    &mut this.service.journal,
                    generation,
                    result,
                    "index journal status",
                    |payload| match payload {
                        ResponsePayload::IndexJournalResult { status, .. }
                        | ResponsePayload::IndexJournalStatus { status } => Ok(status),
                        _ => Err("unexpected index journal payload".to_string()),
                    },
                )
                .is_none()
                {
                    return;
                }
                this.repaint_shell_and_overlays(cx);
            },
        );
    }
}
