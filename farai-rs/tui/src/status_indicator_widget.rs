//! A live task status row rendered above the composer while the agent is busy.
//!
//! The row renders a separately owned clock, the optional interrupt hint, and short inline
//! context (for example, the unified-exec background-process summary). Keeping
//! these pieces on one line avoids vertical layout churn in the bottom pane.
//! Hook activity uses the remaining space or its own line on overflow, so it
//! never displaces background-process controls.

use std::time::Duration;
use std::time::Instant;

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::Line;
use ratatui::text::Span;
use ratatui::text::Text;
use ratatui::widgets::Paragraph;
use ratatui::widgets::Widget;
use unicode_width::UnicodeWidthStr;

use crate::app_event_sender::AppEventSender;
use crate::key_hint;
use crate::key_hint::ShortcutHint;
use crate::line_truncation::line_width;
use crate::line_truncation::truncate_line_with_ellipsis;
use crate::line_truncation::truncate_line_with_ellipsis_if_overflow;
use crate::motion::MotionMode;
use crate::motion::ReducedMotionIndicator;
use crate::motion::activity_indicator;
use crate::render::renderable::Renderable;
use crate::text_formatting::capitalize_first;
use crate::text_formatting::contains_rtl_or_arabic_number;
use crate::tui::FrameRequester;
use crate::width::display_width;
use crate::wrapping::RtOptions;
use crate::wrapping::word_wrap_lines;

mod header;
pub(crate) use header::StatusHeader;
mod timer;
pub(crate) use timer::StatusTimer;

#[path = "summary_shimmer.rs"]
mod summary_shimmer;
use summary_shimmer::summary_shimmer;

pub(crate) const STATUS_DETAILS_DEFAULT_MAX_LINES: usize = 3;
const DETAILS_PREFIX: &str = "  └ ";
const HEADING_INTERVAL: Duration = Duration::from_millis(/*millis*/ 3500);

#[derive(Clone, Debug)]
struct HeaderSample {
    header: StatusHeader,
    outgoing: Option<String>,
    next_sample: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusDetailsCapitalization {
    CapitalizeFirst,
    Preserve,
}

/// Displays a single-line in-progress status with optional wrapped details.
#[derive(Clone, Debug)]
pub(crate) struct StatusIndicatorWidget {
    /// Animated header text (defaults to "Working").
    header: StatusHeader,
    header_started_at: Instant,
    prepared_at: Option<Instant>,
    sample: Option<HeaderSample>,
    details: Option<String>,
    details_max_lines: usize,
    /// Optional suffix rendered after the elapsed/interrupt segment.
    inline_message: Option<String>,
    /// Hook activity may move below the status row when it cannot fit in full.
    hook_status_message: Option<String>,
    show_interrupt_hint: bool,
    interrupt_binding: Option<ShortcutHint>,

    app_event_tx: AppEventSender,
    frame_requester: FrameRequester,
    animations_enabled: bool,
    effects: farai_config::types::TuiEffects,
}

// Format elapsed seconds into a compact human-friendly form used by the status line.
// Examples: 0s, 59s, 1m 00s, 59m 59s, 1h 00m 00s, 2h 03m 09s
pub fn fmt_elapsed_compact(elapsed_secs: u64) -> String {
    if elapsed_secs < 60 {
        return format!("{elapsed_secs}s");
    }
    if elapsed_secs < 3600 {
        let minutes = elapsed_secs / 60;
        let seconds = elapsed_secs % 60;
        return format!("{minutes}m {seconds:02}s");
    }
    let hours = elapsed_secs / 3600;
    let minutes = (elapsed_secs % 3600) / 60;
    let seconds = elapsed_secs % 60;
    format!("{hours}h {minutes:02}m {seconds:02}s")
}

impl StatusIndicatorWidget {
    pub(crate) fn new(
        app_event_tx: AppEventSender,
        frame_requester: FrameRequester,
        animations_enabled: bool,
        effects: farai_config::types::TuiEffects,
    ) -> Self {
        Self {
            header: String::from("Working").into(),
            header_started_at: Instant::now(),
            prepared_at: None,
            sample: None,
            details: None,
            details_max_lines: STATUS_DETAILS_DEFAULT_MAX_LINES,
            inline_message: None,
            hook_status_message: None,
            show_interrupt_hint: true,
            interrupt_binding: Some(key_hint::plain(KeyCode::Esc).into()),
            app_event_tx,
            frame_requester,
            animations_enabled,
            effects,
        }
    }

