use crossterm::event::KeyCode;
use farai_core_plugin_common::installed::PLUGINS_CACHE_DIR;
use farai_utils_path_uri::PathUri;
use ratatui::buffer::Buffer;
use ratatui::layout::Constraint;
use ratatui::layout::Layout;
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::Line;
use ratatui::widgets::Widget;
use ratatui::widgets::WidgetRef;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

use super::picker_rows::render_rows_single_line;
use super::picker_usage::SelectionHistory;
use super::popup_consts::MAX_POPUP_ROWS;
use super::scroll_state::ScrollState;
use super::selection_popup_common::GenericDisplayRow;
use crate::key_hint;
use crate::text_formatting::truncate_text;
use farai_utils_fuzzy_match::fold_for_match;
use farai_utils_fuzzy_match::fuzzy_match;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MentionItem {
    pub(crate) display_name: String,
    pub(crate) description: Option<String>,
    pub(crate) insert_text: String,
    pub(crate) search_terms: Vec<String>,
    pub(crate) path: Option<String>,
    pub(crate) category_tag: Option<String>,
    pub(crate) sort_rank: u8,
}

pub(super) fn prepare_cloud_skills(
    skills: &mut Vec<farai_core_plugin_common::remote::AccountSkill>,
) {
    skills.retain(|skill| {
        !skill.name.trim().is_empty()
            && (skill
                .name
                .bytes()
                .all(crate::mention_codec::is_mention_name_char)
                || skill.plugin_name.is_some()
                    && skill.name.chars().count() <= 64
                    && !skill.name.contains(['<', '>'])
                    && !skill.name.chars().any(char::is_control))
    });
    let mut counts = HashMap::new();
    for skill in skills.iter() {
        *counts.entry(skill.name.clone()).or_insert(0usize) += 1;
    }
    for skill in skills.iter_mut() {
        if counts[&skill.name] > 1
            && let Some(uri) = &skill.uri
        {
            let id = uri
                .trim_start_matches("skill://user/")
                .trim_start_matches("skill://system/");
            skill.description = Some(match &skill.description {
                Some(description) => format!("{id} · {description}"),
                None => id.to_string(),
            });
        }
    }
}

impl From<&farai_core_plugin_common::remote::AccountSkill> for MentionItem {
    fn from(skill: &farai_core_plugin_common::remote::AccountSkill) -> Self {
        let name = &skill.name;
        let alias = crate::mention_codec::cloud_skill_mention_name(name);
        let (search_terms, category_tag) = match &skill.plugin_name {
            Some(plugin) => (vec![alias.clone(), plugin.clone()], format!("[{plugin}]")),
            None if skill
                .uri
                .as_deref()
                .is_none_or(|uri| uri.starts_with("skill://system/")) =>
            {
                (vec![name.clone()], "[ChatGPT skill]".to_string())
            }
            None => (vec![name.clone()], "[Cloud skill]".to_string()),
        };
        MentionItem {
            display_name: name.clone(),
            description: skill.description.clone(),
            insert_text: format!("${alias}"),
            search_terms,
            path: skill.uri.clone(),
            category_tag: Some(category_tag),
            sort_rank: 1,
        }
    }
}

/// The best fuzzy match for a mention and the display-name positions that can be highlighted.
///
/// `display_name_indices` is absent when only an alternate search term matched.
pub(crate) struct MentionMatch {
    display_name_indices: Option<Vec<usize>>,
    score: i32,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum MatchTier {
    Exact,
    Prefix,
    Fuzzy,
}

impl MentionItem {
    /// Matches the display name first, then falls back to the best distinct search term.
    pub(crate) fn fuzzy_match_query(&self, query: &str) -> Option<MentionMatch> {
        if let Some((indices, score)) = fuzzy_match(&self.display_name, query) {
            Some(MentionMatch {
                display_name_indices: Some(indices),
                score,
            })
        } else {
            self.search_terms
                .iter()
                .filter(|term| *term != &self.display_name)
                .filter_map(|term| fuzzy_match(term, query).map(|(_indices, score)| score))
                .min()
                .map(|score| MentionMatch {
                    display_name_indices: None,
                    score,
                })
        }
    }

