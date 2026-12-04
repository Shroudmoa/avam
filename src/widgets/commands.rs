//! Command sheet panel: TOML-backed scripts, run in the shell.
//! Notes-like UX: list/detail, search, add/edit/delete, multi-line script body.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::Result;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};

use crate::config::Config;
use crate::keymap::KeysConfig;
use crate::frame::Binding;
use crate::keymap::{Meta, PanelKeymap};
use crate::panel::{KeyOutcome, Panel, RenderContext};
use crate::store::TomlFile;
use crate::textarea::TextArea;
use crate::textfield::TextField;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CmdEntry {
    pub name: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub run: String,
}

#[derive(Debug, serde::Serialize, serde::Deserialize, Default)]
struct CmdFile {
    #[serde(default)]
    cmd: Vec<CmdEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommandsAction {
    New,
    Edit,
    Delete,
    Run,
    Up,
    Down,
    First,
    Last,
    Search,
}

const NONE: KeyModifiers = KeyModifiers::NONE;
const ACTIONS: &[Meta<CommandsAction>] = &[
    Meta { action: CommandsAction::New, name: "new", defaults: &[(KeyCode::Char('a'), NONE), (KeyCode::Char('n'), NONE)], label: "new", primary: true, joins: false, about: "add a command" },
    Meta { action: CommandsAction::Edit, name: "edit", defaults: &[(KeyCode::Char('e'), NONE)], label: "edit", primary: true, joins: false, about: "edit the selected command" },
    Meta { action: CommandsAction::Delete, name: "delete", defaults: &[(KeyCode::Char('d'), NONE)], label: "delete", primary: true, joins: false, about: "delete the selected command" },
    Meta { action: CommandsAction::Run, name: "run", defaults: &[(KeyCode::Enter, NONE)], label: "run", primary: true, joins: false, about: "run in shell" },
    Meta { action: CommandsAction::Up, name: "up", defaults: &[(KeyCode::Up, NONE), (KeyCode::Char('k'), NONE)], label: "move", primary: false, joins: false, about: "select previous" },
    Meta { action: CommandsAction::Down, name: "down", defaults: &[(KeyCode::Down, NONE), (KeyCode::Char('j'), NONE)], label: "move", primary: false, joins: true, about: "select next" },
    Meta { action: CommandsAction::First, name: "first", defaults: &[(KeyCode::Char('g'), NONE), (KeyCode::Home, NONE)], label: "first", primary: false, joins: false, about: "first" },
    Meta { action: CommandsAction::Last, name: "last", defaults: &[(KeyCode::Char('G'), NONE), (KeyCode::End, NONE)], label: "last", primary: false, joins: true, about: "last" },
    Meta { action: CommandsAction::Search, name: "search", defaults: &[(KeyCode::Char('/'), NONE)], label: "search", primary: false, joins: false, about: "search" },
];
const FIXED: &[Binding] = &[Binding::extra("Esc", "clear search")];

fn list_keys(keys: &KeysConfig) -> PanelKeymap<CommandsAction> {
    PanelKeymap::or_defaults("commands", ACTIONS, keys).with_fixed(FIXED)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field { Name, Body }

#[derive(Debug)]
struct EditForm {
    index: Option<usize>,
    name: TextField,
    body: TextArea,
    field: Field,
    error: Option<String>,
}

impl EditForm {
    fn blank() -> Self {
        Self { index: None, name: TextField::new(), body: TextArea::new(), field: Field::Name, error: None }
    }
    fn from_entry(index: usize, entry: &CmdEntry) -> Self {
        Self {
            index: Some(index),
            name: TextField::with_value(entry.name.clone()),
            body: TextArea::with_value(&entry.run),
            field: Field::Name,
            error: None,
        }
    }
}

#[derive(Debug)]
enum Mode {
    List,
    Edit(Box<EditForm>),
    Search(TextField),
    ConfirmDelete { index: usize, name: String },
}

pub struct CommandsPanel {
    path: Option<PathBuf>,
    entries: Vec<CmdEntry>,
    view: Vec<usize>,
    filter: String,
    selected: usize,
    list_state: ListState,
    shell: Option<mpsc::Sender<String>>,
    mode: Mode,
    status: Option<String>,
    keys: PanelKeymap<CommandsAction>,
}

impl CommandsPanel {
    pub fn new(config: &Config, shell: Option<mpsc::Sender<String>>) -> Result<Self> {
        let path = config.commands_path()?;
        let file = TomlFile {
            what: "commands",
            header: "# mirador command sheet. Safe to edit by hand or keep in version control.\n# [[cmd]]\n# name = \"ls\"\n# desc = \"list files\"\n# run = \"ls -la\"",
        };
        let mut entries = file.read::<CmdFile>(&path)?.unwrap_or_default().cmd;
        if entries.is_empty() && !path.exists() {
            entries = default_entries();
            let _ = file.write(&path, &CmdFile { cmd: entries.clone() });
        }
        let mut p = Self {
            path: Some(path),
            entries,
            view: Vec::new(),
            filter: String::new(),
            selected: 0,
            list_state: ListState::default(),
            shell,
            mode: Mode::List,
            status: None,
            keys: list_keys(&config.keys),
        };
        p.refresh_view();
        Ok(p)
    }

    pub fn from_entries(entries: Vec<CmdEntry>, shell: Option<mpsc::Sender<String>>) -> Self {
        let mut p = Self {
            path: None,
            entries,
            view: Vec::new(),
            filter: String::new(),
            selected: 0,
            list_state: ListState::default(),
            shell,
            mode: Mode::List,
            status: None,
            keys: PanelKeymap::or_defaults("commands", ACTIONS, &KeysConfig::default()).with_fixed(FIXED),
        };
        p.refresh_view();
        p
    }

    fn save(&mut self) {
        let Some(path) = &self.path else { return; };
        let file = TomlFile {
            what: "commands",
            header: "# mirador command sheet. Safe to edit by hand or keep in version control.\n# [[cmd]]\n# name = \"ls\"\n# desc = \"list files\"\n# run = \"ls -la\"",
        };
        if let Err(err) = file.write(path, &CmdFile { cmd: self.entries.clone() }) {
            self.status = Some(format!("save failed: {err}"));
        }
    }

    fn refresh_view(&mut self) {
        let needle = self.filter.to_lowercase();
        self.view = self.entries.iter().enumerate()
            .filter(|(_, e)| {
                needle.is_empty()
                    || e.name.to_lowercase().contains(&needle)
                    || e.desc.to_lowercase().contains(&needle)
                    || e.run.to_lowercase().contains(&needle)
            })
            .map(|(i, _)| i)
            .collect();
        if self.view.is_empty() { self.selected = 0; }
        else if self.selected >= self.view.len() { self.selected = self.view.len() - 1; }
        self.list_state.select(if self.view.is_empty() { None } else { Some(self.selected) });
    }

    fn selected_entry(&self) -> Option<&CmdEntry> {
        self.view.get(self.selected).and_then(|i| self.entries.get(*i))
    }
    fn selected_index(&self) -> Option<usize> {
        self.view.get(self.selected).copied()
    }

    fn run_selected(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else { return; };
        let Some(shell) = &self.shell else { self.status = Some("no shell".into()); return; };
        // Send script as lines; shell can handle multiline.
        let script = entry.run.replace("\r\n", "\n");
        let _ = shell.send(script);
        self.status = Some(format!("ran: {}", entry.name));
    }

    fn open_new(&mut self) { self.mode = Mode::Edit(Box::new(EditForm::blank())); self.status = None; }
    fn open_edit(&mut self) {
        if let Some(i) = self.selected_index() {
            let e = self.entries[i].clone();
            self.mode = Mode::Edit(Box::new(EditForm::from_entry(i, &e)));
            self.status = None;
        }
    }
    fn open_delete(&mut self) {
        if let Some(i) = self.selected_index() {
            self.mode = Mode::ConfirmDelete { index: i, name: self.entries[i].name.clone() };
        }
    }

    fn handle_list_key(&mut self, key: KeyEvent) -> KeyOutcome {
        if key.code == KeyCode::Esc {
            if self.filter.is_empty() { return KeyOutcome::Ignored; }
            self.filter.clear();
            self.status = Some("search cleared".into());
            self.refresh_view();
            return KeyOutcome::Consumed;
        }
        let Some(action) = self.keys.action(key) else { return KeyOutcome::Ignored; };
        match action {
            CommandsAction::Up => self.selected = self.selected.saturating_sub(1),
            CommandsAction::Down => { if let Some(last) = self.view.len().checked_sub(1) { self.selected = (self.selected + 1).min(last); } }
            CommandsAction::First => self.selected = 0,
            CommandsAction::Last => if let Some(last) = self.view.len().checked_sub(1) { self.selected = last; },
            CommandsAction::New => self.open_new(),
            CommandsAction::Edit => self.open_edit(),
            CommandsAction::Delete => self.open_delete(),
            CommandsAction::Run => self.run_selected(),
            CommandsAction::Search => { self.mode = Mode::Search(TextField::with_value(self.filter.clone())); }
        }
        if self.view.is_empty() { self.list_state.select(None); } else { self.selected = self.selected.min(self.view.len()-1); self.list_state.select(Some(self.selected)); }
        KeyOutcome::Consumed
    }

    fn commit_form(&mut self) -> std::result::Result<(), String> {
        let Mode::Edit(form) = &self.mode else { return Ok(()); };
        if form.name.is_blank() { return Err("a command needs a name".into()); }
        let name = form.name.trimmed().to_string();
        let run = form.body.value().to_string();
        if run.trim().is_empty() { return Err("script/body is empty".into()); }
        let index = form.index;
        let entry = CmdEntry { name, desc: String::new(), run };
        match index {
            Some(i) if i < self.entries.len() => { self.entries[i] = entry; self.status = Some("saved".into()); }
            _ => { self.entries.push(entry); self.status = Some("added".into()); }
        }
        self.mode = Mode::List;
        self.refresh_view();
        // select the edited/added item by name match best-effort
        if let Some(i) = index { if let Some(pos) = self.view.iter().position(|v| *v == i) { self.selected = pos; } }
        else { self.selected = self.view.len().saturating_sub(1); }
        self.list_state.select(if self.view.is_empty() { None } else { Some(self.selected) });
        self.save();
        Ok(())
    }

    fn handle_edit_key(&mut self, key: KeyEvent) -> KeyOutcome {
        if matches!(key.code, KeyCode::Esc) {
            self.mode = Mode::List;
            self.status = Some("cancelled".into());
            return KeyOutcome::Consumed;
        }
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            if let Mode::Edit(form) = &mut self.mode {
                form.field = match form.field { Field::Name => Field::Body, Field::Body => Field::Name };
            }
            return KeyOutcome::Consumed;
        }

        let save = (key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('s')))
            || (matches!(key.code, KeyCode::Enter) && matches!(&self.mode, Mode::Edit(f) if f.field == Field::Name));
        if save {
            if let Err(msg) = self.commit_form() {
                if let Mode::Edit(form) = &mut self.mode { form.error = Some(msg); }
            }
            return KeyOutcome::Consumed;
        }

        if let Mode::Edit(form) = &mut self.mode {
            match form.field {
                Field::Name => { form.name.handle_key(key); }
                Field::Body => { form.body.handle_key(key); }
            }
            form.error = None;
        }
        KeyOutcome::Consumed
    }