    pub(crate) fn interrupt(&self) {
        self.app_event_tx.interrupt();
    }

    pub(crate) fn set_motion_preferences(&mut self, tui: &farai_config::types::Tui) {
        self.animations_enabled = tui.animations;
        self.effects = tui.effects;
    }

    fn shimmer_motion(&self) -> MotionMode {
        MotionMode::from_animations_enabled(self.animations_enabled && self.effects.shimmer)
    }

    /// Use the same heading and transition time for layout and painting.
    pub(crate) fn prepare_frame(&mut self, now: Instant) {
        self.prepared_at = Some(now);
        if self.shimmer_motion() == MotionMode::Reduced
            || summary_shimmer::palette(self.header()).is_none()
        {
            self.sample = None;
            return;
        }
        let sample = self.sample.get_or_insert_with(|| HeaderSample {
            header: self.header.clone(),
            outgoing: None,
            next_sample: None,
        });
        let due = sample.next_sample.unwrap_or(now);
        if !self.header.is_reasoning() || now < due {
            return;
        }
        // Keep the first heading's clock even when a frame is drawn late.
        let late = (now.duration_since(due).as_nanos() % HEADING_INTERVAL.as_nanos()) as u64;
        sample.next_sample = Some(now + HEADING_INTERVAL - Duration::from_nanos(late));
        if sample.header != self.header {
            let previous = std::mem::replace(&mut sample.header, self.header.clone());
            if previous.text != self.header.text {
                sample.outgoing = Some(previous.text);
                self.header_started_at = now;
            }
        }
    }

    fn header_spans(&self, now: Instant, columns: usize) -> Vec<Span<'static>> {
        summary_shimmer(
            self.header(),
            now.saturating_duration_since(self.header_started_at),
            self.shimmer_motion(),
            columns,
            self.sample.as_ref(),
        )
    }

    /// Update the animated header label (left of the brackets).
    pub(crate) fn update_header(&mut self, header: impl Into<StatusHeader>) {
        let header = header.into();
        if !header.is_reasoning() && self.header != header {
            self.sample = None;
        }
        if self.sample.is_none() && self.header.text != header.text {
            self.header_started_at = Instant::now();
        }
        self.header = header;
    }

    pub(crate) fn extend_reasoning(&mut self, item_id: Option<&str>, part: usize, summary: &str) {
        if let Some(sample) = &mut self.sample {
            sample.header.extend(item_id, part, summary);
        }
    }

    /// Update the details text shown below the header.
    pub(crate) fn update_details(
        &mut self,
        details: Option<String>,
        capitalization: StatusDetailsCapitalization,
        max_lines: usize,
    ) {
        self.details_max_lines = max_lines.max(1);
        self.details = details
            .filter(|details| !details.is_empty())
            .map(|details| {
                let trimmed = details.trim_start();
                match capitalization {
                    StatusDetailsCapitalization::CapitalizeFirst => capitalize_first(trimmed),
                    StatusDetailsCapitalization::Preserve => trimmed.to_string(),
                }
            });
    }

    /// Update the inline suffix text shown after the elapsed/interrupt hint.
    ///
    /// Callers should provide plain, already-contextualized text. Passing
    /// verbose status prose here can cause frequent width truncation and hide
    /// the more important elapsed/interrupt hint.
    pub(crate) fn update_inline_message(&mut self, message: Option<String>) {
        self.inline_message = message
            .map(|message| message.trim().to_string())
            .filter(|message| !message.is_empty());
    }

    pub(crate) fn update_hook_status_message(&mut self, message: Option<String>) {
        self.hook_status_message = message;
    }

    pub(crate) fn header(&self) -> &str {
        &self.header.text
    }

    #[cfg(test)]
    pub(crate) fn details(&self) -> Option<&str> {
        self.details.as_deref()
    }

    pub(crate) fn set_interrupt_hint_visible(&mut self, visible: bool) {
        self.show_interrupt_hint = visible;
    }

    pub(crate) fn set_interrupt_binding(&mut self, binding: Option<ShortcutHint>) {
        self.interrupt_binding = binding;
    }

    pub(crate) fn with_timer<'a>(&'a self, timer: &'a StatusTimer) -> StatusIndicator<'a> {
        StatusIndicator {
            row: self,
            timer,
            show_interrupt_hint: self.show_interrupt_hint,
        }
    }

