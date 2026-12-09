// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use crate::app::{CairnApp, window_activation::WindowActivationKind};
use crate::shell::command_groups::GroupCommand;
use crate::shell::settings::AppSettings;
use gpui_kit::gpui::{App, Context, HeadlessAppContext, PlatformTextSystem, Window};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

pub(crate) fn with_test_app(test: impl FnOnce(&mut App)) {
    thread_local! {
        static TEXT_SYSTEM: Arc<dyn PlatformTextSystem> = {
            #[cfg(windows)]
            {
                gpui_kit::platform::current_platform(false).text_system()
            }
            #[cfg(not(windows))]
            {
                gpui_kit::platform::current_platform(true).text_system()
            }
        };
    }

    let text_system = TEXT_SYSTEM.with(std::clone::Clone::clone);
    let mut cx = HeadlessAppContext::new(text_system);
    cx.update(test);
}

#[derive(Default)]
pub(crate) struct TestWindowActivation {
    visible: Cell<bool>,
    foreground: Cell<bool>,
    hide_count: Cell<usize>,
    show_count: Cell<usize>,
}

impl TestWindowActivation {
    pub(crate) fn new() -> Self {
        Self {
            visible: Cell::new(true),
            foreground: Cell::new(true),
            hide_count: Cell::new(0),
            show_count: Cell::new(0),
        }
    }

    pub(crate) fn set_foreground(&self, foreground: bool) {
        self.foreground.set(foreground);
    }

    pub(crate) fn hide_count(&self) -> usize {
        self.hide_count.get()
    }

    pub(crate) fn show_count(&self) -> usize {
        self.show_count.get()
    }

    pub(crate) fn hide(&self) {
        self.visible.set(false);
        self.foreground.set(false);
        self.hide_count.set(self.hide_count.get() + 1);
    }

    pub(crate) fn show(&self) {
        self.visible.set(true);
        self.foreground.set(true);
        self.show_count.set(self.show_count.get() + 1);
    }

    pub(crate) fn is_visible_and_foreground(&self) -> bool {
        self.visible.get() && self.foreground.get()
    }
}

impl CairnApp {
    pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        Self::new_with_test_activation(window, cx, Rc::new(TestWindowActivation::new()))
    }

    pub fn new_with_test_activation(
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        activation: Rc<TestWindowActivation>,
    ) -> Self {
        let bundle = crate::startup::startup_bundle(&[], AppSettings::default(), false);
        Self::new_with_activation(
            bundle,
            Rc::new(WindowActivationKind::Test(activation)),
            window,
            cx,
        )
    }
}

pub(crate) trait GroupCommandTestExt {
    fn shortcut(self) -> Option<&'static str>;
}

impl GroupCommandTestExt for GroupCommand {
    fn shortcut(self) -> Option<&'static str> {
        let action = self.action()?;
        let action_name = action.name();
        crate::shell::commands::key_bindings()
            .into_iter()
            .find(|entry| entry.action == action_name)
            .map(|entry| entry.shortcut)
    }
}

pub(crate) fn all_commands() -> Vec<GroupCommand> {
    vec![
        GroupCommand::OpenSelected,
        GroupCommand::RenameSelected,
        GroupCommand::RestoreSelected,
        GroupCommand::RevealLocation,
        GroupCommand::ShowProperties,
        GroupCommand::DeleteSelected,
        GroupCommand::CopyPaths,
        GroupCommand::CopyNames,
        GroupCommand::SelectAll,
    ]
}

pub(crate) fn label_carries_mnemonic(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    for (index, ch) in chars.iter().enumerate() {
        if !matches!(ch, '(' | '（') {
            continue;
        }
        let inner: String = chars[index + 1..]
            .iter()
            .take_while(|c| **c != ')' && **c != '）')
            .filter(|c| **c != '&' && !c.is_whitespace())
            .collect();
        let mut letters = inner.chars();
        if let (Some(letter), None) = (letters.next(), letters.next())
            && letter.is_ascii_alphabetic()
        {
            return true;
        }
    }
    false
}
