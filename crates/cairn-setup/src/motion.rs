// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Presentation-only motion state and element builders for the installer and uninstaller.

use std::cell::Cell;
use std::time::Duration;

use cairn_ui::brand::tabular_figures;
use gpui_kit::base::motion::{Presence, Transition, TransitionState};
use gpui_kit::component::h_flex;
use gpui_kit::gpui::{
    Animation, AnimationExt as _, AnyElement, App, ElementId, Hsla, InteractiveElement as _,
    IntoElement, ParentElement, Pixels, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, px, relative,
};

use crate::model::PathProblem;

pub(crate) const PERCENT_DIGITS_MARKER: &str = "\u{E001}";

pub(crate) const PAGE_EXIT: Duration = Duration::from_millis(120);
pub(crate) const PAGE_ENTER: Duration = Duration::from_millis(220);
pub(crate) const FOOTER_EXIT: Duration = Duration::from_millis(90);
pub(crate) const FOOTER_ENTER: Duration = Duration::from_millis(160);
pub(crate) const FOOTER_ENTER_DELAY: Duration = Duration::from_millis(20);
pub(crate) const NOTICE_ENTER: Duration = Duration::from_millis(120);
pub(crate) const STAGE_EXIT: Duration = Duration::from_millis(90);
pub(crate) const STAGE_ENTER: Duration = Duration::from_millis(140);
pub(crate) const STAGE_ENTER_DELAY: Duration = Duration::from_millis(20);
pub(crate) const CAPTION_SLIDE: Pixels = px(4.0);
pub(crate) const DIGIT_ROLL: Duration = Duration::from_millis(140);
pub(crate) const DIGIT_TRAVEL: f32 = 0.65;
pub(crate) const INLINE_APPEAR: Duration = Duration::from_millis(120);
pub(crate) const COMPLETION_HOLD: Duration = Duration::from_millis(240);
pub(crate) const PROGRESS_SWEEP: Duration = Duration::from_millis(1800);
const PROGRESS_BAR_MS: u64 = 240;
pub(crate) const PROGRESS_BAR: Duration = Duration::from_millis(PROGRESS_BAR_MS);
const COMPLETION_SETTLE_MARGIN_MS: u64 = 40;
pub(crate) const COMPLETION_SETTLE: Duration =
    Duration::from_millis(PROGRESS_BAR_MS + COMPLETION_SETTLE_MARGIN_MS);
pub(crate) const PROGRESS_MORPH: Duration = Duration::from_millis(200);

pub(crate) fn progress_percent(previous: Option<f32>, current: u32, total: u32) -> Option<f32> {
    if total == 0 {
        return None;
    }
    let next = (current as f32 / total as f32 * 100.0).clamp(0.0, 100.0);
    Some(previous.map_or(next, |value| value.max(next)))
}

pub(crate) fn visible_progress(progress: Option<f32>) -> f32 {
    progress.unwrap_or(0.0).min(99.0)
}

pub(crate) fn fade_enter(duration: Duration) -> Transition {
    cairn_ui::motion::flow_enter(duration)
}