    fn handle_search_key(&mut self, key: KeyEvent) -> KeyOutcome {
        let Mode::Search(field) = &mut self.mode else { return KeyOutcome::Ignored; };
        match key.code {
            KeyCode::Esc => { self.filter.clear(); self.mode = Mode::List; self.refresh_view(); }
            KeyCode::Enter => { self.filter = field.trimmed().to_string(); self.mode = Mode::List; self.refresh_view(); }
            _ => { field.handle_key(key); self.filter = field.trimmed().to_string(); self.refresh_view(); }
        }
        KeyOutcome::Consumed
    }

    fn handle_confirm_key(&mut self, key: KeyEvent) -> KeyOutcome {
        let Mode::ConfirmDelete { index, .. } = self.mode else { return KeyOutcome::Ignored; };
        if matches!(key.code, KeyCode::Char('y' | 'Y') | KeyCode::Enter) {
            if index < self.entries.len() { self.entries.remove(index); }
            self.mode = Mode::List;
            self.refresh_view();
            self.save();
            self.status = Some("deleted".into());
        } else {
            self.mode = Mode::List;
            self.status = Some("kept".into());
        }
        KeyOutcome::Consumed
    }

    fn render_list(&mut self, frame: &mut Frame, area: Rect, ctx: RenderContext<'_>) {
        let theme = ctx.theme;
        if self.view.is_empty() {
            let msg = if self.filter.is_empty() {
                vec![Line::from(Span::styled("no commands", Style::default().fg(theme.muted))),
                     Line::from(Span::styled("a to add", Style::default().fg(theme.muted)))]
            } else {
                vec![Line::from(Span::styled("no match", Style::default().fg(theme.muted))),
                     Line::from(Span::styled("Esc to clear", Style::default().fg(theme.muted)))]
            };
            frame.render_widget(Paragraph::new(msg), area);
            return;
        }
        let max = area.width.saturating_sub(2) as usize;
        let items: Vec<ListItem> = self.view.iter().map(|&i| {
            let e = &self.entries[i];
            let text = crate::grid::truncate(&e.name, max);
            let desc = if e.desc.trim().is_empty() {
                let run = e.run.lines().next().unwrap_or("").trim();
                if run.is_empty() { String::new() } else { format!("  {}", crate::grid::truncate(run, max.saturating_sub(text.chars().count()+2))) }
            } else {
                format!("  {}", crate::grid::truncate(&e.desc, max.saturating_sub(text.chars().count()+2)))
            };
            ListItem::new(Line::from(vec![
                Span::styled(text, Style::default().fg(theme.accent)),
                Span::styled(desc, Style::default().fg(theme.muted)),
            ]))
        }).collect();
        let list = List::new(items)
            .highlight_symbol(if ctx.focused { "▸ " } else { "  " })
            .highlight_style(Style::default().fg(theme.accent).add_modifier(Modifier::BOLD));
        let mut state = ListState::default();
        self.selected = self.selected.min(self.view.len().saturating_sub(1));
        state.select(Some(self.selected));
        frame.render_stateful_widget(list, area, &mut state);
    }

