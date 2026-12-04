//! A real shell in a panel, backed by its own PTY.
//!
//! The panel is a terminal first: when it has focus, what you type goes to the
//! child shell, including `Tab` and `Shift+Tab` for completion. A live shell
//! claims almost every key, so `Ctrl+G` is the fixed way out — checked before
//! the child sees it, like `Ctrl+C` — and `Ctrl+arrows` stay with the dashboard
//! for resizing.
//!
//! `Ctrl+S` enters a transient scroll mode over the history the parser keeps
//! (`[terminal] scrollback`). There the vim motions page through the output,
//! and any other key returns to the live screen and is forwarded to the shell,
//! so typing resumes without a second exit. The alternate screen — `vim`,
//! `less`, `htop` — has no history to show, so `Ctrl+S` is forwarded there.

use std::io::{Read, Write};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use vt100::Color as TermColor;

use crate::frame::Binding;
use crate::panel::{KeyOutcome, Panel, RenderContext};

const BINDINGS: &[Binding] = &[
    Binding::primary("Ctrl+S", "scroll"),
    Binding::primary("Ctrl+G", "leave"),
];

/// The border hint while scrolled: the motion that matters first, then the way
/// back. The full set is documented in the README rather than crowding this
/// small strip.
const SCROLL_BINDINGS: &[Binding] = &[
    Binding::primary("j / k", "scroll"),
    Binding::primary("Esc", "live"),
    Binding::primary("g / G", "top / bottom"),
];

pub struct TerminalPanel {
    master: Option<Box<dyn MasterPty + Send>>,
    writer: Option<Box<dyn Write + Send>>,
    child: Option<Box<dyn Child + Send + Sync>>,
    output: mpsc::Receiver<Vec<u8>>,
    parser: vt100::Parser,
    size: (u16, u16),
    started: bool,
    exited: bool,
    last_contents: String,
    last_scrollback: usize,
    error: Option<String>,
    /// Rows of history the parser keeps above the screen; `0` turns scroll
    /// mode off and leaves `Ctrl+S` to the child.
    scrollback: usize,
    /// Whether the keys currently belong to the history rather than the shell.
    scroll_mode: bool,
}

/// A motion while the shell's history is in view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScrollAction {
    LineUp,
    LineDown,
    HalfPageUp,
    HalfPageDown,
    PageUp,
    PageDown,
    Top,
    Bottom,
}

impl TerminalPanel {
    /// A real terminal panel. Start the shell eagerly.
    pub fn new(config: &crate::config::TerminalConfig) -> Self {
        let mut panel = Self {
            master: None,
            writer: None,
            child: None,
            output: mpsc::channel().1,
            parser: vt100::Parser::new(24, 80, config.scrollback),
            size: (24, 80),
            started: false,
            exited: false,
            last_contents: String::new(),
            last_scrollback: 0,
            error: None,
            scrollback: config.scrollback,
            scroll_mode: false,
        };
        if let Err(error) = panel.start() {
            panel.error = Some(format!("{error:#}"));
        }
        panel
    }

    fn start(&mut self) -> Result<()> {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string());
        let shell = shell.trim();
        let shell = if shell.is_empty() { "/bin/bash" } else { shell };

        let pty = native_pty_system().openpty(PtySize {
            rows: self.size.0.max(1),
            cols: self.size.1.max(1),
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let child = pty
            .slave
            .spawn_command(CommandBuilder::new(shell))
            .with_context(|| format!("starting {shell} in a pty"))?;
        let master = pty.master;
        let reader = master.try_clone_reader()?;
        let writer = master.take_writer()?;
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut reader = reader;
            let mut buf = [0u8; 4096];
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        self.master = Some(master);
        self.writer = Some(writer);
        self.child = Some(child);
        self.output = rx;
        self.parser = vt100::Parser::new(self.size.0, self.size.1, self.scrollback);
        self.started = true;
        self.error = None;
        self.scroll_mode = false;
        self.last_scrollback = 0;
        Ok(())
    }

    /// Send raw bytes to the child, ending the panel if the pty has gone.
    fn write(&mut self, bytes: &[u8]) {
        if let Some(writer) = self.writer.as_mut()
            && writer.write_all(bytes).is_err()
        {
            self.exited = true;
        }
    }

    /// The fixed way out of the shell. Checked before the child sees a key and
    /// before the started/exited guard, so a shell that failed to start cannot
    /// leave the reader without a way to move focus.
    fn is_leave(key: &KeyEvent) -> bool {
        key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('g' | 'G'))
    }

