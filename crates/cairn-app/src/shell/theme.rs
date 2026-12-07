// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! The search window's view of the shared Cairn theme.
//!
//! Palette policy lives in `cairn-ui`, which the installer also uses. This module adds
//! [`ShellTokens`], the semantic role snapshot a shell view reads once per frame.
//!
//! ## Design notes
//! - Appearance changes go through `cairn_ui::theme` (`apply_appearance`, `set_dark_mode`, `set_zoom`); this module only caches the derived contrast roles those changes invalidate.
//! - `set_zoom` rescales the shell by moving the theme's base font, so type, spacing, control frames and icons keep the relationships they had at 1.0.
//! - `rem` is the pixel length every helper in `crate::app::layout` is a multiple of.
//! - `ShellTokens.control_stroke` is held at 3:1 against the page and muted surfaces.
//! - `row_background`: the selected row keeps the same `row_hover` fill and relies on its foreground and `aria-selected`, not colour alone, to announce selection.
//! - only the contrast-derived roles (`control_stroke`, `warning_ink`) are cached (filled on first use per theme key); every other role is read from the theme per snapshot.

use gpui_kit::component::{ActiveTheme, Theme};
use gpui_kit::gpui::{App, Hsla, Pixels};

pub use cairn_ui::brand::{
    BASE_FONT_PX, BRAND_TITLE_SIZE, HAIRLINE, RADIUS, SERIF_LINE_HEIGHT, SMALL_TEXT_SIZE,
    UI_ICON_SIZE, serif_font, tabular_figures,
};
pub use cairn_ui::locale::system_prefers_dark;
pub use cairn_ui::theme::{control_stroke, overlay_scrollbar, warning_ink};

#[derive(Clone, Copy, Debug)]
pub struct ShellTokens {
    pub background: Hsla,
    pub muted: Hsla,
    pub sidebar: Hsla,
    pub chrome: Hsla,
    pub sidebar_accent: Hsla,
    pub sidebar_accent_foreground: Hsla,
    pub status_bar: Hsla,
    pub table_head: Hsla,
    pub table_head_foreground: Hsla,
    pub control_stroke: Hsla,
    pub foreground: Hsla,
    pub muted_foreground: Hsla,
    pub border: Hsla,
    pub ring: Hsla,
    pub caret: Hsla,
    pub selection: Hsla,
    pub row_hover: Hsla,
    pub warning_ink: Hsla,
    pub badge: Hsla,
    pub badge_foreground: Hsla,
    pub danger: Hsla,
    pub danger_foreground: Hsla,
    pub radius: Pixels,
}

impl ShellTokens {
    pub fn current(cx: &App) -> Self {
        let theme = cx.theme();
        let (stroke, warning) = derived_tokens(theme);
        Self {
            background: theme.background,
            muted: theme.muted,
            sidebar: theme.sidebar,
            chrome: theme.title_bar,
            sidebar_accent: theme.sidebar_accent,
            sidebar_accent_foreground: theme.sidebar_accent_foreground,
            status_bar: theme.status_bar,
            table_head: theme.table_head,
            table_head_foreground: theme.table_head_foreground,
            control_stroke: stroke,
            foreground: theme.foreground,
            muted_foreground: theme.muted_foreground,
            border: theme.border,
            ring: theme.ring,
            caret: theme.caret,
            selection: theme.selection,
            row_hover: theme.list_hover,
            warning_ink: warning,
            badge: theme.secondary,
            badge_foreground: theme.secondary_foreground,
            danger: theme.danger,
            danger_foreground: theme.danger_foreground,
            radius: RADIUS,
        }
    }

    pub fn row_background(&self, is_selected: bool) -> Hsla {
        if is_selected {
            self.row_hover
        } else {
            self.background
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ThemeKey {
    border: Hsla,
    background: Hsla,
    muted: Hsla,
    title_bar: Hsla,
    warning: Hsla,
}

impl ThemeKey {
    fn from_theme(theme: &Theme) -> Self {
        Self {
            border: theme.border,
            background: theme.background,
            muted: theme.muted,
            title_bar: theme.title_bar,
            warning: theme.warning,
        }
    }
}

#[derive(Clone, Copy)]
struct CachedDerivedTokens {
    key: ThemeKey,
    control_stroke: Hsla,
    warning_ink: Hsla,
}

thread_local! {
    static DERIVED_TOKENS: std::cell::RefCell<Option<CachedDerivedTokens>> =
        const { std::cell::RefCell::new(None) };
}

fn derived_tokens(theme: &Theme) -> (Hsla, Hsla) {
    let key = ThemeKey::from_theme(theme);
    DERIVED_TOKENS.with(|cache| {
        if let Some(cached) = &*cache.borrow()
            && cached.key == key
        {
            return (cached.control_stroke, cached.warning_ink);
        }
        let pair = (control_stroke(theme), warning_ink(theme));
        *cache.borrow_mut() = Some(CachedDerivedTokens {
            key,
            control_stroke: pair.0,
            warning_ink: pair.1,
        });
        pair
    })
}