    fn render_detail(&self, frame: &mut Frame, area: Rect, ctx: RenderContext<'_>) {
        let theme = ctx.theme;
        let Some(entry) = self.selected_entry() else {
            frame.render_widget(Paragraph::new(Span::styled("(no command)", Style::default().fg(theme.muted))), area);
            return;
        };
        let w = area.width as usize;
        let mut lines = vec![Line::from(Span::styled(
            crate::grid::truncate(&entry.name, w),
            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
        ))];
        if !entry.desc.trim().is_empty() {
            lines.push(Line::from(Span::styled(
                crate::grid::truncate(&entry.desc, w),
                Style::default().fg(theme.muted),
            )));
        }
        lines.push(Line::from(Span::styled("─".repeat(w), Style::default().fg(theme.muted))));
        for l in entry.run.lines() {
            lines.push(Line::from(Span::styled(
                crate::grid::truncate(l, w),
                Style::default().fg(theme.text),
            )));
        }
        if entry.run.is_empty() {
            lines.push(Line::from(Span::styled("(empty script)", Style::default().fg(theme.muted))));
        }
        frame.render_widget(Paragraph::new(lines), area);
    }

    fn render_edit(frame: &mut Frame, area: Rect, ctx: RenderContext<'_>, form: &EditForm) {
        let theme = ctx.theme;
        let chunks = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(1),
        ]).split(area);
        let active_name = form.field == Field::Name;
        let active_body = form.field == Field::Body;
        let name_style = if active_name { Style::default().fg(theme.accent).add_modifier(Modifier::BOLD) } else { Style::default().fg(theme.muted) };
        let name_width = chunks[0].width.saturating_sub(6) as usize;
        let (name_val, name_cursor) = if active_name {
            form.name.visible_inline(name_width)
        } else {
            (crate::grid::truncate(form.name.value(), name_width), None)
        };
        let mut name_spans = vec![Span::styled("name: ", name_style)];
        if let Some(col) = name_cursor {
            let chars: Vec<char> = name_val.chars().collect();
            let before: String = chars.iter().take(col).collect();
            let cursor_char = chars.get(col).copied().unwrap_or(' ');
            let after: String = chars.iter().skip(col + 1).collect();
            name_spans.push(Span::styled(before, Style::default().fg(theme.text)));
            name_spans.push(Span::styled(cursor_char.to_string(), Style::default().add_modifier(Modifier::REVERSED)));
            name_spans.push(Span::styled(after, Style::default().fg(theme.text)));
        } else {
            name_spans.push(Span::styled(name_val, if active_name { Style::default().fg(theme.text) } else { Style::default().fg(theme.muted) }));
        }
        frame.render_widget(Paragraph::new(Line::from(name_spans)), chunks[0]);

        frame.render_widget(Paragraph::new(Line::from(Span::styled(
            "script (body):", if active_body { Style::default().fg(theme.accent).add_modifier(Modifier::BOLD) } else { Style::default().fg(theme.muted) }
        ))), chunks[1]);

        // Render body textarea with cursor
        let body_area = chunks[2];
        let h = body_area.height as usize;
        let scroll = form.body.scroll_offset(h);
        let total = form.body.lines().len().max(1);
        let mut body_lines: Vec<Line> = Vec::new();
        for row in 0..h {
            let idx = scroll + row;
            if idx >= total {
                body_lines.push(Line::from(Span::styled("", Style::default().fg(theme.text))));
                continue;
            }
            let (text, cursor_col, _sel) = form.body.visible_with_selection(idx, body_area.width as usize);
            if active_body {
                if let Some(col) = cursor_col {
                    let chars: Vec<char> = text.chars().collect();
                    let before: String = chars.iter().take(col).collect();
                    let cursor_char = chars.get(col).copied().unwrap_or(' ');
                    let after: String = chars.iter().skip(col + 1).collect();
                    body_lines.push(Line::from(vec![
                        Span::styled(before, Style::default().fg(theme.text)),
                        Span::styled(cursor_char.to_string(), Style::default().add_modifier(Modifier::REVERSED)),
                        Span::styled(after, Style::default().fg(theme.text)),
                    ]));
                    continue;
                }
            }
            let is_empty = total == 1 && form.body.lines().first().is_some_and(|l| l.is_empty());
            let style = if is_empty && idx == 0 {
                Style::default().fg(theme.muted)
            } else {
                Style::default().fg(theme.text)
            };
            let shown = if is_empty && idx == 0 { "(write script here)".to_string() } else { text };
            body_lines.push(Line::from(Span::styled(shown, style)));
        }
        frame.render_widget(Paragraph::new(body_lines), body_area);

        let hint = if let Some(err) = &form.error { err.clone() } else { "Tab switch  Ctrl+S save  Esc cancel  (Ctrl+A select all in body)".into() };
        let hint_style = if form.error.is_some() { Style::default().fg(theme.error) } else { Style::default().fg(theme.muted) };
        frame.render_widget(Paragraph::new(Line::from(Span::styled(hint, hint_style))), chunks[3]);
    }
}

