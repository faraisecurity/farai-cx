use crate::terminal_hyperlinks::HyperlinkLine;
use crate::terminal_hyperlinks::HyperlinkRows;
use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::Line;

use crate::key_hint;
use crate::render::renderable::Renderable;
use crate::wrapping::RtOptions;
use crate::wrapping::adaptive_wrap_lines;

/// Widget that displays pending steers plus follow-up inputs held while a turn is in progress.
///
/// The widget renders pending steers first, then rejected steers that will be
/// resubmitted at end of turn, then ordinary queued user messages. Pending
/// steers explain that they will be submitted after the next tool/result
/// boundary unless the user invokes the interrupt binding to send them
/// immediately. The edit hint at the bottom only appears when there are actual
/// queued user inputs to pop back into the composer. The displayed binding is
/// configurable via [`set_edit_binding`](Self::set_edit_binding).
pub(crate) struct PendingInputPreview {
    pub(super) painted_steer_hint: std::cell::Cell<bool>,
    pub pending_steers: Vec<String>,
    pub rejected_steers: Vec<String>,
    pub queued_messages: Vec<String>,
    /// Key combination rendered in the hint line. Defaults to Shift+Left.
    pub(super) edit_binding: Option<key_hint::ShortcutHint>,
    /// Key combination rendered for immediately interrupting and sending steers.
    interrupt_binding: Option<key_hint::ShortcutHint>,
}

enum QuestionPresence {
    Absent,
    Present,
}

const PREVIEW_LINE_LIMIT: usize = 3;

impl PendingInputPreview {
    pub(crate) fn new() -> Self {
        Self {
            painted_steer_hint: Default::default(),
            pending_steers: Vec::new(),
            rejected_steers: Vec::new(),
            queued_messages: Vec::new(),
            edit_binding: Some(key_hint::shift(KeyCode::Left).into()),
            interrupt_binding: Some(key_hint::plain(KeyCode::Esc).into()),
        }
    }

    /// Replace the keybinding shown in the hint line at the bottom of the
    /// queued-messages list.  The caller is responsible for also wiring the
    /// corresponding key event handler.
    pub(crate) fn set_edit_binding(&mut self, binding: Option<key_hint::ShortcutHint>) {
        self.edit_binding = binding;
    }

    pub(crate) fn set_interrupt_binding(&mut self, binding: Option<key_hint::ShortcutHint>) {
        self.interrupt_binding = binding;
    }

    fn push_truncated_preview_lines(
        lines: &mut Vec<HyperlinkLine>,
        wrapped: Vec<HyperlinkLine>,
        overflow_line: Line<'static>,
    ) {
        let wrapped_len = wrapped.len();
        lines.extend(wrapped.into_iter().take(PREVIEW_LINE_LIMIT));
        if wrapped_len > PREVIEW_LINE_LIMIT {
            lines.push(HyperlinkLine::new(overflow_line));
        }
    }

    fn push_section_header(lines: &mut Vec<HyperlinkLine>, width: u16, header: Line<'static>) {
        let mut spans = vec!["• ".dim()];
        spans.extend(header.spans);
        lines.extend(crate::terminal_hyperlinks::plain_hyperlink_lines(
            adaptive_wrap_lines(
                std::iter::once(Line::from(spans)),
                RtOptions::new(width as usize).subsequent_indent(Line::from("  ".dim())),
            ),
        ));
    }