pub(crate) fn fade_exit(duration: Duration) -> Transition {
    cairn_ui::motion::flow_exit(duration)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CaptionSwap {
    current: SharedString,
    previous: Option<SharedString>,
    epoch: u64,
    counter: u64,
}

impl CaptionSwap {
    fn new(initial: impl Into<SharedString>) -> Self {
        Self {
            current: initial.into(),
            previous: None,
            epoch: 0,
            counter: 0,
        }
    }

    pub(crate) fn current(&self) -> &SharedString {
        &self.current
    }

    fn reset(&mut self, initial: impl Into<SharedString>) {
        self.current = initial.into();
        self.previous = None;
        self.epoch = 0;
    }

    fn advance(&mut self, next: impl Into<SharedString>) {
        let next = next.into();
        if next == self.current {
            return;
        }
        self.counter += 1;
        self.previous = Some(self.current.clone());
        self.current = next;
        self.epoch = self.counter;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DigitSlot {
    pub(crate) previous: Option<u8>,
    pub(crate) current: u8,
    pub(crate) epoch: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReelState {
    Hidden,
    Visible {
        appear_epoch: u64,
        value: u8,
        hundreds: Option<DigitSlot>,
        tens: Option<DigitSlot>,
        ones: DigitSlot,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PercentReel {
    appear_counter: u64,
    digit_counter: u64,
    state: ReelState,
}

impl PercentReel {
    fn new(initial: Option<f32>) -> Self {
        let state = match initial {
            Some(value) => {
                let value = quantize_percent(value);
                ReelState::Visible {
                    appear_epoch: 0,
                    value,
                    hundreds: (value >= 100).then_some(DigitSlot {
                        previous: None,
                        current: value / 100,
                        epoch: 0,
                    }),
                    tens: (value >= 10).then_some(DigitSlot {
                        previous: None,
                        current: value / 10 % 10,
                        epoch: 0,
                    }),
                    ones: DigitSlot {
                        previous: None,
                        current: value % 10,
                        epoch: 0,
                    },
                }
            }
            None => ReelState::Hidden,
        };
        Self {
            appear_counter: 0,
            digit_counter: 0,
            state,
        }
    }

    fn reset(&mut self) {
        self.state = ReelState::Hidden;
    }

    fn advance_slot(counter: &mut u64, slot: &mut Option<DigitSlot>, next: Option<u8>) {
        match (slot.take(), next) {
            (_, None) => {}
            (None, Some(digit)) => {
                *counter += 1;
                *slot = Some(DigitSlot {
                    previous: None,
                    current: digit,
                    epoch: *counter,
                });
            }
            (Some(current), Some(digit)) if current.current == digit => *slot = Some(current),
            (Some(current), Some(digit)) => {
                *counter += 1;
                *slot = Some(DigitSlot {
                    previous: Some(current.current),
                    current: digit,
                    epoch: *counter,
                });
            }
        }
    }

    fn update(&mut self, raw: f32) {
        let next = quantize_percent(raw);
        let next_hundreds = (next >= 100).then_some(next / 100);
        let next_tens = (next >= 10).then_some(next / 10 % 10);
        let next_ones = next % 10;

        match &mut self.state {
            ReelState::Hidden => {
                self.appear_counter += 1;
                self.state = ReelState::Visible {
                    appear_epoch: self.appear_counter,
                    value: next,
                    hundreds: next_hundreds.map(|digit| DigitSlot {
                        previous: None,
                        current: digit,
                        epoch: 0,
                    }),
                    tens: next_tens.map(|digit| DigitSlot {
                        previous: None,
                        current: digit,
                        epoch: 0,
                    }),
                    ones: DigitSlot {
                        previous: None,
                        current: next_ones,
                        epoch: 0,
                    },
                };
            }
            ReelState::Visible {
                value,
                hundreds,
                tens,
                ones,
                ..
            } => {
                if *value == next {
                    return;
                }
                Self::advance_slot(&mut self.digit_counter, hundreds, next_hundreds);
                Self::advance_slot(&mut self.digit_counter, tens, next_tens);
                if ones.current != next_ones {
                    self.digit_counter += 1;
                    *ones = DigitSlot {
                        previous: Some(ones.current),
                        current: next_ones,
                        epoch: self.digit_counter,
                    };
                }
                *value = next;
            }
        }
    }

    fn morph_epoch(&self) -> Option<u64> {
        match self.state {
            ReelState::Visible { appear_epoch, .. } if appear_epoch > 0 => Some(appear_epoch),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn value(&self) -> Option<u8> {
        match self.state {
            ReelState::Hidden => None,
            ReelState::Visible { value, .. } => Some(value),
        }
    }

    #[cfg(test)]
    pub(crate) fn slots(&self) -> Option<(Option<DigitSlot>, Option<DigitSlot>, DigitSlot)> {
        match self.state {
            ReelState::Hidden => None,
            ReelState::Visible {
                hundreds,
                tens,
                ones,
                ..
            } => Some((hundreds, tens, ones)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PagePhase {
    Settled,
    Exiting,
    Entering,
}

struct BarTransition {
    state: TransitionState<f32>,
    seeded: Cell<bool>,
}

impl BarTransition {
    fn new(seeded: bool) -> Self {
        Self {
            state: TransitionState::default(),
            seeded: Cell::new(seeded),
        }
    }

    fn reset(&mut self) {
        self.state = TransitionState::default();
        self.seeded.set(false);
    }

    fn sample(&self, target_percent: f32, window: &mut Window, cx: &mut App) -> f32 {
        let target = (target_percent / 100.0).clamp(0.0, 1.0);
        if !self.seeded.get() {
            self.state
                .sample(0.0, Transition::new(PROGRESS_BAR), window, cx);
            self.seeded.set(true);
        }
        self.state
            .sample(target, Transition::new(PROGRESS_BAR), window, cx)
            .value
            .clamp(0.0, 1.0)
    }
}

pub(crate) struct SetupMotion {
    transition_epoch: u64,
    page_phase: PagePhase,
    path_error: Option<PathProblem>,
    path_notice_epoch: u64,
    path_error_previous: Option<PathProblem>,
    caption: CaptionSwap,
    percent: PercentReel,
    bar: BarTransition,
}

impl SetupMotion {
    pub(crate) fn new(
        initial_caption: impl Into<SharedString>,
        initial_progress: Option<f32>,
    ) -> Self {
        Self {
            transition_epoch: 0,
            page_phase: PagePhase::Settled,
            path_error: None,
            path_notice_epoch: 0,
            path_error_previous: None,
            caption: CaptionSwap::new(initial_caption),
            percent: PercentReel::new(initial_progress),
            bar: BarTransition::new(initial_progress.is_some()),
        }
    }

    pub(crate) fn begin_exit(&mut self) {
        self.transition_epoch += 1;
        self.page_phase = PagePhase::Exiting;
    }

    pub(crate) fn begin_enter(&mut self) {
        self.page_phase = PagePhase::Entering;
    }

    pub(crate) fn settle(&mut self) {
        self.page_phase = PagePhase::Settled;
    }

    pub(crate) fn set_path_error(&mut self, next: Option<PathProblem>) {
        if next != self.path_error {
            self.path_error_previous = self.path_error;
            self.path_error = next;
            self.path_notice_epoch += 1;
        }
    }

    pub(crate) fn reset_progress(&mut self, initial_caption: impl Into<SharedString>) {
        self.caption.reset(initial_caption);
        self.percent.reset();
        self.bar.reset();
    }

    pub(crate) fn set_caption(&mut self, next: impl Into<SharedString>) {
        self.caption.advance(next);
    }

    pub(crate) fn set_progress(&mut self, value: f32) {
        self.percent.update(value);
    }

    pub(crate) fn bar_fraction(
        &self,
        target_percent: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> f32 {
        self.bar.sample(target_percent, window, cx)
    }

    pub(crate) fn progress_mode(
        &self,
        determinate: bool,
        reduce_motion: bool,
        fraction: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> ProgressMode {
        if !determinate {
            return ProgressMode::Indeterminate;
        }
        if reduce_motion {
            return ProgressMode::Determinate { fraction };
        }
        match self.percent.morph_epoch() {
            Some(epoch) if epoch > 0 => {
                let morph = sample_fade("setup-progress-morph", epoch, PROGRESS_MORPH, window, cx);
                if morph < 1.0 {
                    ProgressMode::Morphing {
                        sweep_opacity: 1.0 - morph,
                        fraction,
                    }
                } else {
                    ProgressMode::Determinate { fraction }
                }
            }
            _ => ProgressMode::Determinate { fraction },
        }
    }

    pub(crate) fn transition_epoch(&self) -> u64 {
        self.transition_epoch
    }

    pub(crate) fn page_phase(&self) -> PagePhase {
        self.page_phase
    }

    pub(crate) fn is_settled(&self) -> bool {
        self.page_phase == PagePhase::Settled
    }

    pub(crate) fn is_transitioning(&self) -> bool {
        self.page_phase != PagePhase::Settled
    }

    #[cfg(test)]
    pub(crate) fn path_notice_epoch(&self) -> u64 {
        self.path_notice_epoch
    }

    pub(crate) fn caption(&self) -> &CaptionSwap {
        &self.caption
    }

    pub(crate) fn percent(&self) -> &PercentReel {
        &self.percent
    }

    pub(crate) fn path_error(&self) -> Option<PathProblem> {
        self.path_error
    }

    #[cfg(test)]
    pub(crate) fn path_error_previous(&self) -> Option<PathProblem> {
        self.path_error_previous
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DigitRollFrame {
    pub(crate) incoming_y: Pixels,
    pub(crate) outgoing_y: Pixels,
    pub(crate) incoming_opacity: f32,
    pub(crate) outgoing_opacity: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CaptionFrames {
    pub(crate) incoming_y: Pixels,
    pub(crate) outgoing_y: Pixels,
    pub(crate) incoming_opacity: f32,
    pub(crate) outgoing_opacity: f32,
}

pub(crate) fn quantize_percent(raw: f32) -> u8 {
    raw.round().clamp(0.0, 100.0) as u8
}

pub(crate) fn split_percent_pattern(formatted: &str) -> (&str, &str) {
    match formatted.split_once(PERCENT_DIGITS_MARKER) {
        Some((prefix, suffix)) => (
            prefix.trim_end_matches(['\u{2068}', '\u{2069}']),
            suffix.trim_start_matches(['\u{2068}', '\u{2069}']),
        ),
        None => ("", formatted.trim_matches(['\u{2068}', '\u{2069}'])),
    }
}

pub(crate) fn digit_roll_frame(progress: f32, slot_height: Pixels) -> DigitRollFrame {
    let p = progress.clamp(0.0, 1.0);
    let travel = slot_height * DIGIT_TRAVEL;
    DigitRollFrame {
        incoming_y: travel * (1.0 - p),
        outgoing_y: -travel * p,
        incoming_opacity: ((p - 0.1) / 0.9).clamp(0.0, 1.0),
        outgoing_opacity: (1.0 - p * 1.25).clamp(0.0, 1.0),
    }
}

pub(crate) fn caption_swap_frames(exit_progress: f32, enter_progress: f32) -> CaptionFrames {
    let exit_p = exit_progress.clamp(0.0, 1.0);
    let enter_p = enter_progress.clamp(0.0, 1.0);
    CaptionFrames {
        incoming_y: CAPTION_SLIDE * (1.0 - enter_p),
        outgoing_y: -CAPTION_SLIDE * exit_p,
        incoming_opacity: enter_p,
        outgoing_opacity: 1.0 - exit_p,
    }
}

pub(crate) fn sample_progress(
    prefix: &'static str,
    epoch: u64,
    transition: Transition,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    if epoch == 0 {
        return 1.0;
    }
    Presence::new(ElementId::NamedInteger(prefix.into(), epoch), true)
        .transition(transition)
        .sample(window, cx)
        .progress
        .clamp(0.0, 1.0)
}

pub(crate) fn sample_fade(
    prefix: &'static str,
    epoch: u64,
    duration: Duration,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    sample_progress(prefix, epoch, fade_enter(duration), window, cx)
}

fn crossfade_stack<E>(
    container: E,
    frames: CaptionFrames,
    outgoing: Option<AnyElement>,
    incoming: AnyElement,
) -> AnyElement
where
    E: ParentElement + IntoElement,
{
    let mut stack = container;
    if frames.outgoing_opacity > 0.0
        && let Some(outgoing) = outgoing
    {
        stack = stack.child(outgoing);
    }
    stack.child(incoming).into_any_element()
}

pub(crate) fn render_stage_caption(
    swap: &CaptionSwap,
    text_color: Hsla,
    line_height: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let container = div()
        .id("setup-stage-caption")
        .role(Role::Status)
        .relative()
        .flex_1()
        .min_w_0()
        .h(line_height)
        .overflow_hidden();

    if swap.epoch == 0 || cx.reduce_motion() {
        return container
            .child(
                div()
                    .text_sm()
                    .line_height(line_height)
                    .text_color(text_color)
                    .child(swap.current.clone()),
            )
            .into_any_element();
    }

    let exit_p = sample_progress(
        "setup-stage-out",
        swap.epoch,
        fade_exit(STAGE_EXIT),
        window,
        cx,
    );

    let enter_p = sample_progress(
        "setup-stage-in",
        swap.epoch,
        fade_enter(STAGE_ENTER).delay(STAGE_ENTER_DELAY),
        window,
        cx,
    );

    let frames = caption_swap_frames(exit_p, enter_p);
    let outgoing = if exit_p < 1.0 {
        swap.previous.as_ref().map(|prev| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .h(line_height)
                .top(frames.outgoing_y)
                .opacity(frames.outgoing_opacity)
                .text_sm()
                .line_height(line_height)
                .text_color(text_color)
                .child(prev.clone())
                .into_any_element()
        })
    } else {
        None
    };
    let incoming = div()
        .relative()
        .h(line_height)
        .top(frames.incoming_y)
        .opacity(frames.incoming_opacity)
        .text_sm()
        .line_height(line_height)
        .text_color(text_color)
        .child(swap.current.clone())
        .into_any_element();
    crossfade_stack(container, frames, outgoing, incoming)
}

#[derive(Clone, Copy)]
pub(crate) struct PathNoticeColors {
    pub(crate) danger: Hsla,
    pub(crate) summary: Hsla,
}

fn notice_is_alert(state: Option<PathProblem>, absolute: bool) -> bool {
    state.is_some() && !absolute
}

pub(crate) fn render_path_notice(
    motion: &SetupMotion,
    colors: PathNoticeColors,
    line_height: Pixels,
    window: &mut Window,
    cx: &mut App,
    resolve: impl Fn(Option<PathProblem>) -> String,
) -> AnyElement {
    let layer = |state: Option<PathProblem>, opacity: f32, top: Pixels, absolute: bool| {
        let color = if state.is_some() {
            colors.danger
        } else {
            colors.summary
        };
        let layer = div()
            .text_sm()
            .line_height(line_height)
            .text_color(color)
            .opacity(opacity)
            .child(resolve(state));
        let layer = if absolute {
            layer.absolute().left_0().right_0()
        } else {
            layer.relative()
        };
        let layer = layer.top(top);
        if notice_is_alert(state, absolute) {
            layer
                .id("setup-path-error")
                .role(Role::Alert)
                .into_any_element()
        } else {
            layer.into_any_element()
        }
    };
    if motion.path_notice_epoch == 0 || cx.reduce_motion() {
        return layer(motion.path_error, 1.0, px(0.0), false);
    }
    let exit_p = sample_progress(
        "setup-path-out",
        motion.path_notice_epoch,
        fade_exit(STAGE_EXIT),
        window,
        cx,
    );
    let enter_p = sample_progress(
        "setup-path-in",
        motion.path_notice_epoch,
        fade_enter(NOTICE_ENTER),
        window,
        cx,
    );
    let frames = caption_swap_frames(exit_p, enter_p);
    let outgoing = (exit_p < 1.0).then(|| {
        layer(
            motion.path_error_previous,
            frames.outgoing_opacity,
            frames.outgoing_y,
            true,
        )
    });
    let incoming = layer(
        motion.path_error,
        frames.incoming_opacity,
        frames.incoming_y,
        false,
    );
    crossfade_stack(div().relative(), frames, outgoing, incoming)
}

#[derive(Clone, Copy)]
pub(crate) struct ProgressColors {
    pub(crate) foreground: Hsla,
    pub(crate) border: Hsla,
    pub(crate) muted: Hsla,
}

pub(crate) const PROGRESS_INDETERMINATE_WIDTH: f32 = 0.28;
const PROGRESS_TRACK_HEIGHT: Pixels = px(10.0);
const PROGRESS_TRACK_RADIUS: Pixels = px(2.0);
const PROGRESS_TRACK_BORDER: Pixels = px(0.5);

pub(crate) fn indeterminate_left(phase: f32, reduce_motion: bool) -> f32 {
    if reduce_motion {
        (1.0 - PROGRESS_INDETERMINATE_WIDTH) / 2.0
    } else {
        phase * (1.0 + PROGRESS_INDETERMINATE_WIDTH) - PROGRESS_INDETERMINATE_WIDTH
    }
}

fn sweep_segment(foreground: Hsla, id: &'static str, reduce_motion: bool) -> AnyElement {
    let segment = div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(relative(PROGRESS_INDETERMINATE_WIDTH))
        .rounded(PROGRESS_TRACK_RADIUS)
        .bg(foreground);
    if reduce_motion {
        segment
            .left(relative(indeterminate_left(0.0, true)))
            .into_any_element()
    } else {
        segment
            .with_animation(
                id,
                Animation::new(PROGRESS_SWEEP).repeat(),
                |element, phase| element.left(relative(indeterminate_left(phase, false))),
            )
            .into_any_element()
    }
}

fn progress_fill(foreground: Hsla, fraction: f32) -> AnyElement {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .left_0()
        .w(relative(fraction.clamp(0.0, 1.0)))
        .rounded(PROGRESS_TRACK_RADIUS)
        .bg(foreground)
        .into_any_element()
}

#[derive(Clone, Copy)]
pub(crate) enum ProgressMode {
    Indeterminate,
    Determinate { fraction: f32 },
    Morphing { sweep_opacity: f32, fraction: f32 },
}

pub(crate) fn render_progress_track(
    colors: ProgressColors,
    id: &'static str,
    reduce_motion: bool,
    mode: ProgressMode,
) -> AnyElement {
    let (sweep_opacity, fill_fraction) = match mode {
        ProgressMode::Indeterminate => (Some(1.0), None),
        ProgressMode::Determinate { fraction } => (None, Some(fraction)),
        ProgressMode::Morphing {
            sweep_opacity,
            fraction,
        } => (Some(sweep_opacity), Some(fraction)),
    };
    let mut track = div()
        .relative()
        .w_full()
        .h(PROGRESS_TRACK_HEIGHT)
        .rounded(PROGRESS_TRACK_RADIUS)
        .border(PROGRESS_TRACK_BORDER)
        .border_color(colors.border)
        .bg(colors.muted)
        .overflow_hidden();
    if let Some(opacity) = sweep_opacity {
        track = track.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right_0()
                .opacity(opacity)
                .child(sweep_segment(colors.foreground, id, reduce_motion)),
        );
    }
    if let Some(fraction) = fill_fraction {
        track = track.child(progress_fill(colors.foreground, fraction));
    }
    track.into_any_element()
}

pub(crate) fn render_percent_reel(
    reel: &PercentReel,
    pattern: &str,
    text_color: Hsla,
    line_height: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let ReelState::Visible {
        appear_epoch,
        hundreds,
        tens,
        ones,
        ..
    } = reel.state
    else {
        return None;
    };

    let appear_alpha = sample_fade(
        "setup-percent-appear",
        appear_epoch,
        INLINE_APPEAR,
        window,
        cx,
    );
    let (prefix, suffix) = split_percent_pattern(pattern);

    let mut row = h_flex()
        .items_center()
        .flex_shrink_0()
        .h(line_height)
        .text_sm()
        .line_height(line_height)
        .text_color(text_color)
        .font_features(tabular_figures())
        .opacity(appear_alpha);

    if !prefix.is_empty() {
        row = row.child(prefix.to_string());
    }
    if let Some(hundreds) = hundreds {
        row = row.child(render_digit_slot(
            "setup-digit-hundreds",
            hundreds,
            line_height,
            window,
            cx,
        ));
    }
    if let Some(tens) = tens {
        row = row.child(render_digit_slot(
            "setup-digit-tens",
            tens,
            line_height,
            window,
            cx,
        ));
    }
    row = row.child(render_digit_slot(
        "setup-digit-ones",
        ones,
        line_height,
        window,
        cx,
    ));
    if !suffix.is_empty() {
        row = row.child(suffix.to_string());
    }

    Some(row.into_any_element())
}

fn render_digit_slot(
    prefix: &'static str,
    slot: DigitSlot,
    slot_height: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let wrapper = div()
        .relative()
        .h(slot_height)
        .line_height(slot_height)
        .overflow_hidden();

    if slot.epoch == 0 || cx.reduce_motion() {
        return wrapper.child(digit_str(slot.current)).into_any_element();
    }

    let progress = sample_fade(prefix, slot.epoch, DIGIT_ROLL, window, cx);
    let frame = digit_roll_frame(progress, slot_height);

    let mut el = wrapper;
    if progress < 1.0
        && let Some(prev) = slot.previous
    {
        el = el.child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .h(slot_height)
                .line_height(slot_height)
                .top(frame.outgoing_y)
                .opacity(frame.outgoing_opacity)
                .child(digit_str(prev)),
        );
    }

    el.child(
        div()
            .relative()
            .h(slot_height)
            .line_height(slot_height)
            .top(frame.incoming_y)
            .opacity(frame.incoming_opacity)
            .child(digit_str(slot.current)),
    )
    .into_any_element()
}

fn digit_str(digit: u8) -> &'static str {
    match digit {
        0 => "0",
        1 => "1",
        2 => "2",
        3 => "3",
        4 => "4",
        5 => "5",
        6 => "6",
        7 => "7",
        8 => "8",
        9 => "9",
        _ => "0",
    }
}

#[cfg(test)]
mod tests {
    use super::{
        PERCENT_DIGITS_MARKER, PercentReel, SetupMotion, caption_swap_frames, digit_roll_frame,
        notice_is_alert, progress_percent, split_percent_pattern, visible_progress,
    };
    use gpui_kit::gpui::px;

    #[test]
    fn progress_never_moves_backwards_when_msi_resets_an_action() {
        assert_eq!(progress_percent(None, 0, 100), Some(0.0));
        assert_eq!(progress_percent(Some(42.0), 0, 100), Some(42.0));
        let forward = progress_percent(Some(42.0), 60, 100).expect("known total");
        assert!((forward - 60.0).abs() < 0.001, "{forward}");
        assert_eq!(progress_percent(Some(60.0), 10, 100), Some(60.0));
        assert_eq!(progress_percent(Some(60.0), 0, 0), None);
    }

    #[test]
    fn the_working_bar_never_claims_completion() {
        assert_eq!(visible_progress(None), 0.0);
        assert_eq!(visible_progress(Some(42.0)), 42.0);
        assert_eq!(visible_progress(Some(100.0)), 99.0);
    }

    #[test]
    fn caption_swap_deduplicates_and_resets_the_outgoing_caption() {
        let mut motion = SetupMotion::new("Preparing", None);
        assert_eq!(motion.caption().previous, None);

        motion.set_caption("Preparing");
        assert_eq!(motion.caption().previous, None);

        motion.set_caption("Copying files");
        assert_eq!(motion.caption().previous.as_deref(), Some("Preparing"));
        assert_eq!(motion.caption().current().as_ref(), "Copying files");

        motion.reset_progress("Preparing");
        assert_eq!(motion.caption().previous, None);
        assert_eq!(motion.caption().current().as_ref(), "Preparing");

        motion.set_caption("Finishing");
        assert_eq!(motion.caption().previous.as_deref(), Some("Preparing"));
        assert_eq!(motion.caption().current().as_ref(), "Finishing");
    }

    #[test]
    fn morph_epoch_marks_each_determinate_stretch() {
        let mut motion = SetupMotion::new("Preparing", None);
        assert_eq!(motion.percent.morph_epoch(), None);

        motion.set_progress(0.0);
        assert_eq!(motion.percent.morph_epoch(), Some(1));
        motion.set_progress(42.0);
        assert_eq!(motion.percent.morph_epoch(), Some(1));

        motion.reset_progress("Preparing");
        assert_eq!(motion.percent.morph_epoch(), None);

        motion.set_progress(0.0);
        assert_eq!(motion.percent.morph_epoch(), Some(2));

        let preset = SetupMotion::new("Copying files", Some(42.0));
        assert_eq!(preset.percent.morph_epoch(), None);
    }

    #[test]
    fn bar_seed_starts_set_only_for_preset_progress() {
        let mut motion = SetupMotion::new("Preparing", None);
        assert!(!motion.bar.seeded.get());

        motion.reset_progress("Preparing");
        assert!(!motion.bar.seeded.get());

        let preset = SetupMotion::new("Copying files", Some(42.0));
        assert!(preset.bar.seeded.get());
    }

    #[test]
    fn path_notice_keeps_the_outgoing_state() {
        use crate::model::PathProblem;

        let mut motion = SetupMotion::new("Preparing", None);
        assert_eq!(motion.path_error(), None);
        assert_eq!(motion.path_error_previous(), None);
        let epoch = motion.path_notice_epoch();

        motion.set_path_error(Some(PathProblem::Empty));
        assert_eq!(motion.path_error(), Some(PathProblem::Empty));
        assert_eq!(motion.path_error_previous(), None);
        assert_eq!(motion.path_notice_epoch(), epoch + 1);

        motion.set_path_error(Some(PathProblem::Empty));
        assert_eq!(motion.path_error_previous(), None);
        assert_eq!(motion.path_notice_epoch(), epoch + 1);

        motion.set_path_error(None);
        assert_eq!(motion.path_error(), None);
        assert_eq!(motion.path_error_previous(), Some(PathProblem::Empty));
    }

    #[test]
    fn outgoing_notice_layers_never_claim_alert() {
        use crate::model::PathProblem;

        assert!(notice_is_alert(Some(PathProblem::Empty), false));
        assert!(!notice_is_alert(Some(PathProblem::Empty), true));
        assert!(!notice_is_alert(
            Some(PathProblem::OutsideProgramFiles),
            true
        ));
        assert!(!notice_is_alert(None, false));
        assert!(!notice_is_alert(None, true));
    }

    #[test]
    fn percent_reel_rolls_only_changed_digits() {
        let mut reel = PercentReel::new(None);
        assert_eq!(reel.value(), None);

        reel.update(8.0);
        let (_, tens, ones) = reel.slots().expect("visible at 8%");
        assert!(tens.is_none());
        assert_eq!(ones.current, 8);
        assert_eq!(ones.previous, None);

        reel.update(9.0);
        let (_, tens, ones) = reel.slots().expect("visible at 9%");
        assert!(tens.is_none());
        assert_eq!(ones.previous, Some(8));
        assert_eq!(ones.current, 9);

        reel.update(10.0);
        let (_, tens, ones) = reel.slots().expect("visible at 10%");
        let tens = tens.expect("tens slot");
        assert_eq!(tens.previous, None);
        assert_eq!(tens.current, 1);
        assert_eq!(ones.previous, Some(9));
        assert_eq!(ones.current, 0);

        reel.update(14.0);
        let (_, tens_14, ones_14) = reel.slots().expect("visible at 14%");
        let tens_14 = tens_14.expect("tens slot");
        assert_eq!(tens_14.previous, None);
        assert_eq!(tens_14.current, 1);
        assert_eq!(ones_14.previous, Some(0));
        assert_eq!(ones_14.current, 4);

        reel.update(14.4);
        assert_eq!(reel.slots(), Some((None, Some(tens_14), ones_14)));

        reel.update(24.0);
        let (_, tens_24, ones_24) = reel.slots().expect("visible at 24%");
        let tens_24 = tens_24.expect("tens slot");
        assert_eq!(tens_24.previous, Some(1));
        assert_eq!(tens_24.current, 2);
        assert_eq!(ones_24, ones_14);

        reel.update(68.0);
        let (_, tens_68, ones_68) = reel.slots().expect("visible at 68%");
        let tens_68 = tens_68.expect("tens slot");
        assert_eq!(tens_68.previous, Some(2));
        assert_eq!(tens_68.current, 6);
        assert_eq!(ones_68.previous, Some(4));
        assert_eq!(ones_68.current, 8);

        reel.reset();
        assert_eq!(reel.value(), None);
        reel.update(12.0);
        let (_, tens_retry, ones_retry) = reel.slots().expect("visible after reset");
        assert_eq!(tens_retry.expect("tens slot").current, 1);
        assert_eq!(ones_retry.current, 2);
        assert_eq!(ones_retry.previous, None);

        let preset = PercentReel::new(Some(42.0));
        let (_, preset_tens, preset_ones) = preset.slots().expect("preset visible");
        assert_eq!(preset_tens.expect("tens").current, 4);
        assert_eq!(preset_ones.current, 2);
        assert_eq!(preset_ones.previous, None);
    }

    #[test]
    fn percent_reel_adds_hundreds_only_at_completion() {
        let mut reel = PercentReel::new(None);
        reel.update(99.0);
        let (hundreds, tens, ones) = reel.slots().expect("visible at 99%");
        assert!(hundreds.is_none());
        assert_eq!(tens.expect("tens slot").current, 9);
        assert_eq!(ones.current, 9);

        reel.update(100.0);
        let (hundreds, tens, ones) = reel.slots().expect("visible at 100%");
        assert_eq!(hundreds.expect("hundreds slot").current, 1);
        assert_eq!(tens.expect("tens slot").previous, Some(9));
        assert_eq!(tens.expect("tens slot").current, 0);
        assert_eq!(ones.previous, Some(9));
        assert_eq!(ones.current, 0);
    }

    #[test]
    fn percent_pattern_splitting_strips_fluent_isolate_markers() {
        let isolated = format!("\u{2068}{PERCENT_DIGITS_MARKER}\u{2069}%");
        assert_eq!(split_percent_pattern(&isolated), ("", "%"));
        let prefixed = format!("% \u{2068}{PERCENT_DIGITS_MARKER}\u{2069}");
        assert_eq!(split_percent_pattern(&prefixed), ("% ", ""));
    }

    #[test]
    fn optical_roll_and_caption_frames_hit_exact_endpoints() {
        let height = px(20.0);
        let start = digit_roll_frame(0.0, height);
        assert_eq!(start.outgoing_y, px(0.0));
        assert_eq!(start.outgoing_opacity, 1.0);
        assert!(start.incoming_y > px(0.0));
        assert_eq!(start.incoming_opacity, 0.0);

        let end = digit_roll_frame(1.0, height);
        assert_eq!(end.incoming_y, px(0.0));
        assert_eq!(end.incoming_opacity, 1.0);
        assert_eq!(end.outgoing_opacity, 0.0);

        let cap_start = caption_swap_frames(0.0, 0.0);
        assert_eq!(cap_start.outgoing_y, px(0.0));
        assert_eq!(cap_start.outgoing_opacity, 1.0);
        assert_eq!(cap_start.incoming_opacity, 0.0);

        let cap_end = caption_swap_frames(1.0, 1.0);
        assert_eq!(cap_end.incoming_y, px(0.0));
        assert_eq!(cap_end.incoming_opacity, 1.0);
        assert_eq!(cap_end.outgoing_opacity, 0.0);
    }
}
