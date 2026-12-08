use crate::app::HelpText;

pub const TURBO_INTERVAL: HelpText = HelpText {
    heading: "Turbo Frame Interval",
    text: &[
        "The interval in frames at which to toggle emulated button presses while a turbo input is held down.",
        "Setting this to 1 makes inputs toggle after every frame.",
    ],
};

pub const AXIS_DEADZONE: HelpText = HelpText {
    heading: "Gamepad Axis Deadzone",
    text: &[
        "Threshold for recognizing inputs from gamepad joystick axes, on a scale from 0 to 32767. Axis readings below this threshold will be ignored and not counted as button presses.",
        "This setting has no effect on axes mapped to emulated analog inputs, such as the XE-1 AP's stick and slider.",
    ],
};

pub const RUMBLE: HelpText = HelpText {
    heading: "Rumble Enabled",
    text: &[
        "Whether to enable gamepad rumble in GBC and GBA games that have a rumble motor in the cartridge.",
    ],
};

pub const ACCELEROMETER_CONTROL: HelpText = HelpText {
    heading: "Accelerometer Control",
    text: &[
        "How to control emulated accelerometers, used in some GBC and GBA games as tilt sensors.",
        "Inverting the axes emulates having the cartridge plugged into a bottom cartridge slot, as with a GBA SP or DS.",
    ],
};

pub const GYRO_CONTROL: HelpText = HelpText {
    heading: "Gyroscope Control",
    text: &["How to control emulated gyroscopes, used in some GBA games as rotation sensors."],
};

pub const OPPOSING_JOYPAD_DIRECTIONS: HelpText = HelpText {
    heading: "Allow Opposing Gamepad Directions",
    text: &["Whether to allow games to see Left+Right or Up+Down inputs pressed simultaneously."],
};

pub const NES_OPPOSING_JOYPAD_DIRECTIONS: HelpText = HelpText {
    heading: "Opposing Directional Inputs",
    text: &[
        "Whether to allow simultaneous opposing directional inputs (left+right, up+down).",
        "Much moreso than on other consoles, some NES games exhibit severe glitches if the game reads opposing directional inputs pressed simultaneously. Unchecking this option makes it impossible for the game to see that happen.",
    ],
};

pub const PCE_SIMULTANEOUS_RUN_SELECT: HelpText = HelpText {
    heading: "Allow Simultaneous Run+Select",
    text: &[
        "Whether to allow games to see Run+Select pressed simultaneously.",
        "Many games perform a soft reset when Run+Select are both pressed, which can be easy to trigger accidentally.",
    ],
};