    /// Wrap the details text into a fixed width and return the lines, truncating if necessary.
    fn wrapped_details_lines(&self, width: u16) -> Vec<Line<'static>> {
        let Some(details) = self.details.as_deref() else {
            return Vec::new();
        };
        if width == 0 {
            return Vec::new();
        }

        let prefix_width = UnicodeWidthStr::width(DETAILS_PREFIX);
        let opts = RtOptions::new(usize::from(width))
            .initial_indent(Line::from(DETAILS_PREFIX.dim()))
            .subsequent_indent(Line::from(Span::from(" ".repeat(prefix_width)).dim()))
            .break_words(/*break_words*/ true);

        let mut out = word_wrap_lines(details.lines().map(|line| vec![line.dim()]), opts);

        if out.len() > self.details_max_lines {
            out.truncate(self.details_max_lines);
            if let Some(last) = out.last_mut() {
                *last = truncate_line_with_ellipsis(std::mem::take(last), usize::from(width)).dim();
            }
        }

        out
    }
}

pub(crate) struct StatusIndicator<'a> {
    show_interrupt_hint: bool,
    row: &'a StatusIndicatorWidget,
    timer: &'a StatusTimer,
}

impl StatusIndicator<'_> {
    pub(crate) fn without_interrupt_hint(mut self) -> Self {
        self.show_interrupt_hint = false;
        self
    }

    // Share width decisions between height measurement and rendering, including
    // wide Unicode characters, remapped interrupt hints, and elapsed-time text.
    fn lines(&self, width: u16) -> Vec<Line<'static>> {
        let row = self.row;
        let now = row.prepared_at.unwrap_or_else(Instant::now);
        let elapsed_duration = self.timer.display_elapsed_at(now);
        let pretty_elapsed = fmt_elapsed_compact(elapsed_duration.as_secs());
        let progress =
            MotionMode::from_animations_enabled(row.animations_enabled && row.effects.progress);
        let mut spans = Vec::with_capacity(5);
        let mut label_columns = usize::from(width);
        if let Some(indicator) = activity_indicator(
            Some(self.timer.last_resume_at),
            progress,
            ReducedMotionIndicator::Hidden,
        ) {
            label_columns = label_columns.saturating_sub(indicator.width() + 1);
            spans.push(indicator);
            spans.push(" ".into());
        }
        spans.extend(row.header_spans(now, label_columns));
        if !spans.is_empty() {
            spans.push(" ".into());
        }
        if self.show_interrupt_hint
            && let Some(interrupt_binding) = row.interrupt_binding
        {
            spans.push(format!("({pretty_elapsed} • ").dim());
            spans.extend(interrupt_binding.spans());
            spans.push(" to interrupt)".dim());
        } else {
            spans.push(format!("({pretty_elapsed})").dim());
        }
        if let Some(message) = &row.inline_message {
            // Keep optional context after elapsed/interrupt text so that core
            // interrupt affordances stay in a fixed visual location.
            spans.push(" · ".dim());
            spans.push(message.clone().dim());
        }

        let mut header = Line::from(spans);
        let mut hook_overflow = None;
        if let Some(message) = &row.hook_status_message {
            if line_width(&header) + display_width(" · ") + display_width(message)
                <= usize::from(width)
            {
                header.spans.extend([" · ".dim(), message.clone().dim()]);
            } else {
                hook_overflow = Some(truncate_line_with_ellipsis_if_overflow(
                    Line::from(vec![DETAILS_PREFIX.dim(), message.clone().dim()]),
                    usize::from(width),
                ));
            }
        }
        let mut lines = Vec::new();
        lines.push(truncate_line_with_ellipsis_if_overflow(
            header,
            usize::from(width),
        ));
        lines.extend(hook_overflow);
        lines.extend(row.wrapped_details_lines(width));
        lines
    }
}

impl Renderable for StatusIndicator<'_> {
    fn desired_height(&self, width: u16) -> u16 {
        self.lines(width).len() as u16
    }

    fn render(&self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let animated = self.row.animations_enabled
            && (self.row.effects.progress
                || (self.row.effects.shimmer && !contains_rtl_or_arabic_number(self.row.header())));
        let delay = if animated {
            Some(Duration::from_millis(32))
        } else {
            self.timer.next_tick_delay(Instant::now())
        };
        if let Some(delay) = delay {
            self.row.frame_requester.schedule_frame_in(delay);
        }
        Paragraph::new(Text::from(self.lines(area.width))).render(area, buf);
    }
}


#[cfg(test)]
#[path = "status_indicator_widget/effects_tests.rs"]
mod effects_tests;