fn default_entries() -> Vec<CmdEntry> {
    vec![
        CmdEntry { name: "ls".into(), desc: "list files".into(), run: "ls -la".into() },
        CmdEntry { name: "git status".into(), desc: "repo status".into(), run: "git status".into() },
    ]
}

impl Panel for CommandsPanel {
    fn title(&self) -> String { "commands".into() }
    fn counter(&self) -> Option<String> { Some(format!("{}", self.view.len())) }
    fn bindings(&self) -> &[Binding] {
        const LIST: &[Binding] = &[
            Binding::primary("Enter", "run"),
            Binding::primary("e", "edit"),
            Binding::primary("a", "add"),
            Binding::primary("d", "delete"),
            Binding::primary("/", "search"),
        ];
        const EDIT: &[Binding] = &[
            Binding::primary("Tab", "switch"),
            Binding::primary("Ctrl+S", "save"),
            Binding::primary("Ctrl+A", "select all"),
            Binding::primary("Esc", "cancel"),
        ];
        const SEARCH: &[Binding] = &[Binding::primary("Enter", "apply"), Binding::primary("Esc", "clear")];
        const CONFIRM: &[Binding] = &[Binding::primary("y", "delete"), Binding::primary("Esc", "cancel")];
        match &self.mode {
            Mode::List => LIST,
            Mode::Edit(_) => EDIT,
            Mode::Search(_) => SEARCH,
            Mode::ConfirmDelete { .. } => CONFIRM,
        }
    }
    fn max_width(&self) -> Option<u16> { None }
    fn max_height(&self) -> Option<u16> { None }
    fn refresh_interval(&self) -> Duration { Duration::from_secs(5) }
    fn tick(&mut self) -> bool { false }
    fn events(&mut self) -> Vec<crate::watch::Event> { Vec::new() }
    fn overlay(&self) -> Option<&crate::prompt::Prompt> { None }
    fn alert(&self) -> Option<crate::panel::Alert> { None }