    fn layout(&self, width: u16, questions: QuestionPresence) -> (HyperlinkRows, Option<usize>) {
        let has_questions = matches!(questions, QuestionPresence::Present);
        if (self.pending_steers.is_empty()
            && self.rejected_steers.is_empty()
            && self.queued_messages.is_empty()
            && !has_questions)
            || width < 4
        {
            return (HyperlinkRows::from(Vec::new()), None);
        }

        let mut lines = vec![];
        let mut hint_height = None;

        if !self.pending_steers.is_empty() {
            let mut header = vec!["Messages to be submitted after next tool call".into()];
            if let Some(interrupt_binding) = self.interrupt_binding {
                header.push(" (press ".dim());
                header.extend(interrupt_binding.spans());
                header.push(" to interrupt and send immediately)".dim());
            }
            Self::push_section_header(&mut lines, width, Line::from(header));

            hint_height = self.interrupt_binding.map(|_| lines.len());

            for steer in &self.pending_steers {
                let wrapped = wrap_preview_lines(
                    steer
                        .lines()
                        .take(PREVIEW_LINE_LIMIT + 1)
                        .map(|line| Line::from(line.to_owned().dim())),
                    RtOptions::new(width as usize)
                        .initial_indent(Line::from("  ↳ ".dim()))
                        .subsequent_indent(Line::from("    ")),
                );
                Self::push_truncated_preview_lines(&mut lines, wrapped, Line::from("    …".dim()));
            }
        }

        if !self.rejected_steers.is_empty() {
            if !lines.is_empty() {
                lines.push(HyperlinkLine::new(Line::from("")));
            }
            Self::push_section_header(
                &mut lines,
                width,
                "Messages to be submitted at end of turn".into(),
            );

            for steer in &self.rejected_steers {
                let wrapped = wrap_preview_lines(
                    steer
                        .lines()
                        .take(PREVIEW_LINE_LIMIT + 1)
                        .map(|line| Line::from(line.to_owned().dim())),
                    RtOptions::new(width as usize)
                        .initial_indent(Line::from("  ↳ ".dim()))
                        .subsequent_indent(Line::from("    ")),
                );
                Self::push_truncated_preview_lines(&mut lines, wrapped, Line::from("    …".dim()));
            }
        }

        if !self.queued_messages.is_empty() || has_questions {
            if !lines.is_empty() {
                lines.push(HyperlinkLine::new(Line::from("")));
            }
            Self::push_section_header(&mut lines, width, "Queued follow-up inputs".into());

            for message in &self.queued_messages {
                let wrapped = wrap_preview_lines(
                    message
                        .lines()
                        .take(PREVIEW_LINE_LIMIT + 1)
                        .map(|line| Line::from(line.to_owned().dim().italic())),
                    RtOptions::new(width as usize)
                        .initial_indent(Line::from("  ↳ ".dim()))
                        .subsequent_indent(Line::from("    ")),
                );
                Self::push_truncated_preview_lines(
                    &mut lines,
                    wrapped,
                    Line::from("    …".dim().italic()),
                );
            }
        }

        if !self.queued_messages.is_empty()
            && !has_questions
            && let Some(edit_binding) = self.edit_binding
        {
            let mut hint = Line::from("    ");
            hint.spans.extend(edit_binding.spans());
            hint.spans.push(" edit last queued message".dim());
            lines.push(HyperlinkLine::new(hint));
        }

        (HyperlinkRows::from(lines), hint_height)
    }

    fn render_preview(&self, area: Rect, buf: &mut Buffer, questions: QuestionPresence) {
        let (rows, hint_height) = self.layout(area.width, questions);
        rows.render(area, buf);
        self.painted_steer_hint
            .set(hint_height.is_some_and(|height| height <= usize::from(area.height)));
    }
}

/// Preserve complete destinations while clipping oversized tokens to the preview width.
fn wrap_preview_lines(
    lines: impl IntoIterator<Item = Line<'static>>,
    options: RtOptions<'static>,
) -> Vec<HyperlinkLine> {
    lines
        .into_iter()
        .enumerate()
        .flat_map(|(index, line)| {
            let source = crate::terminal_hyperlinks::annotate_web_urls_in_line(line);
            let options = if index == 0 {
                options.clone()
            } else {
                options
                    .clone()
                    .initial_indent(options.subsequent_indent.clone())
            };
            let width = options.width;
            let wrapped = crate::wrapping::adaptive_wrap_line_with_source(&source.line, options);
            let mut lines = crate::terminal_hyperlinks::remap_source_wrapped_line(&source, wrapped);
            for line in &mut lines {
                line.line =
                    crate::line_truncation::truncate_line_to_width(line.line.clone(), width);
                let visible_width = crate::line_truncation::line_width(&line.line);
                line.hyperlinks.retain_mut(|link| {
                    link.columns.end = link.columns.end.min(visible_width);
                    !link.columns.is_empty()
                });
            }
            lines
        })
        .collect()
}

impl Renderable for PendingInputPreview {
    fn render(&self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }

        self.render_preview(area, buf, QuestionPresence::Absent);
    }

    fn desired_height(&self, width: u16) -> u16 {
        self.layout(width, QuestionPresence::Absent)
            .0
            .desired_height(width)
    }
}

/// Pending questions keep the follow-up group visible and provide its navigation hint.
pub(super) struct PendingInputPreviewContent<'a>(pub(super) &'a PendingInputPreview);

impl Renderable for PendingInputPreviewContent<'_> {
    fn render(&self, area: Rect, buf: &mut Buffer) {
        self.0.render_preview(area, buf, QuestionPresence::Present);
    }

    fn desired_height(&self, width: u16) -> u16 {
        self.0
            .layout(width, QuestionPresence::Present)
            .0
            .desired_height(width)
    }
}

