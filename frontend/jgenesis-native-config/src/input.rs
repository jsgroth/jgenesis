pub mod mappings;
mod serialize;

use crate::input::mappings::PceInputConfig;
use crate::input::mappings::{
    GameBoyInputConfig, GbaInputConfig, GenesisInputConfig, HotkeyConfig, NesInputConfig,
    SmsGgInputConfig, SnesInputConfig,
};
use jgenesis_proc_macros::{EnumAll, EnumDisplay, EnumFromStr, deserialize_default_on_error};
use sdl3::keyboard::{Keycode, Scancode};
use sdl3::mouse::MouseButton;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fmt::{Display, Formatter};
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyboardInput {
    Keycode(Keycode),
    Scancode(Scancode),
}

impl KeyboardInput {
    fn display(self) -> Cow<'static, str> {
        match self {
            Self::Keycode(keycode) => keycode_to_str(keycode),
            Self::Scancode(scancode) => scancode_to_str(scancode).into(),
        }
    }

    fn serialize_to_str(self) -> String {
        match self {
            Self::Keycode(keycode) => keycode_to_str(keycode).to_string(),
            Self::Scancode(scancode) => serialize_scancode(scancode),
        }
    }

    fn deserialize_from_str(s: &str) -> Option<Self> {
        keycode_from_str(s)
            .map(Self::Keycode)
            .or_else(|| deserialize_scancode(s).map(Self::Scancode))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AxisDirection {
    Positive,
    Negative,
}

impl AxisDirection {
    #[inline]
    #[must_use]
    pub fn from_value(value: i16) -> Self {
        if value >= 0 { Self::Positive } else { Self::Negative }
    }

    #[inline]
    #[must_use]
    pub fn inverse(self) -> Self {
        match self {
            Self::Positive => Self::Negative,
            Self::Negative => Self::Positive,
        }
    }
}

impl Display for AxisDirection {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Positive => write!(f, "+"),
            Self::Negative => write!(f, "-"),
        }
    }
}

