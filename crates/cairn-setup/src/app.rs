// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! The installer's state machine. It owns the visible flow; the MSI owns the transaction.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Receiver;

use gpui_kit::Focusable;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::gpui::{
    AppContext as _, Context, Entity, FocusHandle, KeyBinding, Subscription, WeakEntity, Window,
};

use crate::i18n::I18n;
use crate::install_dir;
use crate::installed;
use crate::log_dialog::show_log_dialog;
use crate::model::{
    InstalledProduct, Launch, Screen, Stage, default_install_dir, validate_install_path,
};
use crate::motion::{
    COMPLETION_HOLD, COMPLETION_SETTLE, PAGE_ENTER, PAGE_EXIT, SetupMotion, progress_percent,
    visible_progress,
};
use crate::msi::{self, MsiEvent};
use crate::payload;
use crate::platform;
#[cfg(debug_assertions)]
use crate::preview::Preview;

pub const WINDOW_CONTEXT: &str = "CairnSetup";

gpui_kit::gpui::actions!(cairn_setup, [CancelSetup,]);

fn uninstall_can_fall_back_to_cleanup(kind: msi::FailureKind) -> bool {
    kind == msi::FailureKind::NotInstalled
}

fn record_remaining_after_cleanup(forced: bool, codes: Result<Vec<String>, u32>) -> bool {
    forced && codes.map_or(true, |codes| !codes.is_empty())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RetryRoute {
    Rediscover,
    Uninstall,
    Install,
}

fn retry_route(discovery_failed: bool, uninstall_flow: bool) -> RetryRoute {
    if discovery_failed {
        RetryRoute::Rediscover
    } else if uninstall_flow {
        RetryRoute::Uninstall
    } else {
        RetryRoute::Install
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompletionPhase {
    WaitingForScreen,
    Settling,
    Holding,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingCompletion {
    token: u64,
    next: Screen,
    phase: CompletionPhase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScreenTransition {
    token: u64,
    target: Screen,
}

fn progress_caption_for(i18n: &I18n, screen: Screen, stage: Stage) -> String {
    if screen == Screen::Uninstalling {
        i18n.get("uninstall_progress_working")
    } else {
        i18n.get(stage.message_key())
    }
}

pub struct SetupApp {
    pub(crate) i18n: I18n,
    pub(crate) launch: Launch,
    pub(crate) screen: Screen,
    pub(crate) motion: SetupMotion,
    pub(crate) dark: bool,
    pub(crate) path_input: Option<Entity<InputState>>,
    pub(crate) installing: Rc<Cell<bool>>,
    pub(crate) progress: Option<f32>,
    pub(crate) stage: Stage,
    completion: Option<PendingCompletion>,
    completion_counter: u64,
    screen_transition: Option<ScreenTransition>,
    transition_counter: u64,
    pub(crate) log: Option<PathBuf>,
    pub(crate) error: Option<&'static str>,
    pub(crate) notice: Option<&'static str>,
    pub(crate) cleanup_incomplete: bool,
    pub(crate) restart_required: bool,
    pub(crate) record_remaining: bool,
    pub(crate) installed: Option<InstalledProduct>,
    pub(crate) install_dir: Option<PathBuf>,
    pub(crate) uninstall_attempted: bool,
    discovery_failed: bool,
    active_product_codes: Vec<String>,
    pub(crate) forced_cleanup: bool,
    pub(crate) root_focus: FocusHandle,
    pub(crate) screen_focus: FocusHandle,
    pub(crate) uninstall_focus: FocusHandle,
    pub(crate) force_cleanup_focus: FocusHandle,
    pub(crate) focused_screen: Option<Screen>,
    payload_dir: Option<PathBuf>,
    _activation: Subscription,
    _focus_lost: Subscription,
    _path_change: Option<Subscription>,
    _keyboard_modality: Subscription,
}

#[derive(Default)]
struct InitialPresentation {
    launch: Option<Launch>,
    theme: Option<bool>,
    busy: bool,
    error: Option<&'static str>,
    progress: Option<f32>,
    stage: Option<Stage>,
    log: Option<PathBuf>,
    record_remaining: bool,
    uninstall_attempted: bool,
}

#[cfg(debug_assertions)]
impl InitialPresentation {
    fn from_preview(preview: &Preview) -> Self {
        Self {
            launch: Some(preview.launch),
            theme: preview.dark,
            busy: preview.is_busy(),
            error: preview.error,
            progress: preview.progress,
            stage: Some(preview.stage),
            log: preview.log.clone(),
            record_remaining: preview.record_remaining,
            uninstall_attempted: preview.uninstall_attempted,
        }
    }
}

impl SetupApp {
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        launch: Launch,
        i18n: I18n,
        dark: bool,
    ) -> Self {
        let discovery = crate::installation::discover(launch);
        Self::construct(
            window,
            cx,
            launch,
            i18n,
            dark,
            discovery,
            InitialPresentation::default(),
        )
    }

    #[cfg(debug_assertions)]
    pub(crate) fn new_with_preview(
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        launch: Launch,
        i18n: I18n,
        preview: Preview,
        dark: bool,
    ) -> Self {
        let presentation = InitialPresentation::from_preview(&preview);
        let discovery = crate::installation::discover_with_preview(&preview, launch);
        Self::construct(window, cx, launch, i18n, dark, discovery, presentation)
    }

    fn construct(
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        launch: Launch,
        i18n: I18n,
        dark: bool,
        discovery: crate::installation::InstallationDiscovery,
        presentation: InitialPresentation,
    ) -> Self {
        let crate::installation::InstallationDiscovery {
            installed: installed_state,
            log: enumeration_log,
            screen,
        } = discovery;
        let (installed, enumeration_failed) = match installed_state {
            installed::InstalledProductState::Present(product) => (Some(product), false),
            installed::InstalledProductState::Absent => (None, false),
            installed::InstalledProductState::Unavailable { .. } => (None, true),
        };
        let launch = presentation.launch.unwrap_or(launch);

        let (path_input, path_change) = if launch == Launch::Setup {
            let initial_dir = installed
                .as_ref()
                .map(|product| product.install_dir.clone())
                .filter(|path| validate_install_path(&path.to_string_lossy()).is_ok())
                .unwrap_or_else(default_install_dir);
            let input = cx.new(|cx| {
                InputState::new(window, cx).default_value(initial_dir.to_string_lossy().to_string())
            });
            let subscription = cx.subscribe_in(
                &input,
                window,
                |this, _input, event: &InputEvent, _window, cx| {
                    if matches!(event, InputEvent::Change)
                        && this.motion.path_error().is_some()
                        && let Some(input) = &this.path_input
                    {
                        let raw = input.read(cx).value().to_string();
                        this.motion
                            .set_path_error(validate_install_path(&raw).err());
                        cx.notify();
                    }
                },
            );
            (Some(input), Some(subscription))
        } else {
            (None, None)
        };

        let theme_override = presentation.theme;
        let installing = Rc::new(Cell::new(presentation.busy));
        let close_flag = installing.clone();
        window.on_window_should_close(cx, move |_, _| !close_flag.get());

        cx.bind_keys([KeyBinding::new("escape", CancelSetup, Some(WINDOW_CONTEXT))]);

        let root_focus = cx.focus_handle();
        let screen_focus = cx.focus_handle();
        let uninstall_focus = cx.focus_handle().tab_stop(true);
        let force_cleanup_focus = cx.focus_handle().tab_stop(true);

        let focus_lost = cx.on_focus_lost(window, |this, window, cx| {
            this.root_focus.focus(window, cx);
        });
        let keyboard_modality = cairn_ui::focus::observe_keyboard(cx);
        window.focus(&root_focus, cx);

        let activation = cx.observe_window_activation(window, move |this, _window, cx| {
            if theme_override.is_some() {
                return;
            }
            let dark = cairn_ui::locale::system_prefers_dark();
            if dark != this.dark {
                this.dark = dark;
                cairn_ui::theme::set_dark_mode(dark, cx);
                cx.notify();
            }
        });

        let error = presentation
            .error
            .or_else(|| enumeration_failed.then_some("error_msi_unknown"))
            .or_else(|| {
                (launch == Launch::Uninstall && installed.is_none())
                    .then_some("error_not_installed")
            });
        let install_dir = installed
            .as_ref()
            .map(|product| product.install_dir.clone());
        let progress = presentation.progress;
        let stage = presentation.stage.unwrap_or(Stage::Preparing);
        let initial_caption = progress_caption_for(&i18n, screen, stage);
        let motion = SetupMotion::new(
            initial_caption,
            progress.map(|value| visible_progress(Some(value))),
        );
        Self {
            i18n,
            launch,
            screen,
            motion,
            dark,
            path_input,
            installing,
            progress,
            stage,
            completion: None,
            completion_counter: 0,
            screen_transition: None,
            transition_counter: 0,
            log: presentation.log.or(enumeration_log),
            error,
            notice: None,
            cleanup_incomplete: false,
            restart_required: false,
            record_remaining: presentation.record_remaining,
            installed,
            install_dir,
            uninstall_attempted: presentation.uninstall_attempted,
            discovery_failed: enumeration_failed,
            active_product_codes: Vec::new(),
            forced_cleanup: false,
            root_focus,
            screen_focus,
            uninstall_focus,
            force_cleanup_focus,
            focused_screen: None,
            payload_dir: None,
            _activation: activation,
            _focus_lost: focus_lost,
            _path_change: path_change,
            _keyboard_modality: keyboard_modality,
        }
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.installing.get()
            || self.completion.is_some()
            || self.screen_transition.is_some()
            || matches!(self.screen, Screen::Installing | Screen::Uninstalling)
    }

    pub(crate) fn is_completing(&self) -> bool {
        self.completion.is_some()
    }

    pub(crate) fn is_uninstall(&self) -> bool {
        self.launch == Launch::Uninstall
    }

    pub(crate) fn close_window(&mut self, window: &mut Window, _cx: &mut Context<'_, Self>) {
        if !self.is_busy() {
            window.remove_window();
        }
    }

    pub(crate) fn on_escape(&mut self, window: &mut Window, _cx: &mut Context<'_, Self>) {
        if !self.is_busy() && self.screen.can_cancel() {
            window.remove_window();
        }
    }

    fn set_screen_now(&mut self, next: Screen) {
        self.screen = next;
        if !matches!(next, Screen::Installing | Screen::Uninstalling) {
            self.completion = None;
        }
    }

    fn request_screen(&mut self, next: Screen, cx: &mut Context<'_, Self>) {
        if next == self.screen && self.screen_transition.is_none() {
            return;
        }
        if cx.reduce_motion() {
            self.screen_transition = None;
            self.motion.settle();
            self.set_screen_now(next);
            self.installing
                .set(matches!(next, Screen::Installing | Screen::Uninstalling));
            cx.notify();
            return;
        }
        if let Some(mut transition) = self.screen_transition {
            if transition.target != next {
                transition.target = next;
                self.screen_transition = Some(transition);
            }
            return;
        }

        self.transition_counter += 1;
        let token = self.transition_counter;
        self.installing.set(true);
        self.screen_transition = Some(ScreenTransition {
            token,
            target: next,
        });
        self.motion.begin_exit();
        cx.notify();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(PAGE_EXIT).await;
            let _ = weak.update(cx, |this, cx| this.enter_screen_transition(token, cx));
            cx.background_executor().timer(PAGE_ENTER).await;
            let _ = weak.update(cx, |this, cx| this.finish_screen_transition(token, cx));
        })
        .detach();
    }

    fn enter_screen_transition(&mut self, token: u64, cx: &mut Context<'_, Self>) {
        let Some(transition) = self.screen_transition else {
            return;
        };
        if transition.token != token {
            return;
        }
        self.set_screen_now(transition.target);
        self.motion.begin_enter();
        cx.notify();
    }

    fn finish_screen_transition(&mut self, token: u64, cx: &mut Context<'_, Self>) {
        let Some(transition) = self.screen_transition else {
            return;
        };
        if transition.token != token {
            return;
        }
        let target = transition.target;
        self.screen_transition = None;
        self.motion.settle();
        if !matches!(self.screen, Screen::Installing | Screen::Uninstalling) {
            self.installing.set(false);
        }
        cx.notify();
        if let Some(pending) = self.completion {
            match pending.phase {
                CompletionPhase::Ready => {
                    self.request_screen(pending.next, cx);
                    return;
                }
                CompletionPhase::WaitingForScreen => {
                    self.start_completion_settle(pending.token, cx);
                    return;
                }
                CompletionPhase::Settling | CompletionPhase::Holding => {}
            }
        }
        if target != self.screen {
            self.request_screen(target, cx);
        }
    }

    fn begin_progress_screen(&mut self, screen: Screen, stage: Stage, cx: &mut Context<'_, Self>) {
        self.completion = None;
        self.progress = None;
        self.stage = stage;
        self.motion
            .reset_progress(progress_caption_for(&self.i18n, screen, stage));
        self.request_screen(screen, cx);
    }

    fn begin_completion(&mut self, next: Screen, cx: &mut Context<'_, Self>) {
        self.stage = Stage::Finishing;
        self.motion.set_caption(if self.is_uninstall() {
            self.i18n.get("uninstall_progress_working")
        } else {
            self.i18n.get(Stage::Finishing.message_key())
        });
        self.motion.set_progress(100.0);
        self.completion_counter += 1;
        let token = self.completion_counter;
        self.completion = Some(PendingCompletion {
            token,
            next,
            phase: CompletionPhase::WaitingForScreen,
        });
        if cx.reduce_motion() {
            self.finish_completion(token, cx);
            return;
        }
        if self.screen_transition.is_some() {
            cx.notify();
            return;
        }
        self.start_completion_settle(token, cx);
        cx.notify();
    }

    fn start_completion_settle(&mut self, token: u64, cx: &mut Context<'_, Self>) {
        let Some(pending) = self.completion else {
            return;
        };
        if pending.token != token || pending.phase != CompletionPhase::WaitingForScreen {
            return;
        }
        if cx.reduce_motion() {
            self.finish_completion(token, cx);
            return;
        }
        self.completion = Some(PendingCompletion {
            phase: CompletionPhase::Settling,
            ..pending
        });
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(COMPLETION_SETTLE).await;
            let _ = weak.update(cx, |this, cx| this.hold_completion(token, cx));
        })
        .detach();
    }

    fn hold_completion(&mut self, token: u64, cx: &mut Context<'_, Self>) {
        let Some(pending) = self.completion else {
            return;
        };
        if pending.token != token || pending.phase != CompletionPhase::Settling {
            return;
        }
        self.completion = Some(PendingCompletion {
            phase: CompletionPhase::Holding,
            ..pending
        });
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(COMPLETION_HOLD).await;
            let _ = weak.update(cx, |this, cx| this.finish_completion(token, cx));
        })
        .detach();
    }

    fn finish_completion(&mut self, token: u64, cx: &mut Context<'_, Self>) {
        let Some(pending) = self.completion else {
            return;
        };
        if pending.token != token
            || !matches!(
                pending.phase,
                CompletionPhase::Holding | CompletionPhase::WaitingForScreen
            )
        {
            return;
        }
        if self.screen_transition.is_some() && self.screen != pending.next {
            self.completion = Some(PendingCompletion {
                phase: CompletionPhase::Ready,
                ..pending
            });
            return;
        }
        self.request_screen(pending.next, cx);
    }

    pub(crate) fn browse(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.is_busy() {
            return;
        }
        let Some(input) = self.path_input.clone() else {
            return;
        };
        let title = self.i18n.get("location_title");
        let Some(path) = platform::browse_for_folder(&title) else {
            return;
        };
        self.motion.set_path_error(None);
        input.update(cx, |state, cx| {
            state.set_value(path.to_string_lossy().to_string(), window, cx);
        });
        cx.notify();
    }

    fn fail_staging(&mut self, error: std::io::Error, cx: &mut Context<'_, Self>) {
        tracing::warn!("installer staging root is unavailable: {error}");
        self.log = None;
        self.error = Some("error_staging");
        self.request_screen(Screen::Failed, cx);
        cx.notify();
    }

    fn fail_enumeration(&mut self, cx: &mut Context<'_, Self>, detail: String) {
        self.log = crate::installation::record_failure(self.launch, detail);
        self.discovery_failed = true;
        self.error = Some("error_msi_unknown");
        self.request_screen(Screen::Failed, cx);
        cx.notify();
    }

    pub(crate) fn start_install(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.launch != Launch::Setup || self.is_busy() {
            return;
        }
        let Some(input) = self.path_input.clone() else {
            return;
        };
        let raw = input.read(cx).value().to_string();
        let install_dir = match validate_install_path(&raw) {
            Ok(path) => path,
            Err(problem) => {
                self.motion.set_path_error(Some(problem));
                self.request_screen(Screen::Location, cx);
                self.focused_screen = Some(Screen::Location);
                input.read(cx).focus_handle(cx).focus(window, cx);
                cx.notify();
                return;
            }
        };
        let legacy = match crate::installation::setup_discovery() {
            Ok(legacy) => legacy,
            Err(code) => {
                self.fail_enumeration(
                    cx,
                    format!(
                        "Cairn installation discovery failed: {code}\nCairn setup did not start.\n"
                    ),
                );
                return;
            }
        };
        let (msi, payload_dir) = match payload::msi_for_this_build(None) {
            Ok(value) => value,
            Err(error) => {
                self.error = Some(error.error_key());
                self.request_screen(Screen::Failed, cx);
                cx.notify();
                return;
            }
        };

        let log = match platform::install_log_path() {
            Ok(log) => log,
            Err(error) => {
                let _ = crate::fs_cleanup::remove_dir_tree_safe(&payload_dir, &payload_dir);
                self.fail_staging(error, cx);
                return;
            }
        };
        let request = msi::InstallRequest {
            msi,
            install_dir: install_dir.clone(),
            log: log.clone(),
            legacy,
        };
        let session = msi::start_install(request);

        self.install_dir = Some(install_dir);
        self.payload_dir = Some(payload_dir);
        self.log = Some(log);
        self.error = None;
        self.notice = None;
        self.motion.set_path_error(None);
        self.restart_required = false;
        self.cleanup_incomplete = false;
        self.record_remaining = false;
        self.active_product_codes.clear();
        self.forced_cleanup = false;
        self.uninstall_attempted = false;
        self.installing.set(true);
        self.begin_progress_screen(Screen::Installing, Stage::Preparing, cx);
        self.pump(session.events, cx);
        cx.notify();
    }

    pub(crate) fn start_uninstall(&mut self, cx: &mut Context<'_, Self>) {
        if self.is_busy() {
            return;
        }
        self.active_product_codes.clear();
        self.forced_cleanup = false;
        self.record_remaining = false;
        let product = match installed::installed_product() {
            installed::InstalledProductState::Present(product) => product,
            installed::InstalledProductState::Absent => {
                self.error = Some("error_not_installed");
                self.request_screen(Screen::Failed, cx);
                cx.notify();
                return;
            }
            installed::InstalledProductState::Unavailable { code } => {
                self.fail_enumeration(cx, format!("MSI product enumeration failed: {code}\n"));
                return;
            }
        };
        let product_codes = match installed::find_product_codes_checked() {
            Ok(codes) => codes,
            Err(error) => {
                self.fail_enumeration(cx, format!("MSI product enumeration failed: {error}\n"));
                return;
            }
        };
        self.active_product_codes = product_codes.clone();
        if product_codes.is_empty() {
            self.start_orphan_uninstall(product, cx);
            return;
        }

        let log = match platform::uninstall_log_path() {
            Ok(log) => log,
            Err(error) => {
                self.fail_staging(error, cx);
                return;
            }
        };
        let install_dir = product.install_dir.clone();
        let cleanup_dir = install_dir.clone();
        let session = msi::start_uninstall_with(product_codes, log.clone(), move || {
            let mut failures = platform::remove_product_data();
            for failure in &failures {
                tracing::warn!("uninstall cleanup: {failure}");
            }
            match install_dir::spawn_install_dir_cleanup(&cleanup_dir) {
                Ok(deferred) => {
                    if let Some(warning) = deferred.residual_warning() {
                        tracing::warn!("uninstall cleanup: {warning}");
                        failures.push(warning);
                    }
                }
                Err(error) => failures.push(format!("install folder: {error}")),
            }
            failures
        });

        self.install_dir = Some(install_dir);
        self.log = Some(log);
        self.error = None;
        self.notice = None;
        self.cleanup_incomplete = false;
        self.uninstall_attempted = true;
        self.installing.set(true);
        self.begin_progress_screen(Screen::Uninstalling, Stage::Preparing, cx);
        self.pump(session.events, cx);
        cx.notify();
    }

    fn start_orphan_uninstall(&mut self, product: InstalledProduct, cx: &mut Context<'_, Self>) {
        let log = match platform::uninstall_log_path() {
            Ok(log) => log,
            Err(error) => {
                self.fail_staging(error, cx);
                return;
            }
        };
        let install_dir = product.install_dir;
        let cleanup_dir = install_dir.clone();
        let session = msi::start_cleanup(
            move || installed::remove_registration_if_unexpected(&[], &cleanup_dir),
            log.clone(),
        );

        self.install_dir = Some(install_dir);
        self.log = Some(log);
        self.error = None;
        self.notice = None;
        self.cleanup_incomplete = false;
        self.uninstall_attempted = true;
        self.installing.set(true);
        self.begin_progress_screen(Screen::Uninstalling, Stage::Finishing, cx);
        self.pump(session.events, cx);
        cx.notify();
    }

    pub(crate) fn start_force_cleanup(&mut self, cx: &mut Context<'_, Self>) {
        if self.forced_cleanup && self.is_busy() {
            return;
        }
        self.record_remaining = false;
        let Some(install_dir) = self.install_dir.clone() else {
            self.error = Some("error_msi_unknown");
            self.request_screen(Screen::Failed, cx);
            cx.notify();
            return;
        };
        let log = match self.log.clone() {
            Some(log) => log,
            None => match platform::uninstall_log_path() {
                Ok(log) => log,
                Err(error) => {
                    self.fail_staging(error, cx);
                    return;
                }
            },
        };
        let expected = self.active_product_codes.clone();
        let session = msi::start_cleanup(
            move || installed::remove_registration_if_unexpected(&expected, &install_dir),
            log.clone(),
        );

        self.log = Some(log);
        self.error = None;
        self.notice = None;
        self.cleanup_incomplete = false;
        self.uninstall_attempted = true;
        self.forced_cleanup = true;
        self.installing.set(true);
        self.begin_progress_screen(Screen::Uninstalling, Stage::Finishing, cx);
        self.pump(session.events, cx);
        cx.notify();
    }

    fn pump(&mut self, events: Receiver<MsiEvent>, cx: &mut Context<'_, Self>) {
        let weak: WeakEntity<Self> = cx.entity().downgrade();
        cx.spawn(async move |_this, cx| {
            let mut events = Some(events);
            let mut completed = false;
            loop {
                let rx = events.take().expect("msi event receiver");
                let (event, rx) = cx
                    .background_executor()
                    .spawn(async move {
                        let event = rx.recv().ok();
                        (event, rx)
                    })
                    .await;
                events = Some(rx);
                let Some(event) = event else {
                    break;
                };
                let done = matches!(&event, MsiEvent::Done(_));
                weak.update(cx, |this, cx| this.handle_msi_event(event, cx))
                    .ok();
                if done {
                    completed = true;
                    break;
                }
            }
            if !completed {
                weak.update(cx, SetupApp::handle_msi_channel_closed).ok();
            }
        })
        .detach();
    }

    fn handle_msi_channel_closed(&mut self, cx: &mut Context<'_, Self>) {
        if !self.is_busy() {
            return;
        }
        if let Some(dir) = self.payload_dir.take() {
            let _ = crate::fs_cleanup::remove_dir_tree_safe(&dir, &dir);
        }
        self.error = Some("error_msi_unknown");
        self.request_screen(Screen::Failed, cx);
        cx.notify();
    }

    fn handle_msi_event(&mut self, event: MsiEvent, cx: &mut Context<'_, Self>) {
        match event {
            MsiEvent::Action(action) => {
                if let Some(stage) = Stage::from_action(&action)
                    && stage != self.stage
                {
                    self.stage = stage;
                    if !self.is_uninstall() {
                        self.motion.set_caption(self.i18n.get(stage.message_key()));
                    }
                    cx.notify();
                }
            }
            MsiEvent::Progress { current, total } => {
                if let Some(next) = progress_percent(self.progress, current, total) {
                    self.progress = Some(next);
                    self.motion.set_progress(visible_progress(Some(next)));
                    cx.notify();
                }
            }
            MsiEvent::CleanupFailed => {
                self.cleanup_incomplete = true;
                cx.notify();
            }
            MsiEvent::Done(result) => {
                let was_uninstalling = self.is_uninstall();
                if let Some(dir) = self.payload_dir.take() {
                    let _ = crate::fs_cleanup::remove_dir_tree_safe(&dir, &dir);
                }
                match result {
                    Ok(success) => {
                        self.restart_required = success.restart_required;
                        let next = if was_uninstalling {
                            self.record_remaining = record_remaining_after_cleanup(
                                self.forced_cleanup,
                                installed::find_product_codes_checked(),
                            );
                            Screen::Uninstalled
                        } else {
                            Screen::Finished
                        };
                        self.forced_cleanup = false;
                        self.notice = None;
                        self.begin_completion(next, cx);
                    }
                    Err(failure) => {
                        self.log = Some(failure.log.clone());
                        if was_uninstalling && uninstall_can_fall_back_to_cleanup(failure.kind) {
                            self.start_force_cleanup(cx);
                            return;
                        }
                        self.error = Some(if was_uninstalling && self.forced_cleanup {
                            "error_msi_cleanup_failed"
                        } else {
                            failure.kind.message_key()
                        });
                        self.request_screen(Screen::Failed, cx);
                    }
                }
                cx.notify();
            }
        }
    }

    pub(crate) fn open_installed(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(dir) = self.install_dir.clone() else {
            self.notice = Some("error_launch");
            cx.notify();
            return;
        };
        let exe = dir.join(crate::PRODUCT_APP);
        if !exe.is_file() {
            self.notice = Some("error_launch");
            cx.notify();
            return;
        }
        match platform::launch_installed_app(&exe) {
            Ok(()) => window.remove_window(),
            Err(error) => {
                tracing::warn!("could not launch Cairn: {error}");
                self.notice = Some("error_launch");
                cx.notify();
            }
        }
    }

    pub(crate) fn open_log(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(log) = self.log.clone() else {
            return;
        };
        let text = match std::fs::read(&log) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) => {
                tracing::warn!("could not read the log: {error}");
                self.notice = Some("error_open_log");
                cx.notify();
                return;
            }
        };
        let title = self.i18n.get("log_viewer_title");
        let close_label = self.i18n.get("window_close");
        let _ = show_log_dialog(window, cx, title, text, close_label);
    }

    pub(crate) fn retry(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        match retry_route(
            self.discovery_failed,
            self.is_uninstall() || self.uninstall_attempted,
        ) {
            RetryRoute::Rediscover => self.rediscover(window, cx),
            RetryRoute::Uninstall => self.start_uninstall(cx),
            RetryRoute::Install => self.start_install(window, cx),
        }
    }

    fn rediscover(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let discovery = crate::installation::discover(self.launch);
        let product = discovery.installed.installed_product().cloned();
        self.discovery_failed = discovery.installed.is_unavailable();
        self.error = if self.discovery_failed {
            Some("error_msi_unknown")
        } else if self.is_uninstall() && product.is_none() {
            Some("error_not_installed")
        } else {
            None
        };
        if let Some(product) = &product
            && let Some(input) = self.path_input.clone()
        {
            let dir = product.install_dir.to_string_lossy().to_string();
            if validate_install_path(&dir).is_ok() {
                input.update(cx, |state, cx| state.set_value(dir, window, cx));
            }
        }
        if let Some(log) = discovery.log {
            self.log = Some(log);
        }
        self.install_dir = product.as_ref().map(|product| product.install_dir.clone());
        self.installed = product;
        self.notice = None;
        self.motion.set_path_error(None);
        self.request_screen(discovery.screen, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        RetryRoute, SetupApp, record_remaining_after_cleanup, retry_route,
        uninstall_can_fall_back_to_cleanup,
    };
    use crate::i18n::I18n;
    use crate::log_dialog::{log_scroll_offset, show_log_dialog};
    use crate::model::{Launch, Screen, Stage};
    use crate::msi::FailureKind;
    #[cfg(debug_assertions)]
    use crate::preview::Preview;

    #[test]
    fn only_a_missing_msi_record_falls_back_to_cleanup_without_asking() {
        assert!(uninstall_can_fall_back_to_cleanup(
            FailureKind::NotInstalled
        ));
        assert!(!uninstall_can_fall_back_to_cleanup(
            FailureKind::InvalidPackage
        ));
        assert!(!uninstall_can_fall_back_to_cleanup(FailureKind::Fatal));
        assert!(!uninstall_can_fall_back_to_cleanup(FailureKind::Cancelled));
    }

    #[test]
    fn a_failed_discovery_retries_discovery_before_installing() {
        assert_eq!(retry_route(true, false), RetryRoute::Rediscover);
        assert_eq!(retry_route(true, true), RetryRoute::Rediscover);
        assert_eq!(retry_route(false, true), RetryRoute::Uninstall);
        assert_eq!(retry_route(false, false), RetryRoute::Install);
    }

    #[test]
    fn a_forced_cleanup_discloses_a_record_it_could_not_confirm_is_gone() {
        assert!(record_remaining_after_cleanup(
            true,
            Ok(vec!["{A}".to_string()])
        ));
        assert!(!record_remaining_after_cleanup(true, Ok(Vec::new())));
        assert!(
            record_remaining_after_cleanup(true, Err(5)),
            "an enumeration failure cannot confirm the record is gone"
        );
        assert!(
            !record_remaining_after_cleanup(false, Ok(vec!["{A}".to_string()])),
            "a normal uninstall reports its own state, not the forced cleanup's"
        );
    }
    #[test]
    fn log_scroll_keys_move_by_line_or_page_and_clamp_to_bounds() {
        let offset = gpui_kit::gpui::point(gpui_kit::gpui::px(0.0), gpui_kit::gpui::px(-40.0));
        let max = gpui_kit::gpui::point(gpui_kit::gpui::px(0.0), gpui_kit::gpui::px(100.0));
        let line = gpui_kit::gpui::px(20.0);
        let page = gpui_kit::gpui::px(30.0);
        assert_eq!(
            log_scroll_offset(offset, max, "up", line, page).y,
            gpui_kit::gpui::px(-20.0)
        );
        assert_eq!(
            log_scroll_offset(offset, max, "down", line, page).y,
            gpui_kit::gpui::px(-60.0)
        );
        assert_eq!(
            log_scroll_offset(offset, max, "pageup", line, page).y,
            gpui_kit::gpui::px(-10.0)
        );
        assert_eq!(
            log_scroll_offset(offset, max, "pagedown", line, page).y,
            gpui_kit::gpui::px(-70.0)
        );
        assert_eq!(
            log_scroll_offset(offset, max, "home", line, page).y,
            gpui_kit::gpui::px(0.0)
        );
        assert_eq!(
            log_scroll_offset(offset, max, "end", line, page).y,
            gpui_kit::gpui::px(-100.0)
        );
        assert_eq!(
            log_scroll_offset(
                gpui_kit::gpui::point(gpui_kit::gpui::px(0.0), gpui_kit::gpui::px(-10.0)),
                max,
                "up",
                line,
                page
            )
            .y,
            gpui_kit::gpui::px(0.0)
        );
        assert_eq!(
            log_scroll_offset(
                gpui_kit::gpui::point(gpui_kit::gpui::px(0.0), gpui_kit::gpui::px(-90.0)),
                max,
                "down",
                line,
                page
            )
            .y,
            gpui_kit::gpui::px(-100.0)
        );
        assert_eq!(
            log_scroll_offset(
                gpui_kit::gpui::point(gpui_kit::gpui::px(0.0), gpui_kit::gpui::px(0.0)),
                gpui_kit::gpui::point(gpui_kit::gpui::px(0.0), gpui_kit::gpui::px(0.0)),
                "down",
                line,
                page
            )
            .y,
            gpui_kit::gpui::px(0.0)
        );
        assert_eq!(log_scroll_offset(offset, max, "other", line, page), offset);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn log_dialog_scrolls_by_keyboard_and_closes_on_escape() {
        use gpui_kit::component::WindowExt as _;
        use gpui_kit::gpui::{
            AppContext as _, Bounds, Keystroke, Size, WindowBounds, WindowOptions, px,
        };
        use std::io::Write as _;

        let mut file = tempfile::NamedTempFile::new().expect("temp log file");
        let lines: Vec<String> = (0u32..40)
            .map(|i| {
                if i.is_multiple_of(2) {
                    format!("LINE_{i:02} MSI: Product Cairn step {i}")
                } else {
                    format!(
                        "LINE_{i:02} MSI: Executing CairnInstallGuard on C:\\Program Files\\Cairn\\CairnService.exe with verified staging DACL and rollback"
                    )
                }
            })
            .collect();
        let log_text = lines.join("\n");
        file.write_all(log_text.as_bytes()).expect("write temp log");
        let log_path = file.path().to_path_buf();

        gpui_kit::application().run(move |cx| {
            gpui_kit::init(cx);
            cairn_ui::locale::init_layout_direction(cx);
            cairn_ui::theme::apply_appearance(false, 1.0, cx);

            let (handle, app) = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        Size {
                            width: px(520.0),
                            height: px(240.0),
                        },
                        cx,
                    ))),
                    ..WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let preview = Preview {
                        screen: Screen::Failed,
                        launch: Launch::Setup,
                        language: Some("zh-CN".to_string()),
                        dark: Some(false),
                        installed: false,
                        progress: None,
                        stage: Stage::Preparing,
                        log: Some(log_path.clone()),
                        error: Some("error_msi_unknown"),
                        uninstall_attempted: false,
                        record_remaining: false,
                    };
                    cx.new(|cx| {
                        SetupApp::new_with_preview(
                            window,
                            cx,
                            Launch::Setup,
                            I18n::new("zh-CN"),
                            preview,
                            false,
                        )
                    })
                },
            )
            .expect("setup test window opens");

            handle
                .update(cx, |_, window, cx| {
                    app.update(cx, |this, cx| this.open_log(window, cx));
                    window.draw(cx).clear(cx);
                    assert!(
                        window.has_active_dialog(cx),
                        "open_log must open the log viewer dialog"
                    );
                    assert!(
                        window.dispatch_keystroke(Keystroke::parse("escape").expect("escape"), cx),
                        "Escape must be handled by the open dialog"
                    );
                    window.draw(cx).clear(cx);
                    assert!(
                        !window.has_active_dialog(cx),
                        "Escape must close the log dialog even while the log body holds focus"
                    );

                    let scroll = app.update(cx, |_, cx| {
                        show_log_dialog(
                            window,
                            cx,
                            "Install log".to_string(),
                            log_text.clone(),
                            "Close".to_string(),
                        )
                    });
                    window.draw(cx).clear(cx);
                    window.draw(cx).clear(cx);

                    let max_y = scroll.max_offset().y;
                    assert!(
                        max_y > px(0.0),
                        "40-line log must overflow the dialog viewport, got max_y={max_y:?}"
                    );
                    assert_eq!(scroll.offset().y, px(0.0), "log starts at top");

                    window.dispatch_keystroke(Keystroke::parse("down").expect("down"), cx);
                    window.draw(cx).clear(cx);
                    let after_down = scroll.offset().y;
                    assert!(
                        after_down < px(0.0),
                        "Down key must move GPUI scroll offset negative, got {after_down:?}"
                    );

                    window.dispatch_keystroke(Keystroke::parse("pagedown").expect("pagedown"), cx);
                    window.draw(cx).clear(cx);
                    let after_pagedown = scroll.offset().y;
                    assert!(
                        after_pagedown < after_down,
                        "PageDown must scroll further down: {after_pagedown:?} vs {after_down:?}"
                    );

                    window.dispatch_keystroke(Keystroke::parse("end").expect("end"), cx);
                    window.draw(cx).clear(cx);
                    assert_eq!(
                        scroll.offset().y,
                        -max_y,
                        "End key must scroll to -max_offset.y"
                    );

                    window.dispatch_keystroke(Keystroke::parse("home").expect("home"), cx);
                    window.draw(cx).clear(cx);
                    assert_eq!(
                        scroll.offset().y,
                        px(0.0),
                        "Home key must return scroll offset to top"
                    );
                })
                .expect("window update succeeds");
            cx.quit();
        });
    }

    #[cfg(debug_assertions)]
    #[test]
    fn motion_tracks_screen_stage_and_percent_transitions_and_honors_reduce_motion() {
        use crate::msi::{MsiEvent, MsiSuccess};
        use gpui_kit::gpui::{AppContext as _, Bounds, Size, WindowBounds, WindowOptions, px};

        gpui_kit::application().run(move |cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(false);
            cairn_ui::locale::init_layout_direction(cx);
            cairn_ui::theme::apply_appearance(false, 1.0, cx);

            let (handle, app) = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        Size {
                            width: px(520.0),
                            height: px(240.0),
                        },
                        cx,
                    ))),
                    ..WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let preview = Preview {
                        screen: Screen::Location,
                        launch: Launch::Setup,
                        language: Some("en-US".to_string()),
                        dark: Some(false),
                        installed: false,
                        progress: None,
                        stage: Stage::Preparing,
                        log: None,
                        error: None,
                        uninstall_attempted: false,
                        record_remaining: false,
                    };
                    cx.new(|cx| {
                        SetupApp::new_with_preview(
                            window,
                            cx,
                            Launch::Setup,
                            I18n::new("en-US"),
                            preview,
                            false,
                        )
                    })
                },
            )
            .expect("setup motion test window opens");

            handle
                .update(cx, |_, window, cx| {
                    window.draw(cx).clear(cx);
                    app.update(cx, |this, cx| {
                        assert_eq!(this.motion.transition_epoch(), 0);
                        assert_eq!(this.motion.percent().value(), None);
                        this.begin_progress_screen(Screen::Installing, Stage::Preparing, cx);
                        assert_eq!(this.screen, Screen::Location);
                        let token = this.screen_transition.expect("exit pending").token;
                        this.enter_screen_transition(token, cx);
                        assert_eq!(this.screen, Screen::Installing);
                        this.finish_screen_transition(token, cx);
                    });
                    window.draw(cx).clear(cx);

                    app.update(cx, |this, cx| {
                        assert_eq!(this.motion.transition_epoch(), 1);
                        this.handle_msi_event(MsiEvent::Action(String::from("InstallFiles")), cx);
                        assert_eq!(this.motion.caption().current().as_ref(), "Copying files");

                        for current in [8, 9, 10, 14, 24] {
                            this.handle_msi_event(
                                MsiEvent::Progress {
                                    current,
                                    total: 100,
                                },
                                cx,
                            );
                        }
                        let (_, tens, ones) =
                            this.motion.percent().slots().expect("percent visible");
                        assert_eq!(tens.expect("tens slot").current, 2);
                        assert_eq!(ones.current, 4);
                        assert_eq!(ones.previous, Some(0));
                    });
                    window.draw(cx).clear(cx);

                    app.update(cx, |this, cx| {
                        this.installing.set(true);
                        this.handle_msi_event(MsiEvent::Action(String::from("StartServices")), cx);
                        this.handle_msi_event(
                            MsiEvent::Done(Ok(MsiSuccess {
                                restart_required: false,
                            })),
                            cx,
                        );
                        assert_eq!(this.screen, Screen::Installing);
                        assert_eq!(this.motion.percent().value(), Some(100));
                        assert_eq!(
                            this.motion.caption().current().as_ref(),
                            "Finishing the installation"
                        );
                        assert!(this.installing.get());
                        assert_eq!(this.motion.transition_epoch(), 1);
                        let stale_token = this.completion.expect("completion pending").token;
                        this.begin_progress_screen(Screen::Installing, Stage::Preparing, cx);
                        this.finish_completion(stale_token, cx);
                        assert_eq!(this.screen, Screen::Installing);
                        assert_eq!(this.progress, None);
                        assert!(this.completion.is_none());
                        assert!(this.installing.get());

                        this.begin_completion(Screen::Finished, cx);
                        let token = this.completion.expect("new completion pending").token;
                        this.hold_completion(token, cx);
                        this.finish_completion(token, cx);
                        assert_eq!(this.screen, Screen::Installing);
                        assert!(this.completion.is_some(), "100% stays stable through exit");
                        let transition_token = this.screen_transition.expect("result exit").token;
                        this.enter_screen_transition(transition_token, cx);
                        assert_eq!(this.screen, Screen::Finished);
                        assert!(this.completion.is_none());
                        this.finish_screen_transition(transition_token, cx);
                        assert_eq!(this.motion.transition_epoch(), 2);
                        assert!(!this.installing.get());

                        cx.set_reduce_motion(true);
                        this.request_screen(Screen::Maintenance, cx);
                        assert_eq!(this.screen, Screen::Maintenance);
                        assert!(this.motion.is_settled());

                        cx.set_reduce_motion(false);
                        this.request_screen(Screen::Uninstalled, cx);
                        assert!(this.motion.is_transitioning());
                        cx.set_reduce_motion(true);
                        this.request_screen(Screen::Finished, cx);
                        assert_eq!(this.screen, Screen::Finished);
                        assert!(this.motion.is_settled());

                        cx.set_reduce_motion(true);
                        this.request_screen(Screen::Maintenance, cx);
                        cx.set_reduce_motion(false);
                        this.request_screen(Screen::Uninstalled, cx);
                        this.request_screen(Screen::Finished, cx);
                        let token = this.screen_transition.expect("latest target pending").token;
                        assert_eq!(
                            this.screen_transition.expect("pending").target,
                            Screen::Finished
                        );
                        this.finish_screen_transition(token + 1, cx);
                        assert_eq!(this.screen, Screen::Maintenance);
                        this.enter_screen_transition(token, cx);
                        assert_eq!(this.screen, Screen::Finished);
                        this.finish_screen_transition(token, cx);
                        assert!(this.motion.is_settled());

                        this.launch = Launch::Uninstall;
                        this.begin_progress_screen(Screen::Uninstalling, Stage::Preparing, cx);
                        this.handle_msi_event(
                            MsiEvent::Done(Ok(MsiSuccess {
                                restart_required: false,
                            })),
                            cx,
                        );
                        assert_eq!(
                            this.completion.expect("uninstall completion").next,
                            Screen::Uninstalled
                        );
                    });
                    window.draw(cx).clear(cx);

                    app.update(cx, |this, cx| {
                        cx.set_reduce_motion(false);
                        this.request_screen(Screen::Location, cx);
                        if let Some(transition) = this.screen_transition {
                            this.enter_screen_transition(transition.token, cx);
                            this.finish_screen_transition(transition.token, cx);
                        }
                        assert_eq!(this.screen, Screen::Location);
                        this.motion
                            .set_path_error(Some(crate::model::PathProblem::Empty));
                    });
                    window.draw(cx).clear(cx);

                    app.update(cx, |this, _cx| {
                        this.motion
                            .set_path_error(Some(crate::model::PathProblem::OutsideProgramFiles));
                    });
                    window.draw(cx).clear(cx);

                    app.update(cx, |this, _cx| this.motion.set_path_error(None));
                    window.draw(cx).clear(cx);
                })
                .expect("window update succeeds");
            cx.quit();
        });
    }

    #[cfg(debug_assertions)]
    #[test]
    fn completion_waits_for_the_progress_page_transition() {
        use crate::msi::{MsiEvent, MsiSuccess};
        use gpui_kit::gpui::{AppContext as _, Bounds, Size, WindowBounds, WindowOptions, px};

        gpui_kit::application().run(move |cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(false);
            cairn_ui::locale::init_layout_direction(cx);
            cairn_ui::theme::apply_appearance(false, 1.0, cx);

            let (handle, app) = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        Size {
                            width: px(520.0),
                            height: px(240.0),
                        },
                        cx,
                    ))),
                    ..WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let preview = Preview {
                        screen: Screen::Location,
                        launch: Launch::Setup,
                        language: Some("en-US".to_string()),
                        dark: Some(false),
                        installed: false,
                        progress: None,
                        stage: Stage::Preparing,
                        log: None,
                        error: None,
                        uninstall_attempted: false,
                        record_remaining: false,
                    };
                    cx.new(|cx| {
                        SetupApp::new_with_preview(
                            window,
                            cx,
                            Launch::Setup,
                            I18n::new("en-US"),
                            preview,
                            false,
                        )
                    })
                },
            )
            .expect("setup completion test window opens");

            handle
                .update(cx, |_, window, cx| {
                    window.draw(cx).clear(cx);
                    app.update(cx, |this, cx| {
                        this.begin_progress_screen(Screen::Installing, Stage::Preparing, cx);
                        let transition = this.screen_transition.expect("progress exit").token;
                        this.handle_msi_event(
                            MsiEvent::Done(Ok(MsiSuccess {
                                restart_required: false,
                            })),
                            cx,
                        );
                        let completion = this.completion.expect("completion pending").token;
                        this.finish_completion(completion, cx);
                        assert_eq!(
                            this.screen_transition.expect("progress transition").target,
                            Screen::Installing
                        );
                        this.enter_screen_transition(transition, cx);
                        assert_eq!(this.screen, Screen::Installing);
                        this.finish_screen_transition(transition, cx);
                        assert_eq!(
                            this.screen_transition.expect("result transition").target,
                            Screen::Finished
                        );

                        this.screen_transition = None;
                        this.motion.settle();
                        this.set_screen_now(Screen::Location);
                        this.completion = None;
                        this.installing.set(false);
                        this.begin_progress_screen(Screen::Installing, Stage::Preparing, cx);
                        let transition = this.screen_transition.expect("progress exit").token;
                        this.handle_msi_event(
                            MsiEvent::Done(Ok(MsiSuccess {
                                restart_required: false,
                            })),
                            cx,
                        );
                        let completion = this.completion.expect("completion pending").token;
                        this.finish_completion(completion, cx);
                        cx.set_reduce_motion(true);
                        this.finish_screen_transition(transition, cx);
                        assert_eq!(this.screen, Screen::Finished);
                        assert!(this.motion.is_settled());
                    });
                    window.draw(cx).clear(cx);
                })
                .expect("window update succeeds");
            cx.quit();
        });
    }
}
