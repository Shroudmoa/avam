//! A live shell panel.
//!
//! Ctrl+F toggles input capture: when active, keys go to the PTY; when inactive,
//! dashboard keys (numbers/tab/q/...) work normally.

use std::io::{Read, Write};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::Result;
use portable_pty::{Child, MasterPty, PtySize};
use portable_pty::{CommandBuilder, native_pty_system};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent};
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::Paragraph;

use crate::frame::Binding;
use crate::panel::{KeyOutcome, Panel, RenderContext};

const ACTIVE_BINDINGS: &[Binding] = &[Binding::primary("Ctrl+F", "detach"), Binding::primary("Ctrl+C", "intr")];
const INACTIVE_BINDINGS: &[Binding] = &[Binding::primary("Ctrl+F", "type")];

pub fn empty() -> TerminalPanel {
    TerminalPanel::build(true)
}

pub struct TerminalPanel {
    master: Option<Box<dyn MasterPty + Send>>,
    child: Option<Box<dyn Child + Send + Sync>>,
    output: mpsc::Receiver<Vec<u8>>,
    parser: vt100::Parser,
    size: (u16, u16),
    started: bool,
    offline: bool,
    last_contents: String,
    exited: bool,
    active: bool,
}

impl TerminalPanel {
    fn build(offline: bool) -> Self {
        Self {
            master: None,
            child: None,
            output: mpsc::channel().1,
            parser: vt100::Parser::new(24, 80, 0),
            size: (24, 80),
            started: false,
            offline,
            last_contents: String::new(),
            exited: false,
            active: false,
        }
    }

    /// A real terminal panel. Start the shell eagerly.
    pub fn new() -> Self {
        let mut panel = Self::build(false);
        let _ = panel.start();
        panel
    }

    fn start(&mut self) -> Result<()> {
        if self.offline { return Ok(()); }
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string());
        let shell = shell.trim();
        let shell = if shell.is_empty() { "/bin/bash" } else { shell };

        let pty = native_pty_system().openpty(PtySize {
            rows: self.size.0.max(1),
            cols: self.size.1.max(1),
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let child = pty.slave.spawn_command(CommandBuilder::new(shell))?;
        let master = pty.master;
        let reader = master.try_clone_reader()?;
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut reader = reader;
            let mut buf = [0u8; 4096];
            loop {
                let n = match reader.read(&mut buf) { Ok(n) => n, Err(_) => break };
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() { break; }
            }
        });
        self.master = Some(master);
        self.child = Some(child);
        self.output = rx;
        self.parser = vt100::Parser::new(self.size.0, self.size.1, 0);
        self.started = true;
        Ok(())
    }
}

impl Default for TerminalPanel {
    fn default() -> Self { Self::new() }
}

impl Panel for TerminalPanel {
    fn title(&self) -> String {
        if self.active { "shell (active)".to_string() } else { "shell".to_string() }
    }
    fn counter(&self) -> Option<String> { None }
    fn bindings(&self) -> &[Binding] {
        if self.active { ACTIVE_BINDINGS } else { INACTIVE_BINDINGS }
    }
    fn max_width(&self) -> Option<u16> { None }
    fn max_height(&self) -> Option<u16> { None }
    fn refresh_interval(&self) -> Duration { Duration::from_millis(16) }

    fn tick(&mut self) -> bool {
        if self.offline || self.exited { return false; }
        if !self.started { return self.start().is_ok(); }
        while let Ok(chunk) = self.output.try_recv() {
            self.parser.process(&chunk);
        }
        let contents = self.parser.screen().contents();
        let changed = contents != self.last_contents;
        if changed { self.last_contents = contents; }
        let exited = self.child.as_mut().is_some_and(|c| c.try_wait().is_ok_and(|s| s.is_some()));
        if exited { self.exited = true; }
        changed
    }

    fn events(&mut self) -> Vec<crate::watch::Event> { Vec::new() }
    fn overlay(&self) -> Option<&crate::prompt::Prompt> { None }
    fn alert(&self) -> Option<crate::panel::Alert> { None }

