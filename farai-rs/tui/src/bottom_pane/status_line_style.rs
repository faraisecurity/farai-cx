//! Theme-derived styling for the configurable footer statusline.

use ratatui::style::Color;
use ratatui::style::Style;
use ratatui::style::Styled;
use ratatui::text::Span;

use super::status_line_setup::StatusLineItem;
use crate::render::highlight::foreground_style_for_scopes;
use crate::style::readable_color_on;
use crate::style::secondary_text_style;
use crate::terminal_hyperlinks::HyperlinkLine;
use crate::terminal_palette::StdoutColorLevel;
use crate::terminal_palette::effective_stdout_color_level;
use crate::thread_color::thread_color;
use farai_protocol::ThreadId;

pub(crate) const STATUS_LINE_SEPARATOR: &str = " · ";
const STATUS_LINE_COLOR_SATURATION_PERCENT: u16 = 85;
const STATUS_LINE_COLOR_BRIGHTNESS_PERCENT: u16 = 100;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, serde::Deserialize, serde::Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export_to = "ui-extensions.d.ts", rename = "StatusColor")
)]
pub(crate) enum StatusLineAccent {
    #[serde(rename = "status-model")]
    Model,
    #[serde(rename = "status-path")]
    Path,
    #[serde(rename = "status-branch")]
    Branch,
    #[serde(rename = "status-state")]
    State,
    #[serde(rename = "status-usage")]
    Usage,
    #[serde(rename = "status-limit")]
    Limit,
    #[serde(rename = "status-metadata")]
    Metadata,
    #[serde(rename = "status-mode")]
    Mode,
    #[serde(rename = "status-thread")]
    Thread,
    #[serde(rename = "status-progress")]
    Progress,
}

impl StatusLineAccent {
    fn for_item(item: StatusLineItem) -> Self {
        match item {
            StatusLineItem::ModelName
            | StatusLineItem::ModelWithReasoning
            | StatusLineItem::Provider
            | StatusLineItem::Reasoning => Self::Model,
            StatusLineItem::CurrentDir | StatusLineItem::ProjectRoot => Self::Path,
            StatusLineItem::GitBranch
            | StatusLineItem::PullRequestNumber
            | StatusLineItem::BranchChanges => Self::Branch,
            StatusLineItem::Status => Self::State,
            StatusLineItem::ContextRemaining
            | StatusLineItem::ContextUsed
            | StatusLineItem::ContextWindowSize
            | StatusLineItem::UsedTokens
            | StatusLineItem::TotalInputTokens
            | StatusLineItem::TotalOutputTokens
            | StatusLineItem::ThreadCredits
            | StatusLineItem::EstimatedThreadCost => Self::Usage,
            StatusLineItem::FiveHourLimit | StatusLineItem::WeeklyLimit => Self::Limit,
            StatusLineItem::CodexVersion
            | StatusLineItem::Hostname
            | StatusLineItem::SessionId
            | StatusLineItem::Profile => Self::Metadata,
            StatusLineItem::FastMode | StatusLineItem::Daybreak | StatusLineItem::RawOutput => {
                Self::Mode
            }
            StatusLineItem::Permissions => Self::Mode,
            StatusLineItem::ApprovalMode => Self::Mode,
            StatusLineItem::ThreadName
            | StatusLineItem::ThreadTitle
            | StatusLineItem::WorkspaceHeadline => Self::Thread,
            StatusLineItem::TaskProgress => Self::Progress,
        }
    }

    pub(crate) fn scopes(self) -> &'static [&'static str] {
        match self {
            Self::Model => &["entity.name.type", "support.type", "variable"],
            Self::Path => &["string", "markup.underline.link"],
            Self::Branch => &["entity.name.function", "entity.name.tag"],
            Self::State => &["keyword.control", "keyword"],
            Self::Usage => &["constant.numeric", "constant"],
            Self::Limit => &["constant.language", "storage.type"],
            Self::Metadata => &["comment", "constant.other"],
            Self::Mode => &["storage.modifier", "keyword.operator"],
            Self::Thread => &["markup.heading", "entity.name.section"],
            Self::Progress => &["markup.inserted", "constant.numeric"],
        }
    }

    pub(crate) fn fallback_color(self) -> Color {
        match self {
            Self::Model | Self::State | Self::Metadata | Self::Mode => Color::Cyan,
            Self::Path | Self::Usage | Self::Progress => Color::Green,
            Self::Branch | Self::Limit | Self::Thread => Color::Magenta,
        }
    }
}

