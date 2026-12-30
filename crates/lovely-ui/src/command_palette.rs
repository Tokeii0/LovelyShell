//! Command Palette (`Ctrl+Shift+P`): fuzzy search over actions, themes, profiles, tabs, snippets, and SSH hosts.

use cpui::{IconName, Key, Sizing, Ui};
use lovely_config::KeyAction;

use crate::theme_bridge::UiTokens;
use crate::widgets::{empty_state, hairline_divider, keycap_badge, modal_backdrop, modal_card};

/// Category grouping shown as a compact badge inside Command Palette rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaletteCategory {
    Action,
    Theme,
    Profile,
    Tab,
    Snippet,
    Ssh,
}

impl PaletteCategory {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Action => "操作",
            Self::Theme => "主题",
            Self::Profile => "新建终端",
            Self::Tab => "标签",
            Self::Snippet => "片段",
            Self::Ssh => "SSH",
        }
    }

    pub const fn icon(self) -> IconName {
        match self {
            Self::Action => IconName::Terminal,
            Self::Theme => IconName::Palette,
            Self::Profile => IconName::PlusCircle,
            Self::Tab => IconName::SplitView,
            Self::Snippet => IconName::Code,
            Self::Ssh => IconName::Server,
        }
    }
}

/// Single searchable entry in the Command Palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    pub id: String,
    pub category: PaletteCategory,
    pub title: String,
    /// Invisible searchable keywords (ASCII aliases, pinyin hints, hostnames, commands).
    pub keywords: String,
    pub shortcut: Option<String>,
    pub icon: Option<IconName>,
    pub action: Option<KeyAction>,
}

impl PaletteItem {
    /// Construct a palette entry for a built-in [`KeyAction`].
    pub fn for_action(action: KeyAction, shortcut: Option<String>) -> Self {
        Self {
            id: format!("action:{action:?}"),
            category: PaletteCategory::Action,
            title: action.label().to_string(),
            keywords: action_keywords(action).to_string(),
            shortcut,
            icon: Some(action_icon(action)),
            action: Some(action),
        }
    }

    /// Construct a theme switcher palette entry.
    pub fn for_theme(theme_id: impl Into<String>, theme_name: impl Into<String>) -> Self {
        let id = theme_id.into();
        let name = theme_name.into();
        Self {
            id: format!("theme:{id}"),
            category: PaletteCategory::Theme,
            title: name.clone(),
            keywords: format!("theme zhuti {id} {name}"),
            shortcut: None,
            icon: Some(IconName::Palette),
            action: None,
        }
    }

    /// Construct a new-terminal profile launch entry.
    pub fn for_profile(profile_id: impl Into<String>, profile_name: impl Into<String>) -> Self {
        let id = profile_id.into();
        let name = profile_name.into();
        Self {
            id: format!("profile:{id}"),
            category: PaletteCategory::Profile,
            title: name.clone(),
            keywords: format!("shell terminal xinjian {id} {name}"),
            shortcut: None,
            icon: Some(IconName::Terminal),
            action: None,
        }
    }

    /// Construct an open-tab jump entry.
    pub fn for_tab(tab_id: impl Into<String>, title: impl Into<String>) -> Self {
        let id = tab_id.into();
        let title = title.into();
        Self {
            id: format!("tab:{id}"),
            category: PaletteCategory::Tab,
            title: title.clone(),
            keywords: format!("tab biaoqian {title}"),
            shortcut: None,
            icon: Some(IconName::SplitView),
            action: None,
        }
    }

    /// Construct a snippet quick-run entry.
    pub fn for_snippet(
        snippet_id: impl Into<String>,
        name: impl Into<String>,
        command: impl Into<String>,
    ) -> Self {
        let id = snippet_id.into();
        let name = name.into();
        let cmd = command.into();
        Self {
            id: format!("snippet:{id}"),
            category: PaletteCategory::Snippet,
            title: name,
            keywords: format!("snippet pianduan {cmd}"),
            shortcut: None,
            icon: Some(IconName::Code),
            action: None,
        }
    }

