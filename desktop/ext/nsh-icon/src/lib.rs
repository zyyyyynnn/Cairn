// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! TSX `<Icon>` component for Native Shell (NSH) apps.
//!
//! Derived from `nsh-icon` 0.2.5 (Apache-2.0, see LICENSE).

use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

/// Props of the `Icon` component.
#[derive(Debug, Clone, PartialEq, Props)]
pub struct IconProps {
    /// The icon as an SVG `data:` URI drawn with `currentColor`.
    pub icon: Prop<SharedString>,
    /// Its width and height in points.
    #[prop(default = 16.0)]
    pub size: Prop<f32>,
    /// The width of its lines in the icon's own units.
    pub stroke_width: Prop<Option<f32>>,
    /// What screen readers say for an icon that stands alone; left out, the icon is decorative.
    pub label: Prop<Option<SharedString>>,
}

/// An icon drawn in the inherited text color.
#[component]
pub fn Icon(props: IconProps) -> impl IntoElement {
    svg(move || {
        let src = props.icon.get();
        match props
            .stroke_width
            .get()
            .and_then(|width| with_stroke_width(&src, width))
        {
            Some(uri) => ImageSrc::from(uri),
            None => ImageSrc::from(src),
        }
    })
    .size(move || px(props.size.get()))
    .flex_shrink_0()
    .accessible(move || props.label.get().is_some())
    .accessibility_elements_hidden(move || props.label.get().is_none())
    .role(AccessibilityRole::Image)
    .label(move || props.label.get().unwrap_or_default())
}

fn with_stroke_width(uri: &str, width: f32) -> Option<String> {
    const ATTRIBUTE: &str = "stroke-width='";
    if !(width.is_finite() && width > 0.0) || !uri.contains(ATTRIBUTE) {
        return None;
    }
    let width = width.to_string();
    let mut out = String::with_capacity(uri.len() + 8);
    let mut rest = uri;
    let mut changed = false;
    while let Some(start) = rest.find(ATTRIBUTE) {
        let value = start + ATTRIBUTE.len();
        let end = value + rest[value..].find('\'')?;
        changed |= rest[value..end] != width;
        out.push_str(&rest[..value]);
        out.push_str(&width);
        rest = &rest[end..];
    }
    out.push_str(rest);
    changed.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::with_stroke_width;

    #[test]
    fn a_stroke_width_replaces_every_one() {
        let uri =
            "data:image/svg+xml,%3Csvg stroke-width='2'%3E%3Cpath stroke-width='2'/%3E%3C/svg%3E";
        assert_eq!(
            with_stroke_width(uri, 1.5).as_deref(),
            Some(
                "data:image/svg+xml,%3Csvg stroke-width='1.5'%3E%3Cpath stroke-width='1.5'/%3E%3C/svg%3E"
            )
        );
        assert_eq!(with_stroke_width(uri, 2.0), None);
        assert_eq!(with_stroke_width(uri, f32::NAN), None);
        assert_eq!(with_stroke_width(uri, 0.0), None);
        assert_eq!(
            with_stroke_width("data:image/svg+xml,%3Csvg fill='currentColor'/%3E", 1.0),
            None
        );
    }
}

#[native_module("nsh-icon")]
fn native(registry: &mut Registry) {
    registry.register::<Icon>();
}