    fn render(&mut self, frame: &mut Frame, area: Rect, _ctx: RenderContext<'_>) {
        if area.width == 0 || area.height == 0 { return; }
        if self.offline || !self.started {
            let msg = crate::grid::truncate("shell not started (Ctrl+F)", area.width as usize);
            frame.render_widget(Paragraph::new(msg), area);
            return;
        }
        if self.exited {
            let msg = crate::grid::truncate("shell exited", area.width as usize);
            frame.render_widget(Paragraph::new(msg), area);
            return;
        }
        if self.size != (area.height, area.width) {
            self.size = (area.height, area.width);
            if let Some(master) = self.master.as_mut() {
                let _ = master.resize(PtySize { rows: area.height, cols: area.width, pixel_width: 0, pixel_height: 0 });
            }
            self.parser.set_size(area.height, area.width);
        }
        let contents = self.parser.screen().contents();
        let lines: Vec<Line> = contents.split('\n').map(Line::from).collect();
        if !self.active && !lines.is_empty() {
            // small hint when not active
            // (kept out of the way; title already shows state)
        }
        frame.render_widget(Paragraph::new(lines), area);
    }

    fn set_keys(&mut self, _config: &crate::config::Config) {}

    fn handle_key(&mut self, key: KeyEvent) -> KeyOutcome {
        // Ctrl+F toggles active mode.
        if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('f')) {
            self.active = !self.active;
            return KeyOutcome::Consumed;
        }

        if !self.active {
            return KeyOutcome::Ignored;
        }

        if self.offline || !self.started || self.exited {
            return KeyOutcome::Ignored;
        }

        let Some(bytes) = self.key_bytes(&key) else {
            return KeyOutcome::Ignored;
        };
        if let Some(master) = self.master.as_mut() {
            if master.write_all(&bytes).is_err() {
                self.exited = true;
            }
        }
        KeyOutcome::Consumed
    }

    fn copy_selection(&mut self) -> KeyOutcome { KeyOutcome::Ignored }
    fn handle_paste(&mut self, _text: &str) -> KeyOutcome { KeyOutcome::Ignored }
    fn handle_mouse(&mut self, _event: MouseEvent, _area: Rect) -> KeyOutcome { KeyOutcome::Ignored }

    fn captures_input(&self) -> bool {
        self.active
    }

    fn intercepts_interrupt(&self) -> bool {
        // Only intercept Ctrl+C when actively typing in the shell.
        self.active && !self.offline && self.started && !self.exited
    }

    fn remember(&self, _state: &mut crate::state::UiState) {}
    fn inject_input(&mut self, text: &str) {
        if self.offline || !self.started || self.exited { return; }
        if let Some(master) = self.master.as_mut() {
            let _ = master.write_all(text.as_bytes());
        }
    }
    fn shutdown(&mut self) {
        if let Some(mut child) = self.child.take() { let _ = child.kill(); }
        self.master = None;
    }
}

impl TerminalPanel {
    fn key_bytes(&self, key: &KeyEvent) -> Option<Vec<u8>> {
        let modifiers = key.modifiers;
        let bytes = match key.code {
            KeyCode::Char(c) => {
                if modifiers.contains(KeyModifiers::CONTROL) {
                    vec![c as u8 & 0x1f]
                } else {
                    vec![c as u8]
                }
            }
            KeyCode::Enter => vec![b'\r'],
            KeyCode::Backspace => vec![0x7f],
            KeyCode::Tab => vec![b'\t'],
            KeyCode::Up => vec![0x1b, b'A'],
            KeyCode::Down => vec![0x1b, b'B'],
            KeyCode::Right => vec![0x1b, b'C'],
            KeyCode::Left => vec![0x1b, b'D'],
            KeyCode::PageUp => vec![0x1b, b'[', b'5', b'~'],
            KeyCode::PageDown => vec![0x1b, b'[', b'6', b'~'],
            KeyCode::Esc => vec![0x1b],
            _ => return None,
        };
        Some(bytes)
    }
}