    /// Construct an SSH quick-connect entry.
    pub fn for_ssh(
        host_id: impl Into<String>,
        alias: impl Into<String>,
        host_name: impl Into<String>,
    ) -> Self {
        let id = host_id.into();
        let alias = alias.into();
        let host = host_name.into();
        Self {
            id: format!("ssh:{id}"),
            category: PaletteCategory::Ssh,
            title: alias.clone(),
            keywords: format!("ssh host zhuji {alias} {host}"),
            shortcut: None,
            icon: Some(IconName::Server),
            action: None,
        }
    }
}

/// Result returned when the user chooses an item from the Command Palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteSelection {
    pub id: String,
    pub category: PaletteCategory,
    pub action: Option<KeyAction>,
}

/// Persistent UI state for the Command Palette overlay.
#[derive(Debug, Clone, Default)]
pub struct CommandPaletteState {
    pub open: bool,
    pub query: String,
    pub selected_idx: usize,
    just_opened: bool,
    last_pointer: Option<(f32, f32)>,
}

impl CommandPaletteState {
    pub fn open(&mut self) {
        self.open = true;
        self.query.clear();
        self.selected_idx = 0;
        self.just_opened = true;
        self.last_pointer = None;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.query.clear();
        self.selected_idx = 0;
        self.just_opened = false;
        self.last_pointer = None;
    }

    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open();
        }
    }

    /// Move selection up (`-1`) or down (`+1`) with wrap-around over `total` visible results.
    pub fn move_selection(&mut self, delta: isize, total: usize) {
        if total == 0 {
            self.selected_idx = 0;
            return;
        }
        let cur = self.selected_idx.min(total - 1) as isize;
        let next = (cur + delta).rem_euclid(total as isize) as usize;
        self.selected_idx = next;
    }

    pub fn clamp_selection(&mut self, total: usize) {
        if total == 0 {
            self.selected_idx = 0;
        } else if self.selected_idx >= total {
            self.selected_idx = total - 1;
        }
    }
}

/// Fuzzy-filter and rank palette items against `query` (supports Simplified Chinese, ASCII,
/// multi-token queries, pinyin keywords, and shortcut strings).
pub fn filter_palette_items<'a>(items: &'a [PaletteItem], query: &str) -> Vec<&'a PaletteItem> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return items.iter().collect();
    }

    let tokens: Vec<String> = trimmed
        .split_whitespace()
        .map(|t| t.to_ascii_lowercase())
        .collect();

    let mut scored: Vec<(i32, usize, &'a PaletteItem)> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let title_l = item.title.to_ascii_lowercase();
            let cat_l = item.category.label().to_ascii_lowercase();
            let kw_l = item.keywords.to_ascii_lowercase();
            let sc_l = item
                .shortcut
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase();

            let mut total_score = 0i32;
            for tok in &tokens {
                let best = fuzzy_match_score(&title_l, tok)
                    .map(|s| s + 80)
                    .or_else(|| fuzzy_match_score(&cat_l, tok).map(|s| s + 30))
                    .or_else(|| fuzzy_match_score(&kw_l, tok))
                    .or_else(|| fuzzy_match_score(&sc_l, tok).map(|s| s - 10))?;
                total_score += best;
            }
            Some((total_score, idx, item))
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, item)| item).collect()
}

fn fuzzy_match_score(haystack: &str, needle: &str) -> Option<i32> {
    if needle.is_empty() {
        return Some(0);
    }
    if haystack == needle {
        return Some(300);
    }
    if haystack.starts_with(needle) {
        return Some(240 - (haystack.chars().count().min(60) as i32));
    }
    if let Some(byte_pos) = haystack.find(needle) {
        let char_pos = haystack[..byte_pos].chars().count();
        return Some(180 - (char_pos.min(80) as i32));
    }

    let mut h_iter = haystack.chars().enumerate();
    let mut first_pos: Option<usize> = None;
    let mut last_pos = 0usize;
    let mut consecutive = 0i32;

    for nc in needle.chars() {
        let mut found = None;
        for (idx, hc) in h_iter.by_ref() {
            if hc == nc {
                found = Some(idx);
                break;
            }
        }
        let pos = found?;
        if first_pos.is_none() {
            first_pos = Some(pos);
        } else if pos == last_pos + 1 {
            consecutive += 1;
        }
        last_pos = pos;
    }

    let span = (last_pos - first_pos.unwrap_or(0)) as i32;
    Some(100 + consecutive * 6 - span.min(90))
}

