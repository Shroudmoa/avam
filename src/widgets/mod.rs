//! Built-in widgets and the registry that turns a config name into a panel.
//!
//! The dashboard is a terminal workspace: a real PTY-backed shell, a command
//! sheet, and the system-monitor panels. Historical information panels were
//! removed in the avam fork.

pub mod battery;
pub mod commands;
pub mod cpu;
pub mod disk;
pub mod memory;
pub mod network;
pub mod temperature;
pub mod terminal;

use anyhow::Result;

use crate::config::Config;
use crate::panel::Panel;

/// Every widget id accepted in the `[layout]` table.
pub const WIDGET_NAMES: &[&str] = &[
    "terminal",
    "commands",
    "cpu",
    "memory",
    "disk",
    "network",
    "battery",
    "temperature",
];

/// A panel whose keys can be moved, under `[<widget>.keys]` in the config.
pub struct KeyScope {
    pub widget: &'static str,
    pub keys: fn(&Config) -> &crate::keymap::KeysConfig,
    pub keys_mut: fn(&mut Config) -> &mut crate::keymap::KeysConfig,
    /// Build the panel's keymap from a table and list it, or say why not.
    pub listing: fn(&crate::keymap::KeysConfig) -> Result<Vec<crate::keymap::Listed>, String>,
}

/// Every panel whose keys can be moved. The battery and network panels have no
/// keys; the terminal's keys are whatever the child shell expects.
pub const KEY_SCOPES: &[KeyScope] = &[
    KeyScope {
        widget: "cpu",
        keys: |config| &config.cpu.keys,
        keys_mut: |config| &mut config.cpu.keys,
        listing: |keys| cpu::keymap(keys).map(|map| map.listing()),
    },
    KeyScope {
        widget: "memory",
        keys: |config| &config.memory.keys,
        keys_mut: |config| &mut config.memory.keys,
        listing: |keys| memory::keymap(keys).map(|map| map.listing()),
    },
    KeyScope {
        widget: "disk",
        keys: |config| &config.disk.keys,
        keys_mut: |config| &mut config.disk.keys,
        listing: |keys| disk::keymap(keys).map(|map| map.listing()),
    },
    KeyScope {
        widget: "temperature",
        keys: |config| &config.temperature.keys,
        keys_mut: |config| &mut config.temperature.keys,
        listing: |keys| temperature::keymap(keys).map(|map| map.listing()),
    },
];

/// Whether `name` refers to a widget avam knows how to build.
pub fn is_known_widget(name: &str) -> bool {
    WIDGET_NAMES.contains(&name)
}

/// Construct a panel by widget id.
pub fn build(name: &str, config: &Config) -> Result<Option<Box<dyn Panel>>> {
    build_with(name, config, None)
}

/// Construct a panel by widget id, with the live shell's command sink attached
/// for the ones that take it: the command sheet sends picked commands here.
pub fn build_with(
    name: &str,
    config: &Config,
    shell: Option<std::sync::mpsc::Sender<String>>,
) -> Result<Option<Box<dyn Panel>>> {
    let mut panel: Box<dyn Panel> = match name {
        "terminal" => Box::new(terminal::TerminalPanel::new(&config.terminal)),
        "commands" => Box::new(commands::CommandsPanel::new(config, shell)?),
        "cpu" => Box::new(cpu::CpuPanel::new(config.cpu.clone())),
        "memory" => Box::new(memory::MemoryPanel::new(config.memory.clone())),
        "disk" => Box::new(disk::DiskPanel::new(config.disk.clone())),
        "network" => Box::new(network::NetworkPanel::new(config.network.clone())),
        "battery" => Box::new(battery::BatteryPanel::new(config.battery.clone())),
        "temperature" => Box::new(temperature::TemperaturePanel::new(
            config.temperature.clone(),
        )),
        _ => {
            let Some(plugin) = config.plugin(name) else {
                return Ok(None);
            };
            Box::new(crate::plugin::PluginPanel::new(plugin.clone()))
        }
    };
    panel.set_keys(config);
    Ok(Some(panel))
}

/// Reading a panel back off the screen, for every test that does.
#[cfg(test)]
pub(crate) mod testing {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;

    use crate::panel::{Panel, RenderContext};
    use crate::theme::Theme;

    /// A buffer as text, one string a row with every cell's symbol in order
    /// and the trailing blanks kept, so a column can be read by position.
    pub(crate) fn rows(buffer: &Buffer) -> Vec<String> {
        let area = buffer.area;
        (area.top()..area.bottom())
            .map(|y| {
                (area.left()..area.right())
                    .map(|x| buffer[(x, y)].symbol())
                    .collect()
            })
            .collect()
    }

    /// What `panel` draws into a `width` by `height` screen in `theme`, with
    /// an empty watch log behind it.
    pub(crate) fn render_in(
        panel: &mut dyn Panel,
        width: u16,
        height: u16,
        theme: &Theme,
        focused: bool,
    ) -> Buffer {
        let gradients = theme.gradients();
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a test backend");
        terminal
            .draw(|frame| {
                panel.render(
                    frame,
                    frame.area(),
                    RenderContext {
                        theme,
                        gradients: &gradients,
                        focused,
                        watch: &crate::watch::WatchLog::default(),
                    },
                );
            })
            .expect("draws");
        terminal.backend().buffer().clone()
    }

    /// What `panel` draws focused, in the default theme.
    pub(crate) fn rendered(panel: &mut dyn Panel, width: u16, height: u16) -> Buffer {
        render_in(panel, width, height, &Theme::default(), true)
    }

    /// What a panel draws at `width` by `height`, one string a row with the
    /// trailing blanks trimmed.
    pub(crate) fn screen(panel: &mut dyn Panel, width: u16, height: u16) -> Vec<String> {
        rows(&rendered(panel, width, height))
            .into_iter()
            .map(|row| row.trim_end().to_string())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_advertised_widget_is_recognised() {
        for name in WIDGET_NAMES {
            assert!(is_known_widget(name), "{name} is advertised but unknown");
        }
    }

    #[test]
    fn unknown_widgets_are_rejected() {
        assert!(!is_known_widget("nope"));
        assert!(!is_known_widget(""));
        assert!(!is_known_widget("CPU"), "matching must be exact");
        assert!(!is_known_widget("clocks"));
    }

    #[test]
    fn the_default_layout_only_references_real_widgets() {
        let config = Config::default();
        for row in &config.layout.rows {
            for panel in &row.panels {
                assert!(
                    is_known_widget(&panel.widget),
                    "default layout references unknown widget `{}`",
                    panel.widget
                );
            }
        }
    }
}