    /// The fixed way into the history. Only on the main screen: a full-screen
    /// app owns the alternate screen and its content never reaches scrollback.
    fn is_scroll_toggle(key: &KeyEvent) -> bool {
        key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('s' | 'S'))
    }

    /// Whether this panel has history to show and is not in a full-screen app.
    fn can_scroll(&self) -> bool {
        self.scrollback > 0 && self.started && !self.parser.screen().alternate_screen()
    }

    fn scroll_offset(&self) -> usize {
        self.parser.screen().scrollback()
    }

    fn scroll_up(&mut self, lines: usize) {
        let to = self.scroll_offset().saturating_add(lines);
        self.parser.set_scrollback(to);
    }

    fn scroll_down(&mut self, lines: usize) {
        let to = self.scroll_offset().saturating_sub(lines);
        self.parser.set_scrollback(to);
    }

    fn scroll_to_top(&mut self) {
        // The parser clamps this to the history it actually has.
        self.parser.set_scrollback(usize::MAX);
    }

    fn scroll_to_bottom(&mut self) {
        self.parser.set_scrollback(0);
    }

    /// Leave scroll mode and put the live screen back in view.
    fn leave_scroll(&mut self) {
        self.scroll_mode = false;
        self.parser.set_scrollback(0);
    }

    /// What a key does while scrolled, or `None` for a key that should resume
    /// the shell.
    fn scroll_action(key: &KeyEvent) -> Option<ScrollAction> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if alt {
            return None;
        }
        match key.code {
            KeyCode::Char('k') | KeyCode::Up if !ctrl => Some(ScrollAction::LineUp),
            KeyCode::Char('j') | KeyCode::Down if !ctrl => Some(ScrollAction::LineDown),
            KeyCode::Char('u') if ctrl => Some(ScrollAction::HalfPageUp),
            KeyCode::Char('d') if ctrl => Some(ScrollAction::HalfPageDown),
            KeyCode::Char('b') if ctrl => Some(ScrollAction::PageUp),
            KeyCode::Char('f') if ctrl => Some(ScrollAction::PageDown),
            KeyCode::Char('g') | KeyCode::Home if !ctrl => Some(ScrollAction::Top),
            KeyCode::Char('G') | KeyCode::End if !ctrl => Some(ScrollAction::Bottom),
            KeyCode::PageUp => Some(ScrollAction::PageUp),
            KeyCode::PageDown => Some(ScrollAction::PageDown),
            _ => None,
        }
    }

    /// Keys while scrolled: motions consume, Esc or Enter return live, and
    /// anything else puts the live screen back and goes to the child.
    fn handle_scroll_key(&mut self, key: KeyEvent) -> KeyOutcome {
        if Self::is_scroll_toggle(&key) {
            self.leave_scroll();
            return KeyOutcome::Consumed;
        }
        let plain = !key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT);
        if plain && matches!(key.code, KeyCode::Esc | KeyCode::Enter) {
            self.leave_scroll();
            return KeyOutcome::Consumed;
        }
        if let Some(action) = Self::scroll_action(&key) {
            let page = usize::from(self.size.0).max(1);
            let half = page.div_ceil(2);
            match action {
                ScrollAction::LineUp => self.scroll_up(1),
                ScrollAction::LineDown => self.scroll_down(1),
                ScrollAction::HalfPageUp => self.scroll_up(half),
                ScrollAction::HalfPageDown => self.scroll_down(half),
                ScrollAction::PageUp => self.scroll_up(page),
                ScrollAction::PageDown => self.scroll_down(page),
                ScrollAction::Top => self.scroll_to_top(),
                ScrollAction::Bottom => self.scroll_to_bottom(),
            }
            return KeyOutcome::Consumed;
        }
        // Resuming is one keystroke: the key that brought you back also does
        // what it would have done in the shell. Unknown keys are swallowed
        // rather than becoming dashboard shortcuts behind a hidden screen.
        self.leave_scroll();
        if self.exited || !self.started {
            return KeyOutcome::Consumed;
        }
        if let Some(bytes) = Self::key_bytes(&key) {
            self.write(&bytes);
        }
        KeyOutcome::Consumed
    }

    fn key_bytes(key: &KeyEvent) -> Option<Vec<u8>> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        let bytes = match key.code {
            // Tab and Shift+Tab belong to the shell: completion is the whole
            // reason a terminal panel exists. Ctrl+arrows stay with the
            // dashboard, which reads them before the panel for resizing.
            KeyCode::Tab if key.modifiers.contains(KeyModifiers::SHIFT) => b"\x1b[Z".to_vec(),
            KeyCode::Tab => vec![b'\t'],
            KeyCode::BackTab => b"\x1b[Z".to_vec(),
            KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down if ctrl => return None,
            KeyCode::Char(c) => {
                if ctrl {
                    let lower = c.to_ascii_lowercase();
                    if lower.is_ascii_lowercase() {
                        vec![(lower as u8) & 0x1f]
                    } else {
                        return None;
                    }
                } else {
                    c.to_string().into_bytes()
                }
            }
            KeyCode::Enter => vec![b'\r'],
            KeyCode::Backspace => vec![0x7f],
            KeyCode::Esc => vec![0x1b],
            KeyCode::Up => b"\x1b[A".to_vec(),
            KeyCode::Down => b"\x1b[B".to_vec(),
            KeyCode::Right => b"\x1b[C".to_vec(),
            KeyCode::Left => b"\x1b[D".to_vec(),
            KeyCode::Home => b"\x1b[H".to_vec(),
            KeyCode::End => b"\x1b[F".to_vec(),
            KeyCode::PageUp => b"\x1b[5~".to_vec(),
            KeyCode::PageDown => b"\x1b[6~".to_vec(),
            KeyCode::Insert => b"\x1b[2~".to_vec(),
            KeyCode::Delete => b"\x1b[3~".to_vec(),
            KeyCode::F(n) => {
                let code = match n {
                    1 => "\x1bOP",
                    2 => "\x1bOQ",
                    3 => "\x1bOR",
                    4 => "\x1bOS",
                    5 => "\x1b[15~",
                    6 => "\x1b[17~",
                    7 => "\x1b[18~",
                    8 => "\x1b[19~",
                    9 => "\x1b[20~",
                    10 => "\x1b[21~",
                    11 => "\x1b[23~",
                    12 => "\x1b[24~",
                    _ => return None,
                };
                code.as_bytes().to_vec()
            }
            _ => return None,
        };

        if alt && matches!(key.code, KeyCode::Char(_)) {
            let mut prefixed = vec![0x1b];
            prefixed.extend(bytes);
            Some(prefixed)
        } else {
            Some(bytes)
        }
    }

    fn cell_style(cell: &vt100::Cell) -> Style {
        let mut style = Style::default()
            .fg(term_color(cell.fgcolor()))
            .bg(term_color(cell.bgcolor()));
        if cell.bold() {
            style = style.add_modifier(Modifier::BOLD);
        }
        if cell.italic() {
            style = style.add_modifier(Modifier::ITALIC);
        }
        if cell.underline() {
            style = style.add_modifier(Modifier::UNDERLINED);
        }
        if cell.inverse() {
            style = style.add_modifier(Modifier::REVERSED);
        }
        style
    }

    fn line(&self, row: u16, width: u16) -> Line<'static> {
        let screen = self.parser.screen();
        let mut spans = Vec::new();
        let mut run = String::new();
        let mut style = Style::default();
        for col in 0..width {
            let Some(cell) = screen.cell(row, col) else {
                break;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let here = Self::cell_style(cell);
            if here != style && !run.is_empty() {
                spans.push(Span::styled(std::mem::take(&mut run), style));
            }
            style = here;
            run.push_str(&cell.contents());
        }
        if !run.is_empty() {
            spans.push(Span::styled(run, style));
        }
        Line::from(spans)
    }
}