/// Render the centered Command Palette overlay. Returns `Some(PaletteSelection)` when activated.
pub fn render_command_palette(
    ui: &mut Ui<'_>,
    state: &mut CommandPaletteState,
    items: &[PaletteItem],
    tokens: &UiTokens,
) -> Option<PaletteSelection> {
    if !state.open {
        return None;
    }

    if ui.take_key(Key::Escape) {
        state.close();
        return None;
    }

    let filtered = filter_palette_items(items, &state.query);
    state.clamp_selection(filtered.len());

    if ui.take_key(Key::Down) {
        state.move_selection(1, filtered.len());
    }
    if ui.take_key(Key::Up) {
        state.move_selection(-1, filtered.len());
    }

    let (win_w, win_h) = ui.window_size();
    let card_w = (win_w - 48.0).clamp(360.0, 560.0);
    let max_h = (win_h - 120.0).clamp(240.0, 440.0);
    let top_offset = (win_h * 0.12).clamp(36.0, 96.0);

    let mut chosen: Option<PaletteSelection> = None;
    let mut submitted_via_enter = false;
    let mut query_changed = false;
    let just_opened = state.just_opened;
    state.just_opened = false;

    let cur_pointer = ui.pointer();
    let pointer_moved = cur_pointer.is_some()
        && state.last_pointer.is_some()
        && cur_pointer != state.last_pointer;
    state.last_pointer = cur_pointer;

    let ((), clicked_outside) = modal_backdrop(ui, tokens, Some(top_offset), |ui| {
        modal_card(ui, card_w, max_h, tokens, |ui| {
            // Search header row
            ui.row()
                .w_fill()
                .px(12)
                .py(10)
                .gap(8)
                .items_center()
                .children(|ui| {
                    ui.icon(IconName::Search)
                        .size(16)
                        .text_color(tokens.fg_muted);
                    let input_resp = ui
                        .text_input(&mut state.query)
                        .placeholder("搜索命令、主题、终端或 SSH 主机")
                        .w_fill()
                        .unframed()
                        .autofocus()
                        .aria_label("命令面板搜索")
                        .response();
                    if just_opened {
                        ui.focus(&input_resp);
                    }
                    if input_resp.changed() {
                        query_changed = true;
                    }
                    if input_resp.submitted() {
                        submitted_via_enter = true;
                    }
                    keycap_badge(ui, "Esc", tokens);
                });

            hairline_divider(ui, tokens);

            // Results list
            let list_max_h = (max_h - 54.0).max(160.0);
            ui.scroll()
                .w_fill()
                .max_h(list_max_h)
                .scrollbar_gutter()
                .p(6)
                .gap(2)
                .children(|ui| {
                    if filtered.is_empty() {
                        empty_state(ui, IconName::Search, "无匹配项", None, tokens);
                        return;
                    }

                    for (idx, item) in filtered.iter().enumerate() {
                        let is_selected = idx == state.selected_idx;
                        let row_bg = if is_selected {
                            tokens.active_bg
                        } else {
                            tokens.elevated_bg.alpha(0.0)
                        };
                        let icon = item.icon.unwrap_or_else(|| item.category.icon());
                        let icon_color = if is_selected {
                            tokens.accent
                        } else {
                            tokens.fg_muted
                        };

                        let (_, row_resp) = ui.key(&item.id, |ui| {
                            ui.row()
                                .w_fill()
                                .min_h(34)
                                .px(10)
                                .py(6)
                                .gap(8)
                                .items_center()
                                .rounded(tokens.radius_md)
                                .bg(row_bg)
                                .hover(|s| s.bg(tokens.hover_bg))
                                .children_with_response(|ui| {
                                    ui.icon(icon).size(15).text_color(icon_color);
                                    ui.text(&item.title)
                                        .text_size(13)
                                        .text_color(tokens.fg_primary)
                                        .when(is_selected, |t| t.font_medium())
                                        .truncate();
                                    ui.spacer();
                                    ui.row()
                                        .px(6)
                                        .py(2)
                                        .rounded(tokens.radius_sm)
                                        .bg(tokens.panel_bg)
                                        .children(|ui| {
                                            ui.text(item.category.label())
                                                .text_size(11)
                                                .text_color(tokens.fg_muted);
                                        });
                                    if let Some(ref sc) = item.shortcut {
                                        keycap_badge(ui, sc, tokens);
                                    }
                                })
                        });

                        if pointer_moved && row_resp.hovered() && !is_selected {
                            state.selected_idx = idx;
                        }
                        if row_resp.clicked() {
                            chosen = Some(PaletteSelection {
                                id: item.id.clone(),
                                category: item.category,
                                action: item.action,
                            });
                        }
                    }
                });
        })
    });

    if query_changed {
        state.selected_idx = 0;
    }

    if chosen.is_none()
        && (submitted_via_enter || ui.take_key(Key::Enter))
        && let Some(item) = filtered.get(state.selected_idx)
    {
        chosen = Some(PaletteSelection {
            id: item.id.clone(),
            category: item.category,
            action: item.action,
        });
    }

    if chosen.is_some() || clicked_outside {
        state.close();
    }

    // Keep Sizing import cleanly used across layouts.
    let _ = Sizing::FILL;

    chosen
}