    fn match_tier(&self, folded_query: &str) -> MatchTier {
        let display_name = fold_for_match(&self.display_name);
        let insert_name = fold_for_match(
            self.insert_text
                .strip_prefix('$')
                .unwrap_or(&self.insert_text),
        );
        if display_name == folded_query || insert_name == folded_query {
            MatchTier::Exact
        } else if display_name.starts_with(folded_query) || insert_name.starts_with(folded_query) {
            MatchTier::Prefix
        } else {
            MatchTier::Fuzzy
        }
    }
}

const MENTION_NAME_TRUNCATE_LEN: usize = 28;

pub(crate) struct SkillPopup {
    query: String,
    mentions: Vec<MentionItem>,
    frequencies: HashMap<String, usize>,
    plugin_cache_roots: Vec<PathBuf>,
    state: ScrollState,
}

impl SkillPopup {
    pub(crate) fn new(mentions: Vec<MentionItem>) -> Self {
        Self {
            query: String::new(),
            mentions,
            frequencies: HashMap::new(),
            plugin_cache_roots: Vec::new(),
            state: ScrollState::new(),
        }
    }

    pub(super) fn with_frequencies(mut self, usage: &SelectionHistory) -> Self {
        if let Some(home) = usage.farai_home() {
            let root = home.join(PLUGINS_CACHE_DIR);
            // Skill discovery returns canonical paths rendered for the app server API.
            if let Ok(canonical) =
                dunce::canonicalize(&root).and_then(PathUri::from_host_native_path)
            {
                self.plugin_cache_roots
                    .push(canonical.inferred_native_path_string().into());
            }
            self.plugin_cache_roots.push(root);
        }
        for (path, count) in usage.frequencies() {
            let key = self.plugin_skill_key(&path).unwrap_or(path);
            *self.frequencies.entry(key).or_default() += count;
        }
        self
    }

    fn plugin_skill_key(&self, path: &str) -> Option<String> {
        let skill = Path::new(path);
        let relative = self
            .plugin_cache_roots
            .iter()
            .find_map(|root| skill.strip_prefix(root).ok())?;
        let mut parts = relative.components();
        if let (
            Some(Component::Normal(marketplace)),
            Some(Component::Normal(plugin)),
            Some(Component::Normal(_version)),
        ) = (parts.next(), parts.next(), parts.next())
            && parts
                .as_path()
                .file_name()
                .is_some_and(|name| name == "SKILL.md")
        {
            let mut key = Path::new(marketplace).join(plugin).join("*");
            key.extend(parts.map(Component::as_os_str));
            return Some(format!("plugin-skill://{}", key.display()));
        }
        None
    }

    pub(crate) fn set_mentions(&mut self, mentions: Vec<MentionItem>) {
        if self.mentions == mentions {
            return;
        }
        let selected = self.selected_mention().cloned();
        self.mentions = mentions;
        if let Some(selected) = selected
            && let Some(index) = self.filtered_items().iter().position(|&i| {
                let item = &self.mentions[i];
                item.path == selected.path
                    && (item.path.is_some() || item.insert_text == selected.insert_text)
            })
        {
            self.state.selected_idx = Some(index);
        }
        self.clamp_selection();
    }

    pub(crate) fn set_query(&mut self, query: &str) {
        self.query = query.to_string();
        self.clamp_selection();
    }

    pub(crate) fn calculate_required_height(&self, _width: u16) -> u16 {
        let rows = self.rows_from_matches(self.filtered());
        let visible = rows.len().clamp(1, MAX_POPUP_ROWS);
        (visible as u16).saturating_add(/*rhs*/ 3)
    }

    pub(crate) fn move_up(&mut self) {
        let len = self.filtered_items().len();
        self.state.move_up_wrap(len);
        self.state.ensure_visible(len, MAX_POPUP_ROWS.min(len));
    }

    pub(crate) fn move_down(&mut self) {
        let len = self.filtered_items().len();
        self.state.move_down_wrap(len);
        self.state.ensure_visible(len, MAX_POPUP_ROWS.min(len));
    }