impl Default for TerminalPanel {
    fn default() -> Self {
        Self::new(&crate::config::TerminalConfig::default())
    }
}

fn term_color(color: TermColor) -> Color {
    match color {
        TermColor::Default => Color::Reset,
        TermColor::Idx(index) => Color::Indexed(index),
        TermColor::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

impl Panel for TerminalPanel {
    fn title(&self) -> String {
        "shell".to_string()
    }

    fn counter(&self) -> Option<String> {
        let offset = self.scroll_offset();
        (offset > 0).then(|| format!("{offset}↑"))
    }

    fn bindings(&self) -> &[Binding] {
        if self.scroll_mode {
            SCROLL_BINDINGS
        } else {
            BINDINGS
        }
    }

    fn max_width(&self) -> Option<u16> {
        None
    }

    fn max_height(&self) -> Option<u16> {
        None
    }

    fn refresh_interval(&self) -> Duration {
        Duration::from_millis(16)
    }

    fn tick(&mut self) -> bool {
        if self.exited {
            return false;
        }
        if !self.started {
            return self.start().is_ok();
        }
        while let Ok(chunk) = self.output.try_recv() {
            self.parser.process(&chunk);
        }
        let contents = self.parser.screen().contents();
        // The offset moves on its own while scrolled: new output is anchored
        // in place by the parser, which lengthens the history under the view.
        // The counter still needs to follow it.
        let scrollback = self.scroll_offset();
        let changed = contents != self.last_contents || scrollback != self.last_scrollback;
        if changed {
            self.last_contents = contents;
            self.last_scrollback = scrollback;
        }
        let exited = self
            .child
            .as_mut()
            .is_some_and(|child| child.try_wait().is_ok_and(|status| status.is_some()));
        if exited {
            self.exited = true;
        }
        changed
    }

    fn events(&mut self) -> Vec<crate::watch::Event> {
        Vec::new()
    }

    fn overlay(&self) -> Option<&crate::prompt::Prompt> {
        None
    }

    fn alert(&self) -> Option<crate::panel::Alert> {
        None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, ctx: RenderContext<'_>) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        if let Some(error) = &self.error {
            let msg = crate::grid::truncate(error, usize::from(area.width));
            frame.render_widget(
                Paragraph::new(Span::styled(msg, Style::default().fg(ctx.theme.error))),
                area,
            );
            return;
        }
        if !self.started {
            let msg = crate::grid::truncate("shell not started", usize::from(area.width));
            frame.render_widget(Paragraph::new(msg), area);
            return;
        }
        if self.size != (area.height, area.width) {
            self.size = (area.height, area.width);
            if let Some(master) = self.master.as_mut() {
                let _ = master.resize(PtySize {
                    rows: area.height,
                    cols: area.width,
                    pixel_width: 0,
                    pixel_height: 0,
                });
            }
            self.parser.set_size(area.height, area.width);
        }

        let lines: Vec<Line> = (0..area.height)
            .map(|row| self.line(row, area.width))
            .collect();
        frame.render_widget(Paragraph::new(lines), area);

        // A real terminal shows where the shell thinks the cursor is, and a
        // shell that hides it said so. Drawing it only when focused keeps the
        // dashboard from looking like two things are typing.
        let screen = self.parser.screen();
        let (row, col) = screen.cursor_position();
        if ctx.focused
            && !self.scroll_mode
            && screen.scrollback() == 0
            && row < area.height
            && col < area.width
        {
            frame.set_cursor_position((area.x + col, area.y + row));
        }
    }

    fn set_keys(&mut self, _config: &crate::config::Config) {}

    fn handle_key(&mut self, key: KeyEvent) -> KeyOutcome {
        if Self::is_leave(&key) {
            self.leave_scroll();
            return KeyOutcome::Released;
        }
        if self.scroll_mode {
            return self.handle_scroll_key(key);
        }
        if Self::is_scroll_toggle(&key) && self.can_scroll() {
            self.scroll_mode = true;
            return KeyOutcome::Consumed;
        }
        if self.exited || !self.started {
            return KeyOutcome::Ignored;
        }
        let Some(bytes) = Self::key_bytes(&key) else {
            return KeyOutcome::Ignored;
        };
        self.write(&bytes);
        KeyOutcome::Consumed
    }

    fn copy_selection(&mut self) -> KeyOutcome {
        KeyOutcome::Ignored
    }

    fn handle_paste(&mut self, text: &str) -> KeyOutcome {
        if self.exited || !self.started {
            return KeyOutcome::Ignored;
        }
        self.leave_scroll();
        self.write(text.as_bytes());
        KeyOutcome::Consumed
    }

    fn handle_mouse(&mut self, event: MouseEvent, _area: Rect) -> KeyOutcome {
        let lines = 3;
        match event.kind {
            MouseEventKind::ScrollUp => {
                if !self.can_scroll() {
                    return KeyOutcome::Ignored;
                }
                let before = self.scroll_offset();
                self.scroll_up(lines);
                if self.scroll_offset() == before {
                    return KeyOutcome::Ignored;
                }
                self.scroll_mode = true;
                KeyOutcome::Consumed
            }
            MouseEventKind::ScrollDown => {
                if !self.scroll_mode {
                    return KeyOutcome::Ignored;
                }
                let before = self.scroll_offset();
                self.scroll_down(lines);
                if self.scroll_offset() == before {
                    KeyOutcome::Ignored
                } else {
                    KeyOutcome::Consumed
                }
            }
            _ => KeyOutcome::Ignored,
        }
    }

    /// The shell has the keyboard whenever it is focused; there is no separate
    /// "active" mode to switch into.
    fn captures_input(&self) -> bool {
        false
    }

    fn intercepts_interrupt(&self) -> bool {
        // Ctrl+C belongs to the child process, so it interrupts the command
        // running in the shell rather than quitting the dashboard.
        !self.exited && self.started
    }

    fn remember(&self, _state: &mut crate::state::UiState) {}

    fn inject_input(&mut self, text: &str) {
        if self.exited || !self.started {
            return;
        }
        self.leave_scroll();
        self.write(text.as_bytes());
    }

    fn shutdown(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
        }
        self.writer = None;
        self.master = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn unstarted() -> TerminalPanel {
        TerminalPanel {
            master: None,
            writer: None,
            child: None,
            output: mpsc::channel().1,
            parser: vt100::Parser::new(24, 80, 0),
            size: (24, 80),
            started: false,
            exited: true,
            last_contents: String::new(),
            last_scrollback: 0,
            error: None,
            scrollback: 0,
            scroll_mode: false,
        }
    }

    /// A started panel whose parser already holds more lines than fit, without
    /// spawning a real shell.
    fn with_history(rows: u16, cols: u16, scrollback: usize) -> TerminalPanel {
        let mut parser = vt100::Parser::new(rows, cols, scrollback);
        for line in 0..20 {
            parser.process(format!("line {line}\r\n").as_bytes());
        }
        TerminalPanel {
            master: None,
            writer: None,
            child: None,
            output: mpsc::channel().1,
            parser,
            size: (rows, cols),
            started: true,
            exited: false,
            last_contents: String::new(),
            last_scrollback: 0,
            error: None,
            scrollback,
            scroll_mode: false,
        }
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn wheel(kind: MouseEventKind) -> MouseEvent {
        MouseEvent {
            kind,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn tab_and_shift_tab_reach_the_shell() {
        assert_eq!(
            TerminalPanel::key_bytes(&key(KeyCode::Tab)),
            Some(vec![b'\t'])
        );
        assert_eq!(
            TerminalPanel::key_bytes(&key(KeyCode::BackTab)),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(
            TerminalPanel::key_bytes(&KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT)),
            Some(b"\x1b[Z".to_vec())
        );
    }

    #[test]
    fn ctrl_arrows_stay_with_the_dashboard() {
        for code in [KeyCode::Left, KeyCode::Right, KeyCode::Up, KeyCode::Down] {
            assert_eq!(
                TerminalPanel::key_bytes(&KeyEvent::new(code, KeyModifiers::CONTROL)),
                None,
                "{code:?}"
            );
        }
    }

    #[test]
    fn ctrl_g_leaves_even_when_the_shell_never_started() {
        let mut panel = unstarted();
        assert_eq!(
            panel.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL)),
            KeyOutcome::Released
        );
        assert_eq!(
            panel.handle_key(key(KeyCode::Tab)),
            KeyOutcome::Ignored,
            "a dead shell leaves Tab to the dashboard"
        );
    }

    #[test]
    fn the_vim_motions_are_the_scroll_motions() {
        let ctrl = KeyModifiers::CONTROL;
        for (code, modifiers, action) in [
            (KeyCode::Char('k'), KeyModifiers::NONE, ScrollAction::LineUp),
            (KeyCode::Up, KeyModifiers::NONE, ScrollAction::LineUp),
            (
                KeyCode::Char('j'),
                KeyModifiers::NONE,
                ScrollAction::LineDown,
            ),
            (KeyCode::Down, KeyModifiers::NONE, ScrollAction::LineDown),
            (KeyCode::Char('u'), ctrl, ScrollAction::HalfPageUp),
            (KeyCode::Char('d'), ctrl, ScrollAction::HalfPageDown),
            (KeyCode::Char('b'), ctrl, ScrollAction::PageUp),
            (KeyCode::Char('f'), ctrl, ScrollAction::PageDown),
            (KeyCode::Char('g'), KeyModifiers::NONE, ScrollAction::Top),
            (KeyCode::Char('G'), KeyModifiers::NONE, ScrollAction::Bottom),
            (KeyCode::PageUp, KeyModifiers::NONE, ScrollAction::PageUp),
            (
                KeyCode::PageDown,
                KeyModifiers::NONE,
                ScrollAction::PageDown,
            ),
            (KeyCode::Home, KeyModifiers::NONE, ScrollAction::Top),
            (KeyCode::End, KeyModifiers::NONE, ScrollAction::Bottom),
        ] {
            assert_eq!(
                TerminalPanel::scroll_action(&KeyEvent::new(code, modifiers)),
                Some(action),
                "{code:?}"
            );
        }
        assert_eq!(
            TerminalPanel::scroll_action(&key(KeyCode::Char('q'))),
            None,
            "an ordinary key belongs to the shell"
        );
    }

    #[test]
    fn ctrl_s_scrolls_with_j_and_k() {
        let mut panel = with_history(4, 20, 100);
        assert_eq!(panel.counter(), None);
        assert_eq!(panel.handle_key(ctrl('s')), KeyOutcome::Consumed);
        assert!(panel.scroll_mode);

        assert_eq!(
            panel.handle_key(key(KeyCode::Char('k'))),
            KeyOutcome::Consumed
        );
        assert_eq!(panel.scroll_offset(), 1);
        assert_eq!(panel.counter(), Some("1↑".to_string()));

        assert_eq!(
            panel.handle_key(key(KeyCode::Char('j'))),
            KeyOutcome::Consumed
        );
        assert_eq!(panel.scroll_offset(), 0);
        assert_eq!(panel.counter(), None);
    }

    #[test]
    fn scrolling_stops_at_the_top_and_the_bottom() {
        let mut panel = with_history(4, 20, 100);
        panel.handle_key(ctrl('s'));

        panel.handle_key(key(KeyCode::Char('g')));
        let top = panel.scroll_offset();
        assert!(top > 0, "the history should reach above the screen");
        panel.handle_key(key(KeyCode::Char('k')));
        assert_eq!(panel.scroll_offset(), top, "k cannot scroll past the top");

        panel.handle_key(key(KeyCode::Char('G')));
        assert_eq!(panel.scroll_offset(), 0);
        panel.handle_key(key(KeyCode::Char('j')));
        assert_eq!(panel.scroll_offset(), 0, "j cannot scroll past live");
    }

    #[test]
    fn esc_and_ctrl_s_return_to_live() {
        let mut panel = with_history(4, 20, 100);
        panel.handle_key(ctrl('s'));
        panel.handle_key(key(KeyCode::Char('k')));
        assert!(panel.scroll_offset() > 0);

        assert_eq!(panel.handle_key(key(KeyCode::Esc)), KeyOutcome::Consumed);
        assert!(!panel.scroll_mode);
        assert_eq!(panel.scroll_offset(), 0);

        panel.handle_key(ctrl('s'));
        panel.handle_key(key(KeyCode::Char('k')));
        assert!(panel.scroll_offset() > 0);
        assert_eq!(panel.handle_key(ctrl('s')), KeyOutcome::Consumed);
        assert!(!panel.scroll_mode);
        assert_eq!(panel.scroll_offset(), 0);
    }

    #[test]
    fn ctrl_g_leaves_from_scroll_mode_and_returns_live() {
        let mut panel = with_history(4, 20, 100);
        panel.handle_key(ctrl('s'));
        panel.handle_key(key(KeyCode::Char('k')));
        assert!(panel.scroll_offset() > 0);

        assert_eq!(panel.handle_key(ctrl('g')), KeyOutcome::Released);
        assert!(!panel.scroll_mode);
        assert_eq!(panel.scroll_offset(), 0);
    }

    #[test]
    fn typing_returns_to_live_and_goes_to_the_shell() {
        let mut panel = with_history(4, 20, 100);
        panel.handle_key(ctrl('s'));
        panel.handle_key(key(KeyCode::Char('k')));
        assert!(panel.scroll_offset() > 0);

        assert_eq!(
            panel.handle_key(key(KeyCode::Char('q'))),
            KeyOutcome::Consumed,
            "the key that resumes is also the key the shell receives"
        );
        assert!(!panel.scroll_mode);
        assert_eq!(panel.scroll_offset(), 0);
    }

    #[test]
    fn zero_scrollback_leaves_ctrl_s_to_the_shell() {
        let mut panel = with_history(4, 20, 0);
        assert_eq!(panel.handle_key(ctrl('s')), KeyOutcome::Consumed);
        assert!(!panel.scroll_mode);
        assert_eq!(panel.scroll_offset(), 0);
    }

    #[test]
    fn the_alternate_screen_keeps_ctrl_s_for_the_child() {
        let mut panel = with_history(4, 20, 100);
        panel.parser.process(b"\x1b[?1049h");
        assert!(panel.parser.screen().alternate_screen());

        assert_eq!(panel.handle_key(ctrl('s')), KeyOutcome::Consumed);
        assert!(
            !panel.scroll_mode,
            "a full-screen app has no history to show"
        );
    }

    #[test]
    fn the_wheel_scrolls_the_history() {
        let mut panel = with_history(4, 20, 100);
        assert_eq!(
            panel.handle_mouse(wheel(MouseEventKind::ScrollUp), Rect::default()),
            KeyOutcome::Consumed
        );
        assert!(panel.scroll_mode);
        assert!(panel.scroll_offset() > 0);

        assert_eq!(
            panel.handle_mouse(wheel(MouseEventKind::ScrollDown), Rect::default()),
            KeyOutcome::Consumed
        );
        assert_eq!(panel.scroll_offset(), 0);
        assert_eq!(
            panel.handle_mouse(wheel(MouseEventKind::ScrollDown), Rect::default()),
            KeyOutcome::Ignored,
            "a wheel with nowhere left to go needs no redraw"
        );
    }
}