fn action_icon(action: KeyAction) -> IconName {
    use KeyAction::*;
    match action {
        NewTab | NewWorkspace => IconName::Plus,
        ClosePaneOrTab => IconName::Close,
        NextTab | FocusPaneRight => IconName::ChevronRight,
        PrevTab | FocusPaneLeft => IconName::ChevronLeft,
        FocusPaneUp | PrevCommand => IconName::ArrowUp,
        FocusPaneDown | NextCommand => IconName::ArrowDown,
        SwitchTab1 | SwitchTab2 | SwitchTab3 | SwitchTab4 | SwitchTab5 | SwitchTab6
        | SwitchTab7 | SwitchTab8 | SwitchTab9 => IconName::Terminal,
        SplitHorizontal => IconName::SplitView,
        SplitVertical => IconName::SingleColumn,
        ToggleZoomPane => IconName::Expand,
        ToggleBroadcast => IconName::Wifi,
        ToggleSidebar => IconName::Sidebar,
        OpenCommandPalette => IconName::Prompt,
        OpenSearch => IconName::Search,
        OpenAiInline => IconName::Sparkle,
        OpenSettings => IconName::Settings,
        Copy => IconName::Copy,
        Paste => IconName::Clipboard,
        ZoomIn => IconName::ZoomIn,
        ZoomOut => IconName::ZoomOut,
        ZoomReset => IconName::Refresh,
        ToggleQuake => IconName::FloatingWindow,
        ToggleLogHighlight => IconName::FileSearch,
        ClearTerminal => IconName::ClearResults,
    }
}

fn action_keywords(action: KeyAction) -> &'static str {
    use KeyAction::*;
    match action {
        NewTab => "new tab xinjian biaoqian",
        ClosePaneOrTab => "close pane tab guanbi chuangge",
        NextTab => "next tab xiayige biaoqian",
        PrevTab => "prev previous tab shangyige biaoqian",
        SwitchTab1 | SwitchTab2 | SwitchTab3 | SwitchTab4 | SwitchTab5 | SwitchTab6
        | SwitchTab7 | SwitchTab8 | SwitchTab9 => "switch tab qiehuan biaoqian",
        SplitHorizontal => "split horizontal right left fenping zuoyou",
        SplitVertical => "split vertical down up fenping shangxia",
        FocusPaneLeft | FocusPaneRight | FocusPaneUp | FocusPaneDown => {
            "focus pane switch qiehuan chuangge"
        }
        ToggleZoomPane => "zoom maximize pane suofang chuangge",
        ToggleBroadcast => "broadcast input guangbo shuru",
        ToggleSidebar => "sidebar panel celan qiehuan",
        OpenCommandPalette => "command palette mingling mianban",
        OpenSearch => "find search regex sousuo chazhao",
        OpenAiInline => "ai generate explain command zhushou",
        OpenSettings => "settings preferences config shezhi peizhi",
        Copy => "copy fuzhi",
        Paste => "paste zhantie",
        PrevCommand => "previous command osc133 shangyitiao",
        NextCommand => "next command osc133 xiayitiao",
        ZoomIn => "font zoom in fangda zihao",
        ZoomOut => "font zoom out suoxiao zihao",
        ZoomReset => "font zoom reset chongzhi zihao",
        ToggleQuake => "quake hotkey global huanchu",
        ToggleLogHighlight => "log highlight syntax rizhi gaoliang",
        ClearTerminal => "clear screen qingping",
        NewWorkspace => "new workspace xinjian gongzuoqu",
    }
}