impl FromStr for AxisDirection {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "+" => Ok(Self::Positive),
            "-" => Ok(Self::Negative),
            _ => Err(format!("Invalid AxisDirection string: {s}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, EnumDisplay, EnumFromStr, EnumAll)]
pub enum HatDirection {
    Up,
    Left,
    Right,
    Down,
}

impl HatDirection {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GamepadAction {
    Button(u8),
    Axis(u8, AxisDirection),
    Hat(u8, HatDirection),
}

impl Display for GamepadAction {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Button(idx) => write!(f, "Button {idx}"),
            Self::Axis(idx, direction) => write!(f, "Axis {idx} {direction}"),
            Self::Hat(idx, direction) => write!(f, "Hat {idx} {direction}"),
        }
    }
}

impl FromStr for GamepadAction {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err_fn = || format!("Invalid gamepad action string: {s}");

        let mut split = s.split_ascii_whitespace();
        let Some(input_type) = split.next() else {
            return Err(err_fn());
        };

        let Some(idx) = split.next().and_then(|idx| idx.parse().ok()) else {
            return Err(err_fn());
        };

        match input_type {
            "Button" | "button" => Ok(Self::Button(idx)),
            "Axis" | "axis" => {
                let Some(direction) = split.next().and_then(|direction| direction.parse().ok())
                else {
                    return Err(err_fn());
                };

                Ok(Self::Axis(idx, direction))
            }
            "Hat" | "hat" => {
                let Some(direction) = split.next().and_then(|direction| direction.parse().ok())
                else {
                    return Err(err_fn());
                };

                Ok(Self::Hat(idx, direction))
            }
            _ => Err(err_fn()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GenericInput {
    Keyboard(KeyboardInput),
    Gamepad { gamepad_idx: u32, action: GamepadAction },
    Mouse(MouseButton),
}

impl Display for GenericInput {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            &Self::Keyboard(key) => write!(f, "Key: {}", key.display()),
            Self::Gamepad { gamepad_idx, action } => write!(f, "Gamepad {gamepad_idx}: {action}"),
            Self::Mouse(mouse_button) => write!(f, "Mouse: {mouse_button:?}"),
        }
    }
}

fn keycode_to_str(keycode: Keycode) -> Cow<'static, str> {
    match keycode {
        Keycode::LShift | Keycode::RShift => "Shift".into(),
        Keycode::LCtrl | Keycode::RCtrl => "Ctrl".into(),
        Keycode::LAlt | Keycode::RAlt => "Alt".into(),
        _ => keycode.name().into(),
    }
}

fn keycode_from_str(s: &str) -> Option<Keycode> {
    match s {
        // SDL2 -> SDL3 keycode name changes
        "Backquote" => Some(Keycode::Grave),
        "Quote" => Some(Keycode::Apostrophe),
        "Quotedbl" => Some(Keycode::DblApostrophe),
        // Modifier keys
        "Shift" => Some(Keycode::LShift),
        "Ctrl" => Some(Keycode::LCtrl),
        "Alt" => Some(Keycode::LAlt),
        _ => {
            if s == Keycode::RShift.name().as_str() {
                Some(Keycode::LShift)
            } else if s == Keycode::RCtrl.name().as_str() {
                Some(Keycode::LCtrl)
            } else if s == Keycode::RAlt.name().as_str() {
                Some(Keycode::LAlt)
            } else {
                Keycode::from_name(s)
            }
        }
    }
}

const SCANCODE_PREFIX: &str = "Scancode ";

fn scancode_to_str(scancode: Scancode) -> &'static str {
    match scancode {
        Scancode::LCtrl | Scancode::RCtrl => "Ctrl",
        Scancode::LAlt | Scancode::RAlt => "Alt",
        Scancode::LShift | Scancode::RShift => "Shift",
        _ => scancode.name(),
    }
}

fn serialize_scancode(scancode: Scancode) -> String {
    format!("{SCANCODE_PREFIX}{}", scancode_to_str(scancode))
}

fn deserialize_scancode(mut s: &str) -> Option<Scancode> {
    if !s.starts_with(SCANCODE_PREFIX) {
        return None;
    }

    s = &s[SCANCODE_PREFIX.len()..];

    match s {
        "Ctrl" => Some(Scancode::LCtrl),
        "Alt" => Some(Scancode::LAlt),
        "Shift" => Some(Scancode::LShift),
        _ => {
            if s == Scancode::RCtrl.name() {
                Some(Scancode::LCtrl)
            } else if s == Scancode::RAlt.name() {
                Some(Scancode::LAlt)
            } else if s == Scancode::RShift.name() {
                Some(Scancode::RShift)
            } else {
                Scancode::from_name(s)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, EnumDisplay, EnumAll)]
pub enum Hotkey {
    Exit,
    ToggleFullscreen,
    SoftReset,
    HardReset,
    PowerOff,
    FastForward,
    Rewind,
    Pause,
    StepFrame,
    CancelMouseInput,
    EndCapture,
    ToggleOverclocking,
    OpenDebugger,
    SaveState,
    LoadState,
    NextSaveStateSlot,
    PrevSaveStateSlot,
    SaveStateSlot0,
    LoadStateSlot0,
    SaveStateSlot1,
    LoadStateSlot1,
    SaveStateSlot2,
    LoadStateSlot2,
    SaveStateSlot3,
    LoadStateSlot3,
    SaveStateSlot4,
    LoadStateSlot4,
    SaveStateSlot5,
    LoadStateSlot5,
    SaveStateSlot6,
    LoadStateSlot6,
    SaveStateSlot7,
    LoadStateSlot7,
    SaveStateSlot8,
    LoadStateSlot8,
    SaveStateSlot9,
    LoadStateSlot9,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactHotkey {
    PowerOff,
    Exit,
    ToggleFullscreen,
    SaveState,
    LoadState,
    SaveStateSlot(usize),
    LoadStateSlot(usize),
    NextSaveStateSlot,
    PrevSaveStateSlot,
    SoftReset,
    HardReset,
    Pause,
    StepFrame,
    FastForward,
    Rewind,
    CancelMouseInput,
    EndCapture,
    ToggleOverclocking,
    OpenDebugger,
}

impl Hotkey {
    #[inline]
    #[must_use]
    pub fn to_compact(self) -> CompactHotkey {
        match self {
            Self::PowerOff => CompactHotkey::PowerOff,
            Self::Exit => CompactHotkey::Exit,
            Self::ToggleFullscreen => CompactHotkey::ToggleFullscreen,
            Self::SaveState => CompactHotkey::SaveState,
            Self::LoadState => CompactHotkey::LoadState,
            Self::NextSaveStateSlot => CompactHotkey::NextSaveStateSlot,
            Self::PrevSaveStateSlot => CompactHotkey::PrevSaveStateSlot,
            Self::SoftReset => CompactHotkey::SoftReset,
            Self::HardReset => CompactHotkey::HardReset,
            Self::Pause => CompactHotkey::Pause,
            Self::StepFrame => CompactHotkey::StepFrame,
            Self::FastForward => CompactHotkey::FastForward,
            Self::Rewind => CompactHotkey::Rewind,
            Self::CancelMouseInput => CompactHotkey::CancelMouseInput,
            Self::EndCapture => CompactHotkey::EndCapture,
            Self::ToggleOverclocking => CompactHotkey::ToggleOverclocking,
            Self::OpenDebugger => CompactHotkey::OpenDebugger,
            Self::SaveStateSlot0 => CompactHotkey::SaveStateSlot(0),
            Self::SaveStateSlot1 => CompactHotkey::SaveStateSlot(1),
            Self::SaveStateSlot2 => CompactHotkey::SaveStateSlot(2),
            Self::SaveStateSlot3 => CompactHotkey::SaveStateSlot(3),
            Self::SaveStateSlot4 => CompactHotkey::SaveStateSlot(4),
            Self::SaveStateSlot5 => CompactHotkey::SaveStateSlot(5),
            Self::SaveStateSlot6 => CompactHotkey::SaveStateSlot(6),
            Self::SaveStateSlot7 => CompactHotkey::SaveStateSlot(7),
            Self::SaveStateSlot8 => CompactHotkey::SaveStateSlot(8),
            Self::SaveStateSlot9 => CompactHotkey::SaveStateSlot(9),
            Self::LoadStateSlot0 => CompactHotkey::LoadStateSlot(0),
            Self::LoadStateSlot1 => CompactHotkey::LoadStateSlot(1),
            Self::LoadStateSlot2 => CompactHotkey::LoadStateSlot(2),
            Self::LoadStateSlot3 => CompactHotkey::LoadStateSlot(3),
            Self::LoadStateSlot4 => CompactHotkey::LoadStateSlot(4),
            Self::LoadStateSlot5 => CompactHotkey::LoadStateSlot(5),
            Self::LoadStateSlot6 => CompactHotkey::LoadStateSlot(6),
            Self::LoadStateSlot7 => CompactHotkey::LoadStateSlot(7),
            Self::LoadStateSlot8 => CompactHotkey::LoadStateSlot(8),
            Self::LoadStateSlot9 => CompactHotkey::LoadStateSlot(9),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamepadAxis {
    pub gamepad_idx: u32,
    pub axis_idx: u8,
}

impl Display for GamepadAxis {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "Gamepad {} Axis {}", self.gamepad_idx, self.axis_idx)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, EnumDisplay, Serialize, Deserialize)]
pub enum ConfigAccelerometerControl {
    #[default]
    Accelerometer,
    JoystickAxis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccelerometerControl {
    Accelerometer,
    JoystickAxis { x: GamepadAxis, y: GamepadAxis },
}

impl Display for AccelerometerControl {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Accelerometer => write!(f, "Accelerometer"),
            Self::JoystickAxis { x, y } => write!(f, "JoystickAxis {{ x: {x}, y: {y} }}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, EnumDisplay, Serialize, Deserialize)]
pub enum ConfigGyroControl {
    #[default]
    Gyroscope,
    JoystickAxis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GyroControl {
    Gyroscope,
    JoystickAxis(GamepadAxis),
}

impl Display for GyroControl {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gyroscope => write!(f, "Gyroscope"),
            Self::JoystickAxis(axis) => write!(f, "{axis}"),
        }
    }
}

#[deserialize_default_on_error]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputAppConfig {
    pub smsgg: SmsGgInputConfig,
    pub genesis: GenesisInputConfig,
    pub nes: NesInputConfig,
    pub snes: SnesInputConfig,
    pub game_boy: GameBoyInputConfig,
    pub game_boy_advance: GbaInputConfig,
    pub pc_engine: PceInputConfig,
    pub hotkeys: HotkeyConfig,
    pub axis_deadzone: i16,
    pub rumble_enabled: bool,
    pub accelerometer_control: ConfigAccelerometerControl,
    pub invert_accelerometer_axes: bool,
    pub accelerometer_x_axis: GamepadAxis,
    pub accelerometer_y_axis: GamepadAxis,
    pub gyro_control: ConfigGyroControl,
    pub gyro_sensitivity: f32,
    pub gyro_axis: GamepadAxis,
    pub invert_gyro_joy_axis: bool,
}

const DEFAULT_AXIS_DEADZONE: i16 = 8000;

impl Default for InputAppConfig {
    fn default() -> Self {
        Self {
            smsgg: SmsGgInputConfig::default(),
            genesis: GenesisInputConfig::default(),
            nes: NesInputConfig::default(),
            snes: SnesInputConfig::default(),
            game_boy: GameBoyInputConfig::default(),
            game_boy_advance: GbaInputConfig::default(),
            pc_engine: PceInputConfig::default(),
            hotkeys: HotkeyConfig::default(),
            axis_deadzone: DEFAULT_AXIS_DEADZONE,
            rumble_enabled: true,
            accelerometer_control: ConfigAccelerometerControl::default(),
            invert_accelerometer_axes: false,
            accelerometer_x_axis: GamepadAxis { gamepad_idx: 0, axis_idx: 0 },
            accelerometer_y_axis: GamepadAxis { gamepad_idx: 0, axis_idx: 1 },
            gyro_control: ConfigGyroControl::default(),
            gyro_sensitivity: 1.0,
            gyro_axis: GamepadAxis { gamepad_idx: 0, axis_idx: 0 },
            invert_gyro_joy_axis: false,
        }
    }
}

impl InputAppConfig {
    #[inline]
    #[must_use]
    pub fn accelerometer_control(&self) -> AccelerometerControl {
        match self.accelerometer_control {
            ConfigAccelerometerControl::Accelerometer => AccelerometerControl::Accelerometer,
            ConfigAccelerometerControl::JoystickAxis => AccelerometerControl::JoystickAxis {
                x: self.accelerometer_x_axis,
                y: self.accelerometer_y_axis,
            },
        }
    }

    #[inline]
    #[must_use]
    pub fn gyro_control(&self) -> GyroControl {
        match self.gyro_control {
            ConfigGyroControl::Gyroscope => GyroControl::Gyroscope,
            ConfigGyroControl::JoystickAxis => GyroControl::JoystickAxis(self.gyro_axis),
        }
    }
}