    pub(crate) fn selected_mention(&self) -> Option<&MentionItem> {
        let matches = self.filtered_items();
        let idx = self.state.selected_idx?;
        let mention_idx = matches.get(idx)?;
        self.mentions.get(*mention_idx)
    }

    fn clamp_selection(&mut self) {
        let len = self.filtered_items().len();
        self.state.clamp_selection(len);
        self.state.ensure_visible(len, MAX_POPUP_ROWS.min(len));
    }

    fn filtered_items(&self) -> Vec<usize> {
        self.filtered().into_iter().map(|(idx, _, _)| idx).collect()
    }

    fn rows_from_matches(
        &self,
        matches: Vec<(usize, Option<Vec<usize>>, i32)>,
    ) -> Vec<GenericDisplayRow> {
        matches
            .into_iter()
            .enumerate()
            .map(|(visible_idx, (idx, indices, _score))| {
                let mention = &self.mentions[idx];
                let name = truncate_text(&mention.display_name, MENTION_NAME_TRUNCATE_LEN);
                GenericDisplayRow {
                    category_tag: mention.category_tag.clone(),
                    selection_style: Some(super::picker_style::selection_style()),
                    name,
                    name_prefix_spans: vec![
                        if self.state.selected_idx == Some(visible_idx) {
                            "› "
                        } else {
                            "  "
                        }
                        .into(),
                    ],
                    match_indices: indices,
                    description: mention
                        .description
                        .as_ref()
                        .filter(|description| !description.is_empty())
                        .cloned(),
                    ..Default::default()
                }
            })
            .collect()
    }

    fn filtered(&self) -> Vec<(usize, Option<Vec<usize>>, i32)> {
        let filter = self.query.trim();
        let folded_filter = fold_for_match(filter);
        let mut out: Vec<(usize, Option<Vec<usize>>, i32)> = Vec::new();

        for (idx, mention) in self.mentions.iter().enumerate() {
            if filter.is_empty() {
                out.push((idx, None, 0));
                continue;
            }

            if let Some(mention_match) = mention.fuzzy_match_query(filter) {
                out.push((idx, mention_match.display_name_indices, mention_match.score));
            }
        }

        out.sort_by_cached_key(|(idx, indices, score)| {
            let mention = &self.mentions[*idx];
            let tier = if filter.is_empty() {
                MatchTier::Fuzzy
            } else {
                mention.match_tier(&folded_filter)
            };
            let frequency = mention
                .path
                .as_deref()
                .and_then(|path| {
                    let key = self.plugin_skill_key(path);
                    self.frequencies.get(key.as_deref().unwrap_or(path))
                })
                .copied()
                .unwrap_or_default();
            (
                tier,
                Reverse(frequency),
                indices.is_none(),
                *score,
                mention.sort_rank,
                &mention.display_name,
            )
        });

        out
    }
}

impl WidgetRef for SkillPopup {
    fn render_ref(&self, area: Rect, buf: &mut Buffer) {
        let (list_area, hint_area) = if area.height > 1 {
            let [list_area, hint_area] =
                Layout::vertical([Constraint::Length(area.height - 1), Constraint::Length(1)])
                    .areas(area);
            (list_area, Some(hint_area))
        } else {
            (area, None)
        };
        let rows = self.rows_from_matches(self.filtered());
        render_rows_single_line(
            list_area,
            buf,
            &rows,
            &self.state,
            MAX_POPUP_ROWS,
            "no matches",
        );
        if let Some(hint_area) = hint_area {
            let hint_area = Rect {
                x: hint_area.x + 2,
                y: hint_area.y,
                width: hint_area.width.saturating_sub(2),
                height: hint_area.height,
            };
            skill_popup_hint_line().render(hint_area, buf);
        }
    }
}

fn skill_popup_hint_line() -> Line<'static> {
    Line::from(vec![
        key_hint::plain(KeyCode::Enter).into(),
        " insert · ".dim(),
        key_hint::plain(KeyCode::Esc).into(),
        " close".dim(),
    ])
}

