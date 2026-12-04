//! A real shell in a panel, backed by its own PTY.
//!
//! The panel is a terminal first: when it has focus, what you type goes to the
//! child shell, including the characters the dashboard would otherwise claim.
//! `Tab` and the resize chords are the exceptions — the dashboard needs a way
//! to move on — so they are left to the shell around it.

use std::io::{Read, Write};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use vt100::Color as TermColor;

use crate::frame::Binding;
use crate::panel::{KeyOutcome, Panel, RenderContext};

const BINDINGS: &[Binding] = &[Binding::primary("Tab", "leave")];

pub struct TerminalPanel {
    master: Option<Box<dyn MasterPty + Send>>,
    child: Option<Box<dyn Child + Send + Sync>>,
    output: mpsc::Receiver<Vec<u8>>,
    parser: vt100::Parser,
    size: (u16, u16),
    started: bool,
    exited: bool,
    last_contents: String,
    error: Option<String>,
}

impl TerminalPanel {
    /// A real terminal panel. Start the shell eagerly.
    pub fn new() -> Self {
        let mut panel = Self {
            master: None,
            child: None,
            output: mpsc::channel().1,
            parser: vt100::Parser::new(24, 80, 0),
            size: (24, 80),
            started: false,
            exited: false,
            last_contents: String::new(),
            error: None,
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
        self.child = Some(child);
        self.output = rx;
        self.parser = vt100::Parser::new(self.size.0, self.size.1, 0);
        self.started = true;
        self.error = None;
        Ok(())
    }

    /// Send raw bytes to the child, ending the panel if the pty has gone.
    fn write(&mut self, bytes: &[u8]) {
        if let Some(master) = self.master.as_mut()
            && master.write_all(bytes).is_err()
        {
            self.exited = true;
        }
    }

    fn key_bytes(key: &KeyEvent) -> Option<Vec<u8>> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        let bytes = match key.code {
            // The dashboard owns these: Tab moves focus, and Ctrl+arrows resize.
            KeyCode::Tab | KeyCode::BackTab => return None,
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
        Self::new()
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
        None
    }

    fn bindings(&self) -> &[Binding] {
        BINDINGS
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
        let changed = contents != self.last_contents;
        if changed {
            self.last_contents = contents;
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
        if ctx.focused && row < area.height && col < area.width {
            frame.set_cursor_position((area.x + col, area.y + row));
        }
    }

    fn set_keys(&mut self, _config: &crate::config::Config) {}

    fn handle_key(&mut self, key: KeyEvent) -> KeyOutcome {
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
        self.write(text.as_bytes());
        KeyOutcome::Consumed
    }

    fn handle_mouse(&mut self, _event: MouseEvent, _area: Rect) -> KeyOutcome {
        KeyOutcome::Ignored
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
        self.write(text.as_bytes());
    }

    fn shutdown(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
        }
        self.master = None;
    }
}