    fn render(&mut self, frame: &mut Frame, area: Rect, ctx: RenderContext<'_>) {
        if area.width == 0 || area.height == 0 { return; }
        if let Mode::Edit(form) = &self.mode {
            Self::render_edit(frame, area, ctx, form);
            return;
        }
        if let Mode::ConfirmDelete { name, .. } = &self.mode {
            let name = name.clone();
            let msg = Paragraph::new(vec![
                Line::from(Span::styled(format!("delete \"{name}\"?"), Style::default().fg(ctx.theme.text))),
                Line::from(Span::styled("y/Enter yes  any other key no", Style::default().fg(ctx.theme.muted))),
            ]);
            frame.render_widget(msg, area);
            return;
        }
        let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(area);
        let main = Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)]).split(chunks[0]);
        self.render_list(frame, main[0], ctx);
        self.render_detail(frame, main[1], ctx);

        if let Mode::Search(field) = &self.mode {
            let v = crate::grid::truncate(field.value(), chunks[1].width.saturating_sub(1) as usize);
            frame.render_widget(Paragraph::new(Line::from(vec![
                Span::styled("/", Style::default().fg(ctx.theme.accent)),
                Span::styled(v, Style::default().fg(ctx.theme.text)),
            ])), chunks[1]);
        } else {
            let status = if !self.filter.is_empty() { format!("/{}  (Esc clear)", self.filter) }
                else { self.status.clone().unwrap_or_default() };
            frame.render_widget(Paragraph::new(Line::from(Span::styled(status, Style::default().fg(ctx.theme.muted)))), chunks[1]);
        }
    }

    fn set_keys(&mut self, config: &crate::config::Config) {
        self.keys = list_keys(&config.keys);
    }

    fn handle_key(&mut self, key: KeyEvent) -> KeyOutcome {
        match &self.mode {
            Mode::List => self.handle_list_key(key),
            Mode::Edit(_) => self.handle_edit_key(key),
            Mode::Search(_) => self.handle_search_key(key),
            Mode::ConfirmDelete { .. } => self.handle_confirm_key(key),
        }
    }

    fn copy_selection(&mut self) -> KeyOutcome { KeyOutcome::Ignored }
    fn handle_paste(&mut self, text: &str) -> KeyOutcome {
        let Mode::Edit(form) = &mut self.mode else { return KeyOutcome::Ignored; };
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        match form.field {
            Field::Body => form.body.insert_text(&text),
            Field::Name => { for c in text.chars() { if c == '\n' || c == '\t' { form.name.insert(' '); } else if !c.is_control() { form.name.insert(c); } } }
        }
        form.error = None;
        KeyOutcome::Consumed
    }
    fn handle_mouse(&mut self, event: MouseEvent, _area: Rect) -> KeyOutcome {
        if !matches!(self.mode, Mode::List) { return KeyOutcome::Ignored; }
        match event.kind {
            MouseEventKind::ScrollDown => { if let Some(last) = self.view.len().checked_sub(1) { self.selected = (self.selected + 1).min(last); } self.list_state.select(Some(self.selected)); KeyOutcome::Consumed }
            MouseEventKind::ScrollUp => { self.selected = self.selected.saturating_sub(1); self.list_state.select(Some(self.selected)); KeyOutcome::Consumed }
            _ => KeyOutcome::Ignored,
        }
    }
    fn captures_input(&self) -> bool { !matches!(self.mode, Mode::List) }
    fn intercepts_interrupt(&self) -> bool { false }
    fn remember(&self, _state: &mut crate::state::UiState) {}
    fn shutdown(&mut self) {}
}
