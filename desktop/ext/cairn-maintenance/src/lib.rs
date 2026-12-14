// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![forbid(unsafe_code)]

use cairn_setup::maintenance::{self, Action, I18n, Launch, Screen, Session};
use nsh_core::prelude::*;
use std::sync::OnceLock;

static LAUNCH: OnceLock<Launch> = OnceLock::new();

/// Supplies the entry point before NSH starts its UI thread.
pub fn run(launch: Launch, host: impl FnOnce()) {
    maintenance::run(|| {
        LAUNCH
            .set(launch)
            .expect("only one maintenance host per process");
        host();
    });
}

#[native_module("cairn-maintenance")]
fn native(registry: &mut Registry) {
    registry.class::<Setup>();
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PropEnum)]
pub enum SetupPage {
    #[default]
    Location,
    Installing,
    Finished,
    Failed,
    Maintenance,
    Uninstall,
    Uninstalling,
    Uninstalled,
}

impl From<Screen> for SetupPage {
    fn from(screen: Screen) -> Self {
        match screen {
            Screen::Location => Self::Location,
            Screen::Installing => Self::Installing,
            Screen::Finished => Self::Finished,
            Screen::Failed => Self::Failed,
            Screen::Maintenance => Self::Maintenance,
            Screen::Uninstall => Self::Uninstall,
            Screen::Uninstalling => Self::Uninstalling,
            Screen::Uninstalled => Self::Uninstalled,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PropEnum)]
pub enum SetupAction {
    Install,
    Uninstall,
    Open,
    Retry,
    Rediscover,
    RemoveFiles,
}

impl From<&Action> for SetupAction {
    fn from(action: &Action) -> Self {
        match action {
            Action::Install => Self::Install,
            Action::Uninstall => Self::Uninstall,
            Action::Open => Self::Open,
            Action::Retry => Self::Retry,
            Action::Rediscover => Self::Rediscover,
            Action::RemoveFiles => Self::RemoveFiles,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default, JsObject)]
pub struct SetupProgress {
    pub caption: String,
    pub percent: Option<u32>,
}

impl From<maintenance::Progress> for SetupProgress {
    fn from(progress: maintenance::Progress) -> Self {
        Self {
            caption: progress.caption.into(),
            percent: progress.percent.map(u32::from),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default, JsObject)]
pub struct SetupState {
    pub page: SetupPage,
    pub heading: String,
    pub description: String,
    pub notices: Vec<String>,
    pub action: Option<SetupAction>,
    pub folder: String,
    pub has_log: bool,
    pub progress: Option<SetupProgress>,
}

/// One setup window. Windows Installer owns progress and completion.
#[class]
pub struct Setup {
    session: Option<Session>,
    locale: I18n,
    dark: Option<bool>,
    launch: Launch,
}

impl Setup {
    fn session(&self) -> Result<&Session, String> {
        self.session
            .as_ref()
            .ok_or_else(|| "Maintenance in progress".to_owned())
    }
}

#[class]
impl Setup {
    /// Opens the flow chosen by the executable, with preview state in the development runner.
    pub fn new() -> Result<Self, String> {
        let window = maintenance::Window::open(LAUNCH.get().copied())?;
        Ok(Self {
            launch: window.session.launch,
            session: Some(window.session),
            locale: window.locale,
            dark: window.dark,
        })
    }

    /// The title used by Windows to activate an existing maintenance window.
    pub fn title(&self) -> String {
        maintenance::title(&self.locale, self.launch)
    }

    /// Whether this executable removes the installed product.
    pub fn uninstall(&self) -> bool {
        self.launch == Launch::Uninstall
    }

    /// An explicit preview theme, or null to follow Windows.
    pub fn dark(&self) -> Option<bool> {
        self.dark
    }

    /// The monochrome Cairn logomark.
    pub fn mark() -> String {
        include_str!("../../../../assets/icons/cairn-mark.svg").to_owned()
    }

    /// The title bar wordmark face shared with the search window.
    pub fn wordmark_font() -> Vec<u8> {
        include_bytes!("../../../../assets/fonts/Cormorant-SemiBold.otf").to_vec()
    }

    /// Latin text next to the wordmark uses the regular face.
    pub fn descriptor_font() -> Vec<u8> {
        include_bytes!("../../../../assets/fonts/Cormorant-Regular.otf").to_vec()
    }

    /// The embedded Chinese heading subset.
    pub fn chinese_heading_font() -> Vec<u8> {
        include_bytes!("../../../../assets/fonts/NotoSerifSC-Regular.ttf").to_vec()
    }

    /// Looks up a maintenance label in the Windows UI language.
    pub fn label(&self, key: String) -> String {
        self.locale.get(&key)
    }

    /// Formats the progress percentage with the current locale.
    pub fn percent(&self, value: u32) -> String {
        self.locale
            .format("progress_percent", &[("percent", &value.to_string())])
    }

    /// Returns the current screen and the only applicable primary action.
    pub fn state(&self) -> Result<SetupState, String> {
        let session = self.session()?;
        Ok(SetupState {
            page: session.screen().into(),
            heading: self.locale.get(session.heading()),
            description: session.description(&self.locale),
            notices: session.notices(&self.locale),
            action: session.action().map(SetupAction::from),
            folder: session.folder(),
            has_log: session.log().is_some(),
            progress: session.progress().map(SetupProgress::from),
        })
    }

    /// Returns a localized error for an invalid destination.
    pub fn path_error(&self, path: String) -> Option<String> {
        maintenance::path_error(&path).map(|key| self.locale.get(key))
    }

    /// Opens the Windows folder picker and preserves the input when cancelled.
    pub async fn browse(this: Instance<Self>) -> Result<Option<String>, String> {
        let title = this.with(|client| client.locale.get("location_title"));
        tokio::task::spawn_blocking(move || maintenance::browse(&title))
            .await
            .map_err(|e| e.to_string())
    }

    /// Reads only the log produced by this session.
    pub async fn log(this: Instance<Self>) -> Result<Vec<String>, String> {
        let path = this
            .with(|client| {
                client
                    .session
                    .as_ref()?
                    .log()
                    .map(std::path::Path::to_owned)
            })
            .ok_or("No maintenance log")?;
        tokio::task::spawn_blocking(move || {
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            Ok(String::from_utf8_lossy(&bytes)
                .lines()
                .map(str::to_owned)
                .collect())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Starts Cairn as the signed-in user once installation succeeds.
    pub fn open_installed(&self) -> Result<(), String> {
        self.session()?.open_installed()
    }

    /// Runs the pending action once, outside the render thread.
    pub async fn submit(
        this: Instance<Self>,
        path: String,
        #[args(progress)] progress: Callback<SetupProgress>,
    ) -> Result<SetupState, String> {
        let mut session = this
            .with_mut(|client| client.session.take())
            .ok_or("Maintenance in progress")?;
        let (sender, mut updates) = tokio::sync::watch::channel(SetupProgress::default());
        let worker = tokio::task::spawn_blocking(move || {
            let result = session.submit(path, |event| {
                sender.send_replace(event.into());
            });
            (session, result)
        });
        while updates.changed().await.is_ok() {
            progress.post(updates.borrow_and_update().clone());
        }
        let (session, outcome) = worker.await.map_err(|e| e.to_string())?;
        this.with_mut(|client| {
            client.session = Some(session);
            outcome?;
            client.state()
        })
    }
}
