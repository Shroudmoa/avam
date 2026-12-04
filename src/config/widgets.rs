//! One settings struct per widget.
//!
//! These are the *schema of the config file*: `serde` reads them all before any
//! panel exists. Every one sets `deny_unknown_fields`, so a typo is refused
//! rather than silently ignored.

use std::path::PathBuf;

use serde::Deserialize;

/// Shell settings: how much history the terminal keeps above the screen.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerminalConfig {
    /// Rows of history kept above the visible screen. `0` disables scrolling
    /// and leaves `Ctrl+S` to the child shell.
    pub scrollback: usize,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        // tmux's default, and roughly ten megabytes at a wide terminal.
        Self { scrollback: 2000 }
    }
}

/// Command sheet settings: where the `[[cmd]]` sheets live.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CommandsConfig {
    /// Path to the command sheet. `~` is expanded. Defaults to the data directory.
    pub file: Option<PathBuf>,
}

impl Default for CommandsConfig {
    fn default() -> Self {
        Self { file: None }
    }
}

/// CPU chart settings.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CpuConfig {
    /// Number of samples retained in the moving chart.
    pub history: usize,
    /// Seconds between samples.
    pub sample_secs: u64,
    /// Also draw a per-core breakdown when the panel is tall enough.
    pub show_per_core: bool,
    /// Accepted and not read, kept so an old config still loads.
    pub warn_pct: f32,
    /// Accepted and not read, kept so an old config still loads.
    pub critical_pct: f32,
    /// The panel's keys, where the reader has moved them.
    pub keys: crate::keymap::KeysConfig,
}

impl Default for CpuConfig {
    fn default() -> Self {
        Self {
            history: 120,
            sample_secs: 2,
            show_per_core: true,
            warn_pct: 70.0,
            critical_pct: 90.0,
            keys: crate::keymap::KeysConfig::default(),
        }
    }
}

/// Memory chart settings.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemoryConfig {
    /// Number of samples retained in the moving chart.
    pub history: usize,
    /// Seconds between samples.
    pub sample_secs: u64,
    /// Draw a swap row under the graph, when the machine has any.
    pub show_swap: bool,
    /// The panel's keys, where the reader has moved them.
    pub keys: crate::keymap::KeysConfig,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            history: 120,
            sample_secs: 2,
            show_swap: true,
            keys: crate::keymap::KeysConfig::default(),
        }
    }
}

/// Battery panel settings.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BatteryConfig {
    /// Seconds between readings.
    pub sample_secs: u64,
    /// Below this charge, running on the battery, the figure turns amber.
    pub warn_below_pct: u16,
    /// Below this charge, running on the battery, the figure turns red.
    pub alert_below_pct: u16,
}

impl Default for BatteryConfig {
    fn default() -> Self {
        Self {
            sample_secs: 30,
            warn_below_pct: 20,
            alert_below_pct: 10,
        }
    }
}

/// Temperature panel settings.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TemperatureConfig {
    /// Samples to keep; a floor, since the buffer grows to the panel's width.
    pub history: usize,
    /// Seconds between readings.
    pub sample_secs: u64,
    /// `celsius` or `fahrenheit`; `u` toggles it in the panel.
    pub units: String,
    /// Above this, in Celsius, the hottest sensor is an alert. Zero disables.
    pub alert_above_c: u16,
    /// The panel's keys, where the reader has moved them.
    pub keys: crate::keymap::KeysConfig,
}

impl Default for TemperatureConfig {
    fn default() -> Self {
        Self {
            history: 120,
            sample_secs: 5,
            units: "celsius".into(),
            alert_above_c: 95,
            keys: crate::keymap::KeysConfig::default(),
        }
    }
}

impl TemperatureConfig {
    /// Every word `units` takes, spelt exactly so.
    pub const UNITS: [&'static str; 2] = ["celsius", "fahrenheit"];
}

/// Disk panel settings.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DiskConfig {
    /// Seconds between capacity readings.
    pub sample_secs: u64,
    /// Seconds between I/O readings, which feed the graphs.
    pub io_sample_secs: u64,
    /// Samples to keep per graph.
    pub history: usize,
    /// Draw the read and write graphs under each device. `i` toggles it.
    pub show_io: bool,
    /// At or above this percentage used, a volume's figures turn amber.
    pub warn_above_pct: u16,
    /// At or above this percentage used, a volume's figures turn red.
    pub alert_above_pct: u16,
    /// The panel's keys, where the reader has moved them.
    pub keys: crate::keymap::KeysConfig,
}

impl Default for DiskConfig {
    fn default() -> Self {
        Self {
            sample_secs: 30,
            io_sample_secs: 2,
            history: 120,
            show_io: true,
            warn_above_pct: 80,
            alert_above_pct: 95,
            keys: crate::keymap::KeysConfig::default(),
        }
    }
}

/// Network chart settings.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkConfig {
    /// Interfaces to include. Empty means every non-loopback interface.
    pub interfaces: Vec<String>,
    /// Number of samples retained in the moving chart.
    pub history: usize,
    /// Seconds between samples.
    pub sample_secs: u64,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            interfaces: Vec::new(),
            history: 120,
            sample_secs: 2,
        }
    }
}
