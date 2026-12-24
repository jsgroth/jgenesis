mod finitefloat;

pub use finitefloat::{FiniteF32, FiniteF64};

use crate::input::Player;
use bincode::{Decode, Encode};
use jgenesis_proc_macros::{EnumAll, EnumDisplay, EnumFromStr};
use std::borrow::Cow;
use std::error::Error;
use std::fmt::{Debug, Display, Formatter};
use std::hash::Hash;
use std::num::NonZeroU8;
use std::time::Duration;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable, Encode, Decode)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const BLACK: Self = Self::rgb(0, 0, 0);

    pub const TRANSPARENT: Self = Self::rgba(0, 0, 0, 0);

    #[must_use]
    #[inline]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    #[must_use]
    #[inline]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
}

impl Default for Color {
    #[inline]
    fn default() -> Self {
        Self::BLACK
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameSize {
    pub width: u32,
    pub height: u32,
}

impl FrameSize {
    #[allow(clippy::len_without_is_empty)]
    #[must_use]
    pub fn len(self) -> u32 {
        self.width * self.height
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DisplayArea {
    pub width: u32,
    pub height: u32,
    pub x: u32,
    pub y: u32,
    pub pixel_density: f32,
}

#[derive(Debug, Clone, Copy)]
pub enum Rotation {
    None,
    Clockwise,
    OneEighty,
    Counterclockwise,
}

#[derive(Debug, Clone, Copy)]
pub struct DisplayInfo {
    pub frame_size: FrameSize,
    pub display_area: DisplayArea,
    pub pixel_aspect_ratio: Option<FiniteF64>,
    pub frame_timing: FrameTiming,
    pub rotation: Rotation,
}

#[derive(Debug, Clone, Copy)]
pub struct FrameTiming {
    /// Target frames per second when running normally; used for frame time sync and video capture metadata
    /// Must be a finite positive number
    pub average_fps: f64,
    /// If Some, frame time sync will use this instead of `average_fps` for this frame
    /// If None, renderer will assume frame time is 1/fps
    pub duration: Option<Duration>,
}

impl FrameTiming {
    #[inline]
    #[must_use]
    pub fn from_average_fps(average_fps: f64) -> Self {
        Self { average_fps, duration: None }
    }

    #[inline]
    #[must_use]
    pub fn duration(self) -> Duration {
        self.duration.unwrap_or(Duration::from_secs_f64(1.0 / self.average_fps))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Encode, Decode)]
pub enum ColorCorrection {
    #[default]
    None,
    GbcLcd {
        screen_gamma: FiniteF32,
    },
    GbaLcd {
        screen_gamma: FiniteF32,
    },
}

impl Display for ColorCorrection {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => write!(f, "None"),
            &Self::GbcLcd { screen_gamma } => {
                write!(f, "Game Boy Color LCD (gamma {:.1})", f32::from(screen_gamma))
            }
            &Self::GbaLcd { screen_gamma } => {
                write!(f, "Game Boy Advance LCD (gamma {:.1})", f32::from(screen_gamma))
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SamplesPerColorCycle {
    Twelve,  // ~42.95 MHz sample rate (NES, SNES)
    Fifteen, // ~53.69 MHz sample rate (SMS, Genesis)
}

impl From<SamplesPerColorCycle> for u32 {
    fn from(value: SamplesPerColorCycle) -> Self {
        match value {
            SamplesPerColorCycle::Twelve => 12,
            SamplesPerColorCycle::Fifteen => 15,
        }
    }
}

impl From<SamplesPerColorCycle> for u64 {
    fn from(value: SamplesPerColorCycle) -> Self {
        u32::from(value).into()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CompositeParams {
    // How many times to repeat each frame buffer pixel
    pub upscale_factor: u32,
    pub samples_per_color_cycle: SamplesPerColorCycle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NtscPerFrameParams {
    pub frame_phase_offset: u64,
    pub per_line_phase_offset: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SegaCdLedState {
    /// Whether the green LED is lit
    pub green: bool,
    /// Whether the red LED is lit
    pub red: bool,
}

/// Rendering options that are not required to be explicitly specified, unlike frame size
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RenderFrameOptions {
    /// Pixel aspect ratio, width/height
    /// If Some, the renderer will display and center the frame in the largest possible area that
    /// maintains the specified aspect ratio
    /// If None, the renderer will stretch the frame to fill the entire display area
    pub pixel_aspect_ratio: Option<FiniteF64>,
    /// What color correction to apply to individual pixels, if any
    pub color_correction: ColorCorrection,
    /// Whether to blend each frame with the previous, to simulate LCD ghosting
    pub frame_blending: bool,
    /// Parameters required by the NTSC composite shader for console timing information
    pub composite_params: Option<CompositeParams>,
    /// If true, the NTSC shader will assume that the frame buffer contains 9-bit NES NTSC pixels
    /// (6-bit color in R, 3-bit emphasis in G) rather than RGB888 colors
    pub emulate_nes_ntsc_output: bool,
    /// How the NTSC shader should shift color carrier phase per frame and per line, if desired
    pub ntsc_per_frame_params: Option<NtscPerFrameParams>,
    /// State of the Sega CD's front-panel LEDs, if a Sega CD is present
    pub sega_cd_led_state: Option<SegaCdLedState>,
}

/// [`RenderFrameOptions`] excluding per-frame parameters
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct RenderFrameOptionsHashable {
    pub pixel_aspect_ratio: Option<FiniteF64>,
    pub color_correction: ColorCorrection,
    pub frame_blending: bool,
    pub composite_params: Option<CompositeParams>,
    pub emulate_nes_ntsc_output: bool,
}

impl RenderFrameOptions {
    #[must_use]
    pub fn pixel_aspect_ratio(pixel_aspect_ratio: Option<FiniteF64>) -> Self {
        Self { pixel_aspect_ratio, ..Self::default() }
    }

    #[must_use]
    pub fn to_hashable(self) -> RenderFrameOptionsHashable {
        RenderFrameOptionsHashable {
            pixel_aspect_ratio: self.pixel_aspect_ratio,
            color_correction: self.color_correction,
            frame_blending: self.frame_blending,
            composite_params: self.composite_params,
            emulate_nes_ntsc_output: self.emulate_nes_ntsc_output,
        }
    }
}

pub trait Renderer {
    type Err: Debug + Display + Send + Sync + 'static;

    /// Render a frame.
    ///
    /// The frame buffer may be larger than the specified frame size, but the len must be at least
    /// (`frame_width` * `frame_height`). Colors past the first (`frame_width` * `frame_height`)
    /// will be ignored.
    ///
    /// `target_fps` must be a finite positive value.
    ///
    /// If pixel aspect ratio is None, the frame will be stretched to fill the window. If it is
    /// Some, the frame will be rendered in the largest possible area that maintains the specified
    /// pixel aspect ratio.
    ///
    /// # Errors
    ///
    /// This method will return an error if it is unable to render the frame.
    fn render_frame(
        &mut self,
        frame_buffer: &[Color],
        frame_size: FrameSize,
        frame_timing: FrameTiming,
        options: RenderFrameOptions,
    ) -> Result<(), Self::Err>;
}

pub trait AudioOutput {
    type Err: Debug + Display + Send + Sync + 'static;

    /// Push a stereo audio sample.
    ///
    /// # Errors
    ///
    /// This method will return an error if it is unable to push the sample to the audio device.
    fn push_sample(&mut self, sample_l: f64, sample_r: f64) -> Result<(), Self::Err>;
}

pub trait SaveWriter {
    type Err: Debug + Display + Send + Sync + 'static;

    /// Read an array of bytes using the given extension.
    ///
    /// # Errors
    ///
    /// Will propagate any errors encountered while reading the file.
    fn load_bytes(&mut self, extension: &str) -> Result<Vec<u8>, Self::Err>;

    /// Write a slice of bytes using the given extension.
    ///
    /// # Errors
    ///
    /// Will propagate any errors encountered while writing the file.
    fn persist_bytes(&mut self, extension: &str, bytes: &[u8]) -> Result<(), Self::Err>;

    /// Load a serialized value using the given extension.
    ///
    /// For loading raw bytes, use `load_bytes` instead which does not assume that the length is serialized.
    ///
    /// # Errors
    ///
    /// Will propagate any errors encountered while reading the file or deserializing the data.
    fn load_serialized<D: Decode<()>>(&mut self, extension: &str) -> Result<D, Self::Err>;

    /// Write a serialized value using the given extension.
    ///
    /// For writing raw bytes, use `persist_bytes` instead which does not serialize the slice length.
    ///
    /// # Errors
    ///
    /// Will propagate any errors encountered while writing the file or serializing the data.
    fn persist_serialized<E: Encode>(&mut self, extension: &str, data: E) -> Result<(), Self::Err>;
}

pub trait PartialClone {
    /// Create a partial clone of `self`, which clones all emulation state but may not clone
    /// read-only fields such as ROMs and frame buffers.
    #[must_use]
    fn partial_clone(&self) -> Self;
}

impl<T: PartialClone> PartialClone for Option<T> {
    fn partial_clone(&self) -> Self {
        self.as_ref().map(T::partial_clone)
    }
}

pub use jgenesis_proc_macros::PartialClone;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Encode, Decode, EnumDisplay, EnumFromStr, EnumAll,
)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "clap", derive(jgenesis_proc_macros::CustomValueEnum))]
pub enum TimingMode {
    #[default]
    Ntsc,
    Pal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickEffect {
    None,
    FrameRendered,
}

pub type TickResult<Err> = Result<TickEffect, Err>;

#[derive(Debug, Clone)]
pub struct Modal {
    pub id: Option<Cow<'static, str>>,
    pub text: String,
}

pub trait MappableInputs<Button> {
    fn set_field(&mut self, button: Button, player: Player, pressed: bool);

    // Value is always non-negative (0-32767)
    #[allow(unused_variables)]
    fn set_analog(&mut self, button: Button, player: Player, value: i16) {}

    #[allow(unused_variables)]
    fn handle_mouse_motion(
        &mut self,
        position: (f32, f32),
        delta: (f32, f32),
        display_info: DisplayInfo,
    ) {
    }

    fn handle_mouse_leave(&mut self) {}

    // Should return true when emulating a peripheral that needs relative mouse mode, e.g. an
    // emulated mouse
    fn needs_relative_mouse_mode(&self) -> bool {
        false
    }

    // Acceleration values follow SDL's scheme, in m/s² units
    // From - to +:
    //   X axis is left to right
    //   Y axis is farther to closer (matches SDL Z axis)
    #[allow(unused_variables)]
    fn handle_accelerometer_update(&mut self, acceleration: [f32; 2]) {}

    #[allow(unused_variables)]
    fn handle_gyroscope_update(&mut self, rotation: f32) {}

    #[allow(unused_variables)]
    fn modal_for_input(&self, button: Button, player: Player, pressed: bool) -> Option<Modal> {
        None
    }
}

pub trait InputPoller<Inputs> {
    fn poll(&mut self) -> &Inputs;

    /// Set rumble intensity, from `0x0000` (off) to `0xFFFF` (maximum).
    ///
    /// Backends should call this at least once per frame while rumble is active. They do not have
    /// to call this again after rumble stops.
    ///
    /// When this is called with a non-zero value, the frontend should make the rumble stay active
    /// for a single frame or slightly longer.
    fn set_rumble(&mut self, intensity: u16);
}

pub struct ConstantInputPoller<'a, Inputs>(pub &'a Inputs);

impl<Inputs> InputPoller<Inputs> for ConstantInputPoller<'_, Inputs> {
    fn poll(&mut self) -> &Inputs {
        self.0
    }

    fn set_rumble(&mut self, _intensity: u16) {}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSize {
    pub width: u32,
    pub height: u32,
}

impl WindowSize {
    #[must_use]
    pub fn clamp_dimensions(self, max_dimension: u32) -> Self {
        Self {
            width: self.width.clamp(1, max_dimension),
            height: self.height.clamp(1, max_dimension),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SuggestedWindowSize {
    pub width: f64,
    pub height: f64,
    // If true, aspect ratio is currently set to None/stretched, and width/height are based on a fallback aspect ratio
    pub fallback_aspect_ratio: bool,
}

impl SuggestedWindowSize {
    #[must_use]
    pub fn to_window_size(self, size: NonZeroU8) -> WindowSize {
        let scale: f64 = size.get().into();

        WindowSize {
            width: (self.width * scale).ceil() as u32,
            height: (self.height * scale).ceil() as u32,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GamepadFeatures {
    pub accelerometer: bool,
    pub gyroscope: bool,
}

impl GamepadFeatures {
    pub const NONE: Self = Self { accelerometer: false, gyroscope: false };
}

pub trait EmulatorConfigTrait: Clone + Send + Sync + 'static {
    #[must_use]
    fn with_overclocking_disabled(&self) -> Self {
        self.clone()
    }
}

pub trait EmulatorTrait: 'static {
    type Button: Debug + Copy + Eq + Hash;
    type Inputs: Clone + Eq + Default + MappableInputs<Self::Button> + Send + Sync + 'static;
    type Config: EmulatorConfigTrait;
    type SaveState: Encode + Decode<()> + Send + Sync + 'static;

    type Err<RErr: Debug + Display + Send + Sync + 'static, AErr: Debug + Display + Send + Sync + 'static, SErr: Debug + Display + Send + Sync + 'static>: Error + Send + Sync + 'static;

    /// Tick the emulator for a small amount of time, e.g. a single CPU instruction.
    ///
    /// # Errors
    ///
    /// This method should propagate any errors encountered while rendering frames, pushing audio
    /// samples, or persisting save files.
    #[allow(clippy::type_complexity)]
    fn tick<R, A, I, S>(
        &mut self,
        renderer: &mut R,
        audio_output: &mut A,
        input_poller: &mut I,
        save_writer: &mut S,
    ) -> TickResult<Self::Err<R::Err, A::Err, S::Err>>
    where
        R: Renderer,
        A: AudioOutput,
        I: InputPoller<Self::Inputs>,
        S: SaveWriter;

    /// Forcibly render the current frame buffer.
    ///
    /// # Errors
    ///
    /// This method can propagate any error returned by the renderer.
    fn force_render<R>(&mut self, renderer: &mut R) -> Result<(), R::Err>
    where
        R: Renderer;

    fn reload_config(&mut self, config: &Self::Config);

    fn soft_reset(&mut self);

    fn hard_reset<S: SaveWriter>(&mut self, save_writer: &mut S);

    fn load_state(&mut self, state: Self::SaveState);

    fn to_save_state(&self) -> Self::SaveState;

    #[must_use]
    fn save_state_version() -> &'static str {
        "0.15.0-0"
    }

    fn update_audio_output_frequency(&mut self, output_frequency: u64);

    fn startup_modals(&self) -> Vec<Modal> {
        vec![]
    }

    // Suggested window size at 1x scale, based on current frame size and aspect ratio
    fn suggested_window_size(&self) -> SuggestedWindowSize;

    fn needed_gamepad_features(&self) -> GamepadFeatures {
        GamepadFeatures::NONE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashable_render_frame_options_ignores_sega_cd_led_state() {
        let options = RenderFrameOptions::default();
        let options_with_leds = RenderFrameOptions {
            sega_cd_led_state: Some(SegaCdLedState { green: true, red: false }),
            ..RenderFrameOptions::default()
        };

        assert_eq!(options.to_hashable(), options_with_leds.to_hashable());
    }
}