pub(crate) fn status_line_from_segments<I>(
    segments: I,
    use_theme_colors: bool,
    thread_id: Option<ThreadId>,
    pull_request_url: Option<&str>,
) -> Option<HyperlinkLine>
where
    I: IntoIterator<Item = (StatusLineItem, String)>,
{
    status_line_from_segments_with_resolver(
        segments,
        use_theme_colors,
        thread_id,
        pull_request_url,
        |accent| foreground_style_for_scopes(accent.scopes()),
    )
}

fn status_line_from_segments_with_resolver<I, F>(
    segments: I,
    use_theme_colors: bool,
    thread_id: Option<ThreadId>,
    pull_request_url: Option<&str>,
    theme_style_for_accent: F,
) -> Option<HyperlinkLine>
where
    I: IntoIterator<Item = (StatusLineItem, String)>,
    F: Fn(StatusLineAccent) -> Option<Style>,
{
    let mut line = HyperlinkLine::default();
    for (item, mut text) in segments {
        // Paragraph skips control characters, so they must not enter this single row's link offsets.
        text.retain(|ch| !ch.is_control());
        if !line.line.spans.is_empty() {
            line.line
                .push_span(STATUS_LINE_SEPARATOR.set_style(secondary_text_style()));
        }
        let style = if use_theme_colors
            && matches!(
                item,
                StatusLineItem::ThreadName | StatusLineItem::ThreadTitle
            )
            && let Some(thread_id) = thread_id
        {
            Style::default().fg(thread_color(thread_id))
        } else if use_theme_colors {
            let accent = StatusLineAccent::for_item(item);
            soften_status_line_style(
                theme_style_for_accent(accent)
                    .unwrap_or_else(|| Style::default().fg(accent.fallback_color())),
            )
        } else {
            secondary_text_style()
        };
        let style = if use_theme_colors {
            let foreground = style.fg.unwrap_or(Color::Reset);
            if effective_stdout_color_level() == StdoutColorLevel::Ansi16
                && matches!(foreground, Color::Rgb(..) | Color::Indexed(16..))
            {
                style.fg(StatusLineAccent::for_item(item).fallback_color())
            } else {
                style.fg(readable_color_on(foreground, /*background*/ None))
            }
        } else {
            style
        };
        if item == StatusLineItem::PullRequestNumber {
            line.push_span(Span::styled(text, style.underlined()), pull_request_url);
        } else {
            line.line.push_span(Span::styled(text, style));
        }
    }

    (!line.line.spans.is_empty()).then_some(line)
}

fn soften_status_line_style(mut style: Style) -> Style {
    if let Some(fg) = style.fg {
        style.fg = Some(soften_status_line_color(fg));
    }
    style
}

#[allow(clippy::disallowed_methods)]
fn soften_status_line_color(color: Color) -> Color {
    match color {
        Color::Rgb(r, g, b) => {
            let luma = weighted_luma(r, g, b);
            Color::Rgb(
                soften_rgb_channel(r, luma),
                soften_rgb_channel(g, luma),
                soften_rgb_channel(b, luma),
            )
        }
        Color::LightRed => Color::Red,
        Color::LightGreen => Color::Green,
        Color::LightYellow => Color::Yellow,
        Color::LightBlue => Color::Blue,
        Color::LightMagenta => Color::Magenta,
        Color::LightCyan => Color::Cyan,
        Color::White => Color::Gray,
        Color::Reset
        | Color::Black
        | Color::Red
        | Color::Green
        | Color::Yellow
        | Color::Blue
        | Color::Magenta
        | Color::Cyan
        | Color::Gray
        | Color::DarkGray
        | Color::Indexed(_) => color,
    }
}

fn weighted_luma(r: u8, g: u8, b: u8) -> u16 {
    (77 * u16::from(r) + 150 * u16::from(g) + 29 * u16::from(b)) / 256
}

fn soften_rgb_channel(channel: u8, luma: u16) -> u8 {
    let channel = u16::from(channel);
    let softened = (channel * STATUS_LINE_COLOR_SATURATION_PERCENT
        + luma * (100 - STATUS_LINE_COLOR_SATURATION_PERCENT)
        + 50)
        / 100;

    ((softened * STATUS_LINE_COLOR_BRIGHTNESS_PERCENT + 50) / 100) as u8
}

