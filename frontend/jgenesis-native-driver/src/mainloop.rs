mod audio;
mod capture;
mod create;
mod gb;
mod gba;
mod genesis;
mod input;
mod nes;
mod pce;
mod render;
mod rewind;
mod runner;
mod save;
mod smsgg;
mod snes;
mod state;
mod window;

pub use audio::AudioError;
pub use capture::{AudioCaptureFormat, CaptureType, VideoCaptureCodec, VideoCaptureCodecType};
pub use create::SdlSubsystems;
pub use gb::NativeGameBoyEmulator;
pub use gba::NativeGbaEmulator;
pub use genesis::NativeGenesisEmulator;
pub use nes::NativeNesEmulator;
pub use pce::NativePcEngineEmulator;
pub use save::SaveWriteError;
pub use smsgg::NativeSmsGgEmulator;
pub use snes::NativeSnesEmulator;
pub use state::{SAVE_STATE_SLOTS, SaveStateMetadata};

use crate::archive::ArchiveError;
use crate::config::CommonConfig;
use crate::fpstracker::FpsTracker;
use crate::input::{InputEvent, InputMapper, Joysticks};
use crate::mainloop::audio::{SdlAudioOutput, SdlAudioOutputHandle};
use crate::mainloop::capture::{CaptureError, CaptureThreadHandle, StartCapture};
use crate::mainloop::create::WindowTitle;
use crate::mainloop::input::ThreadedInputPoller;
use crate::mainloop::render::{RecvFrameError, RenderDoneRunnerGuard, ThreadedRenderer};
use crate::mainloop::runner::{
    ChangeDiscFn, RemoveDiscFn, RunnerCommand, RunnerCommandResponse, RunnerSpawnArgs,
    RunnerThreadHandle,
};
use crate::mainloop::save::FsSaveWriter;
use crate::mainloop::window::{AtomicWindowSize, CreateWindowArgs, RendererExt};
use bincode::error::{DecodeError, EncodeError};
use cdrom::CdRomError;
use egui_sdl3_wgpu::FrameRunEffect;
use gb_core::api::GameBoyLoadError;
use gba_core::api::GbaLoadError;
use genesis_config::GenesisRegion;
use jgenesis_common::frontend::{
    EmulatorConfigTrait, EmulatorTrait, FrameSize, GamepadFeatures, MappableInputs, WindowSize,
};
use jgenesis_debugger_frontend::{DebugFn, DebuggerWindow};
use jgenesis_native_config::EguiTheme;
use jgenesis_native_config::common::HideMouseCursor;
use jgenesis_native_config::input::mappings::ButtonMappingVec;
use jgenesis_native_config::input::{CompactHotkey, Hotkey};
use jgenesis_renderer::renderer::{
    CaptureAbortReason, ReadCapturedFrameError, RendererError, WgpuRenderer,
};
use nes_core::api::NesInitializationError;
use sdl3::event::{Event, WindowEvent};
use sdl3::mouse::MouseUtil;
use sdl3::video::{Window, WindowBuildError};
use sdl3::{EventPump, IntegerOrSdlError, VideoSubsystem};
use segacd_core::api::SegaCdLoadError;
use snes_core::api::SnesLoadError;
use std::cell::RefCell;
use std::error::Error;
use std::ffi::NulError;
use std::fmt::Debug;
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;
use thiserror::Error;

const MODAL_DURATION: Duration = Duration::from_secs(3);

type NativeDebugFn<Emulator> = DebugFn<
    Emulator,
    ThreadedRenderer,
    SdlAudioOutput,
    ThreadedInputPoller<<Emulator as EmulatorTrait>::Inputs>,
    FsSaveWriter,
>;

struct HotkeyState<Emulator: EmulatorTrait> {
    hide_mouse_cursor: HideMouseCursor,
    mouse_over_emulator_window: bool,
    save_state_slot: usize,
    paused: bool,
    fast_forwarding: bool,
    turbo_frame_counter: u32,
    rewinding: bool,
    overclocking_enabled: bool,
    debugger_window: Option<DebuggerWindow>,
    egui_theme: EguiTheme,
    debug_fn: NativeDebugFn<Emulator>,
}

impl<Emulator: EmulatorTrait> HotkeyState<Emulator> {
    fn new(common_config: &CommonConfig, debug_fn: NativeDebugFn<Emulator>) -> Self {
        Self {
            hide_mouse_cursor: common_config.hide_mouse_cursor,
            mouse_over_emulator_window: common_config.launch_in_fullscreen,
            save_state_slot: 0,
            paused: false,
            fast_forwarding: false,
            rewinding: false,
            turbo_frame_counter: 0,
            overclocking_enabled: true,
            debugger_window: None,
            egui_theme: common_config.egui_theme,
            debug_fn,
        }
    }

    fn is_debugger_window_id(&self, window_id: u32) -> bool {
        self.debugger_window.as_ref().is_some_and(|debugger| window_id == debugger.window_id())
    }
}

#[derive(Debug, Clone, Copy)]
struct WindowState {
    gui_focused: bool,
    emulator_focused: bool,
    debugger_focused: bool,
}

impl WindowState {
    fn new() -> Self {
        Self {
            gui_focused: false,
            emulator_focused: true, // Assume emulator window has focus at launch
            debugger_focused: false,
        }
    }

    fn any_focused(self) -> bool {
        self.gui_focused || self.emulator_focused || self.debugger_focused
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeTickEffect {
    PowerOff,
    Exit,
}

pub struct NativeEmulator<Emulator: EmulatorTrait> {
    runner: RunnerThreadHandle<Emulator>,
    // Config sent from the frontend
    raw_config: Emulator::Config,
    // Config with overclocking maybe forcibly disabled due to hotkey state
    config: Emulator::Config,
    common_config: CommonConfig,
    renderer: WgpuRenderer<Window>,
    window_size: Arc<AtomicWindowSize>,
    last_auto_resize: WindowSize,
    audio_output_handle: SdlAudioOutputHandle,
    input_mapper: InputMapper<Emulator::Button>,
    inputs: Emulator::Inputs,
    hotkey_state: HotkeyState<Emulator>,
    window_state: WindowState,
    fps_tracker: FpsTracker,
    pending_capture_start: Option<(CaptureType, AudioCaptureFormat, PathBuf)>,
    capture_thread: Option<CaptureThreadHandle>,
    video: Rc<RefCell<VideoSubsystem>>,
    event_pump: Rc<RefCell<EventPump>>,
    mouse_util: Rc<RefCell<MouseUtil>>,
}

impl<Emulator: EmulatorTrait> NativeEmulator<Emulator> {
    fn reload_common_config(&mut self, config: &CommonConfig) -> Result<(), AudioError> {
        let borderless_changed = config.borderless_window != self.common_config.borderless_window;
        let forced_window_size_changed =
            config.forced_window_size != self.common_config.forced_window_size;
        let window_size_unforced =
            config.forced_window_size.is_none() && self.common_config.forced_window_size.is_some();
        self.common_config = config.clone();

        self.renderer.reload_config(config.renderer_config);
        if borderless_changed {
            self.renderer.update_borderless(config.borderless_window, &self.window_size);
        }

        if forced_window_size_changed && let Some(size) = config.forced_window_size {
            let scaled_size = window::scale_size(size, &self.renderer);

            // Force auto-resize to run if window size is later unforced
            self.last_auto_resize = scaled_size;

            if let Err(err) = self.renderer.set_window_size(scaled_size) {
                log::error!("Error changing window size: {err}");
            }
        } else if window_size_unforced {
            self.handle_auto_resize();
        }

        self.audio_output_handle.reload_config(config)?;

        if let Some(capture_thread) = &self.capture_thread
            && let Err(err) =
                capture_thread.check_audio_sample_rate(config.audio_output_frequency as u32)
        {
            log::error!("Error in capture thread: {err}");
            self.renderer.add_modal(
                "Audio capture terminated due to sample rate change".into(),
                MODAL_DURATION,
            );
            self.end_capture();
        }

        self.hotkey_state.hide_mouse_cursor = config.hide_mouse_cursor;

        // Reset speed multiplier in case the fast forward hotkey changed
        self.renderer.set_speed_multiplier(1);

        self.update_show_cursor();

        self.hotkey_state.egui_theme = config.egui_theme;
        if let Some(debugger) = &mut self.hotkey_state.debugger_window {
            debugger.update_egui_theme(config.egui_theme);
        }

        Ok(())
    }

    pub fn focus(&mut self) {
        self.renderer.focus();
    }

    pub fn joysticks(&self) -> Rc<RefCell<Joysticks>> {
        self.input_mapper.joysticks()
    }

    pub fn event_pump(&self) -> Rc<RefCell<EventPump>> {
        Rc::clone(&self.event_pump)
    }
}

#[derive(Debug, Error)]
pub enum NativeEmulatorError {
    #[error("{0}")]
    Render(#[from] RendererError),
    #[error("{0}")]
    Audio(#[from] AudioError),
    #[error("{0}")]
    SaveWrite(#[from] SaveWriteError),
    #[error("Error initializing SDL3: {0}")]
    SdlInit(sdl3::Error),
    #[error("Error initializing SDL3 video subsystem: {0}")]
    SdlVideoInit(sdl3::Error),
    #[error("Error initializing SDL3 audio subsystem: {0}")]
    SdlAudioInit(sdl3::Error),
    #[error("Error initializing SDL3 joystick subsystem: {0}")]
    SdlJoystickInit(sdl3::Error),
    #[error("Error initializing SDL3 gamepad subsystem: {0}")]
    SdlGamepadInit(sdl3::Error),
    #[error("Error initializing SDL3 event pump: {0}")]
    SdlEventPumpInit(sdl3::Error),
    #[error("Error creating SDL3 window: {0}")]
    SdlCreateWindow(#[from] WindowBuildError),
    #[error("Error changing window title to '{title}': {source}")]
    SdlSetWindowTitle {
        title: String,
        #[source]
        source: NulError,
    },
    #[error("Error toggling window fullscreen: {0}")]
    SdlSetFullscreen(sdl3::Error),
    #[error("Error opening joystick {device_id}: {source}")]
    SdlJoystickOpen {
        device_id: u32,
        #[source]
        source: IntegerOrSdlError,
    },
    #[error("Unable to determine file name for path: '{0}'")]
    ParseFileName(String),
    #[error("Unable to determine file extension for path: '{0}'")]
    ParseFileExtension(String),
    #[error("Failed to create save directory at '{path}': {source}")]
    CreateSaveDir {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("Failed to read ROM file at '{path}': {source}")]
    RomRead {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("{0}")]
    Archive(#[from] ArchiveError),
    #[error("No SMS BIOS provided")]
    SmsNoBios,
    #[error("No Game Gear BIOS provided")]
    GgNoBios,
    #[error("Error opening BIOS file at '{path}': {source}")]
    SmsGgBiosRead {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{0} BIOS is required for Sega CD emulation")]
    SegaCdNoBios(GenesisRegion),
    #[error("Error opening BIOS file at '{path}': {source}")]
    SegaCdBiosRead {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{0}")]
    CdRomRead(#[from] CdRomError),
    #[error("{0}")]
    SegaCdDisc(#[from] SegaCdLoadError),
    #[error("{0}")]
    NesLoad(#[from] NesInitializationError),
    #[error("{0}")]
    SnesLoad(#[from] SnesLoadError),
    #[error("No Game Boy boot ROM provided")]
    GbNoDmgBootRom,
    #[error("No Game Boy Color boot ROM provided")]
    GbNoCgbBootRom,
    #[error("Failed to load boot ROM: {0}")]
    GbBootRomLoad(io::Error),
    #[error("{0}")]
    GameBoyLoad(#[from] GameBoyLoadError),
    #[error("No Game Boy Advance BIOS provided")]
    GbaNoBios,
    #[error("Failed to load GBA BIOS: {0}")]
    GbaBiosLoad(io::Error),
    #[error("Failed to initialize GBA emulator: {0}")]
    GbaLoad(#[from] GbaLoadError),
    #[error("PC Engine CD-ROM BIOS is required for PCE CD emulation")]
    PceCdNoBios,
    #[error("Error reading PCE CD BIOS from '{path}': {source}")]
    PceCdBiosRead {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("I/O error opening save state file '{path}': {source}")]
    StateFileOpen {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("Error saving state: {0}")]
    SaveState(#[from] EncodeError),
    #[error("Error saving state: {0}")]
    SaveStateIo(io::Error),
    #[error("Error loading state: {0}")]
    LoadState(#[from] DecodeError),
    #[error("Error loading state: {0}")]
    LoadStateIo(io::Error),
    #[error("Save state begins with invalid prefix")]
    LoadStatePrefixMismatch,
    #[error("Save state version mismatch; expected '{expected}', got '{actual}'")]
    LoadStateVersionMismatch { expected: String, actual: String },
    #[error("Lost connection to runner thread")]
    LostRunnerConnection,
    #[error("Error changing/removing disc: {0}")]
    ChangeDisc(#[source] Box<dyn Error + Send + Sync + 'static>),
    #[error("Error in emulation core: {0}")]
    Emulator(#[source] Box<dyn Error + Send + Sync + 'static>),
}

pub type NativeEmulatorResult<T> = Result<T, NativeEmulatorError>;

trait IntoControlFlow {
    type T;
    type E;

    fn into_control_flow<B>(self) -> ControlFlow<Result<B, Self::E>, Self::T>;
}

impl<T, E> IntoControlFlow for Result<T, E> {
    type T = T;
    type E = E;

    fn into_control_flow<B>(self) -> ControlFlow<Result<B, Self::E>, Self::T> {
        match self {
            Ok(value) => ControlFlow::Continue(value),
            Err(err) => ControlFlow::Break(Err(err)),
        }
    }
}

pub struct CreatedEmulator<Emulator: EmulatorTrait> {
    pub emulator: Emulator,
    pub window_title: String,
}

pub(crate) type CreateEmulatorFn<Emulator> = dyn FnOnce(&mut FsSaveWriter) -> Result<CreatedEmulator<Emulator>, NativeEmulatorError>
    + Send
    + Sync
    + 'static;

pub(crate) struct NativeEmulatorArgs<'input, 'turbo, Emulator: EmulatorTrait> {
    pub create_emulator_fn: Box<CreateEmulatorFn<Emulator>>,
    pub change_disc_fn: ChangeDiscFn<Emulator>,
    pub remove_disc_fn: RemoveDiscFn<Emulator>,
    pub emulator_config: Emulator::Config,
    pub common_config: CommonConfig,
    pub rom_extension: String,
    pub save_path: PathBuf,
    pub save_state_path: PathBuf,
    pub button_mappings: ButtonMappingVec<'input, Emulator::Button>,
    pub turbo_mappings: ButtonMappingVec<'turbo, Emulator::Button>,
    pub initial_inputs: Emulator::Inputs,
    pub debug_fn: NativeDebugFn<Emulator>,
}

impl<'input, 'turbo, Emulator> NativeEmulatorArgs<'input, 'turbo, Emulator>
where
    Emulator: EmulatorTrait,
{
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        create_emulator_fn: Box<CreateEmulatorFn<Emulator>>,
        emulator_config: Emulator::Config,
        common_config: CommonConfig,
        rom_extension: String,
        save_path: PathBuf,
        save_state_path: PathBuf,
        button_mappings: ButtonMappingVec<'input, Emulator::Button>,
    ) -> Self {
        NativeEmulatorArgs {
            create_emulator_fn,
            change_disc_fn: |_emulator, _path, _config| Ok(None),
            remove_disc_fn: |_emulator| None,
            emulator_config,
            common_config,
            rom_extension,
            save_path,
            save_state_path,
            button_mappings,
            turbo_mappings: vec![],
            initial_inputs: Emulator::Inputs::default(),
            debug_fn: jgenesis_debugger_frontend::null_debug_fn,
        }
    }

    pub fn with_turbo_mappings(
        mut self,
        turbo_mappings: ButtonMappingVec<'turbo, Emulator::Button>,
    ) -> Self {
        self.turbo_mappings = turbo_mappings;
        self
    }

    pub fn with_initial_inputs(mut self, inputs: Emulator::Inputs) -> Self {
        self.initial_inputs = inputs;
        self
    }

    pub fn with_debug_fn(mut self, debug_fn: NativeDebugFn<Emulator>) -> Self {
        self.debug_fn = debug_fn;
        self
    }

    pub fn with_disc_change_fns(
        mut self,
        change_disc_fn: ChangeDiscFn<Emulator>,
        remove_disc_fn: RemoveDiscFn<Emulator>,
    ) -> Self {
        self.change_disc_fn = change_disc_fn;
        self.remove_disc_fn = remove_disc_fn;
        self
    }
}

impl<Emulator> NativeEmulator<Emulator>
where
    Emulator: EmulatorTrait,
{
    fn new(
        sdl: SdlSubsystems,
        NativeEmulatorArgs {
            create_emulator_fn,
            change_disc_fn,
            remove_disc_fn,
            emulator_config,
            common_config,
            rom_extension,
            save_path,
            save_state_path,
            button_mappings,
            turbo_mappings,
            initial_inputs,
            debug_fn,
        }: NativeEmulatorArgs<'_, '_, Emulator>,
    ) -> NativeEmulatorResult<Self> {
        let (audio_output, mut audio_output_handle) =
            SdlAudioOutput::create_and_init(sdl.audio, &common_config)?;

        let input_mapper = InputMapper::new(
            Rc::clone(&sdl.joysticks),
            &common_config,
            &button_mappings,
            &turbo_mappings,
        );

        let hotkey_state = HotkeyState::new(&common_config, debug_fn);

        let save_writer = FsSaveWriter::new(save_path);

        let runner = runner::spawn(RunnerSpawnArgs {
            create_emulator_fn,
            change_disc_fn,
            remove_disc_fn,
            common_config: common_config.clone(),
            emulator_config: emulator_config.clone(),
            rom_extension: rom_extension.clone(),
            save_state_path,
            initial_inputs: initial_inputs.clone(),
            audio_output_handle: &mut audio_output_handle,
            audio_output,
            save_writer,
        })?;

        let GamepadFeatures { accelerometer: needs_accelerometer, gyroscope: needs_gyroscope } =
            runner.needed_gamepad_features();

        if let Err(err) = sdl.joysticks.borrow_mut().set_accelerometer_enabled(needs_accelerometer)
        {
            log::error!("Error setting accelerometer enabled to {needs_accelerometer}: {err}");
        }

        if let Err(err) = sdl.joysticks.borrow_mut().set_gyro_enabled(needs_gyroscope) {
            log::error!("Error setting gyro enabled to {needs_gyroscope}: {err}");
        }

        let mut initial_window_size =
            common_config.forced_window_size.unwrap_or(runner.default_window_size());

        if let Some(max_dimension) = pollster::block_on(
            jgenesis_renderer::try_get_max_texture_dimension_2d(common_config.renderer_config),
        ) {
            initial_window_size = initial_window_size.clamp_dimensions(max_dimension);
        }

        let (window, atomic_window_size) = window::create(
            &sdl.video.borrow(),
            CreateWindowArgs {
                title: runner.initial_window_title(),
                width: initial_window_size.width,
                height: initial_window_size.height,
                fullscreen: common_config.launch_in_fullscreen,
                borderless: common_config.borderless_window,
            },
        )?;

        let window_size = window::size(&window);
        let renderer = pollster::block_on(WgpuRenderer::new(
            window,
            window_size,
            common_config.renderer_config,
        ))?;

        let mut emulator = Self {
            runner,
            raw_config: emulator_config.clone(),
            config: emulator_config,
            common_config: common_config.clone(),
            renderer,
            window_size: atomic_window_size,
            last_auto_resize: WindowSize { width: window_size.width, height: window_size.height },
            audio_output_handle,
            input_mapper,
            inputs: initial_inputs,
            hotkey_state,
            window_state: WindowState::new(),
            fps_tracker: FpsTracker::new(),
            pending_capture_start: None,
            capture_thread: None,
            video: sdl.video,
            event_pump: sdl.event_pump,
            mouse_util: sdl.mouse_util,
        };

        for modal in emulator.runner.startup_modals() {
            let modal = modal.clone();
            emulator.renderer.add_or_update_modal(modal.id, modal.text, MODAL_DURATION);
        }

        if common_config.load_recent_state_at_launch {
            emulator.try_load_most_recent_state();
        }

        // Make a best effort to focus the newly-created emulator window
        emulator.renderer.focus();

        Ok(emulator)
    }

    /// Run the emulator for some amount of time.
    ///
    /// # Errors
    ///
    /// This method will propagate any errors encountered when rendering frames, pushing audio
    /// samples, or writing save files.
    #[inline(never)] // Bloats compile times and binary size
    pub fn run(
        &mut self,
        sdl_event_handler: &mut dyn FnMut(&Event),
    ) -> ControlFlow<NativeEmulatorResult<NativeTickEffect>> {
        self.runner.try_recv_error().into_control_flow()?;

        let paused = self.hotkey_state.paused
            || self
                .common_config
                .pause_emulator
                .should_pause(self.window_state.emulator_focused, self.window_state.any_focused());

        self.runner.set_paused(paused);

        self.consume_captured_video_frame();

        {
            let _runner_guard: Option<RenderDoneRunnerGuard> = self.try_recv_frame()?;

            let rumble_intensity = self.runner.take_rumble_intensity();
            if rumble_intensity != 0 {
                self.input_mapper.set_rumble(rumble_intensity, Duration::from_millis(30));
            }

            self.drain_sdl_events(sdl_event_handler)?;

            self.process_input_events()?;

            // Now let runner thread resume (if a frame was received), after ensuring inputs are up-to-date
        }

        while let Some(response) = self.runner.try_recv_command_response() {
            self.handle_runner_cmd_response(response);
        }

        if let Some(capture_thread) = &self.capture_thread
            && let Err(err) = capture_thread.check_status()
        {
            log::error!("Error in capture thread: {err}");

            let modal_text = match err {
                CaptureError::Io(_) | CaptureError::ThreadDisconnected => {
                    "Capture failed due to I/O error"
                }
                CaptureError::AviFileTooLarge => "Aborting capture due to AVI file size",
                CaptureError::WavFileTooLarge => "Aborting capture due to WAV file size",
                CaptureError::AudioSampleRateChanged { .. } => {
                    "Aborting capture due to audio sample rate change"
                }
            };
            self.renderer.add_modal(modal_text.into(), MODAL_DURATION);

            self.end_capture();
        }

        if let Some(debugger_window) = &mut self.hotkey_state.debugger_window {
            match debugger_window.update() {
                Ok(FrameRunEffect::None) => {}
                Ok(FrameRunEffect::Closed) => {
                    self.stop_debugger().into_control_flow()?;
                }
                Err(err) => {
                    log::error!("Error updating debugger window: {err}");
                }
            }
        }

        ControlFlow::Continue(())
    }

    fn try_recv_frame(
        &mut self,
    ) -> ControlFlow<NativeEmulatorResult<NativeTickEffect>, Option<RenderDoneRunnerGuard>> {
        if self.hotkey_state.rewinding {
            self.renderer.reset_interframe_state();
        }

        match self.runner.try_recv_frame(&mut self.renderer, Duration::from_millis(1)) {
            Ok(runner_guard) => {
                self.hotkey_state.turbo_frame_counter += 1;
                if self.hotkey_state.turbo_frame_counter
                    >= self.common_config.turbo_frame_interval.get()
                {
                    self.hotkey_state.turbo_frame_counter = 0;

                    self.input_mapper.toggle_turbo_states();
                    self.process_input_events()?;
                }

                if self.common_config.auto_resize_window {
                    self.handle_auto_resize();
                }

                self.start_capture_if_pending();
                self.fps_tracker.record_frame();

                ControlFlow::Continue(Some(runner_guard))
            }
            Err(RecvFrameError::Render(err)) => {
                ControlFlow::Break(Err(NativeEmulatorError::Render(err)))
            }
            Err(
                RecvFrameError::Recv(RecvTimeoutError::Disconnected)
                | RecvFrameError::LostConnection,
            ) => ControlFlow::Break(Err(NativeEmulatorError::LostRunnerConnection)),
            Err(RecvFrameError::Recv(RecvTimeoutError::Timeout)) => ControlFlow::Continue(None),
        }
    }

    fn drain_sdl_events(
        &mut self,
        sdl_event_handler: &mut dyn FnMut(&Event),
    ) -> ControlFlow<NativeEmulatorResult<NativeTickEffect>> {
        for event in Rc::clone(&self.event_pump).borrow_mut().poll_iter() {
            sdl_event_handler(&event);

            self.input_mapper.handle_event(
                &event,
                self.renderer.window_id(),
                self.renderer.current_display_info(),
            );

            if let Some(debugger_window) = &mut self.hotkey_state.debugger_window {
                debugger_window.handle_sdl_event(&event);
            }

            match event {
                Event::Quit { .. } => {
                    return ControlFlow::Break(Ok(NativeTickEffect::PowerOff));
                }
                Event::Window { win_event, window_id, .. } => {
                    self.handle_window_event(&win_event, window_id)?;
                }
                Event::MouseButtonDown { window_id, .. }
                    if window_id == self.renderer.window_id()
                        && self.inputs.needs_relative_mouse_mode()
                        && !self.hotkey_state.paused =>
                {
                    let mouse_util = self.mouse_util.borrow();
                    let window = self.renderer.window();

                    if !mouse_util.relative_mouse_mode(window) {
                        mouse_util.set_relative_mouse_mode(window, true);

                        self.renderer.add_or_update_modal(
                            Some("relative_mouse".into()),
                            "Mouse input enabled".into(),
                            MODAL_DURATION,
                        );
                    }
                }
                Event::MouseMotion { window_id, .. } => {
                    self.hotkey_state.mouse_over_emulator_window =
                        window_id == self.renderer.window_id();
                    self.update_show_cursor();
                }
                _ => {}
            }
        }

        ControlFlow::Continue(())
    }

    fn update_show_cursor(&self) {
        let mouse_util = self.mouse_util.borrow();

        if self.hotkey_state.mouse_over_emulator_window {
            mouse_util.show_cursor(
                !self.hotkey_state.hide_mouse_cursor.should_hide(self.renderer.is_fullscreen()),
            );
        } else {
            mouse_util.show_cursor(true);
        }
    }

    fn handle_auto_resize(&mut self) {
        if self.common_config.forced_window_size.is_some() {
            return;
        }

        let (current_window_width, current_window_height) = self.renderer.window().size_in_pixels();
        let current_size =
            WindowSize { width: current_window_width, height: current_window_height };

        let suggested_window_size = self.runner.suggested_window_size();
        let scaled_suggested_size = window::scale_size(suggested_window_size, &self.renderer);

        if scaled_suggested_size == self.last_auto_resize || scaled_suggested_size == current_size {
            return;
        }

        self.last_auto_resize = scaled_suggested_size;

        log::info!(
            "Changing window size from {current_window_width}x{current_window_height} to {}x{}",
            scaled_suggested_size.width,
            scaled_suggested_size.height
        );

        if let Err(err) = self.renderer.set_window_size(scaled_suggested_size) {
            log::error!("Error changing window size: {err}");
        }
    }

    fn stop_debugger(&mut self) -> NativeEmulatorResult<()> {
        self.hotkey_state.debugger_window = None;
        self.window_state.debugger_focused = false;
        self.runner.send_command(RunnerCommand::StopDebugger)
    }

    #[allow(clippy::missing_errors_doc)]
    pub fn handle_window_event(
        &mut self,
        win_event: &WindowEvent,
        window_id: u32,
    ) -> ControlFlow<NativeEmulatorResult<NativeTickEffect>> {
        match win_event {
            WindowEvent::CloseRequested => {
                if window_id == self.renderer.window_id() {
                    return ControlFlow::Break(Ok(NativeTickEffect::PowerOff));
                }

                if self.hotkey_state.is_debugger_window_id(window_id) {
                    self.stop_debugger().into_control_flow()?;
                }
            }
            WindowEvent::FocusGained => {
                if window_id == self.renderer.window_id() {
                    self.window_state.emulator_focused = true;
                } else if self.hotkey_state.is_debugger_window_id(window_id) {
                    self.window_state.debugger_focused = true;
                }
            }
            WindowEvent::FocusLost => {
                if window_id == self.renderer.window_id() {
                    self.window_state.emulator_focused = false;
                } else if self.hotkey_state.is_debugger_window_id(window_id) {
                    self.window_state.debugger_focused = false;
                }
            }
            WindowEvent::Resized(..)
            | WindowEvent::PixelSizeChanged(..)
            | WindowEvent::Maximized
                if window_id == self.renderer.window_id() =>
            {
                let window_size = window::size(self.renderer.window());
                self.renderer
                    .handle_resize(window_size)
                    .map_err(NativeEmulatorError::from)
                    .into_control_flow()?;
                self.window_size.update(window_size);
            }
            _ => {}
        }

        ControlFlow::Continue(())
    }

    fn process_input_events(&mut self) -> ControlFlow<NativeEmulatorResult<NativeTickEffect>> {
        let input_events = self.input_mapper.input_events();
        for event in input_events.borrow_mut().drain(..) {
            match event {
                InputEvent::Button { button, player, pressed } => {
                    self.inputs.set_field(button, player, pressed);
                    if let Some(modal) = self.inputs.modal_for_input(button, player, pressed) {
                        self.renderer.add_or_update_modal(modal.id, modal.text, MODAL_DURATION);
                    }
                }
                InputEvent::AnalogValueChange { button, player, value } => {
                    self.inputs.set_analog(button, player, value);
                }
                InputEvent::MouseMotion { position, delta, display_info } => {
                    self.inputs.handle_mouse_motion(position, delta, display_info);
                }
                InputEvent::MouseLeave => {
                    self.inputs.handle_mouse_leave();
                }
                InputEvent::Accelerometer { acceleration } => {
                    self.inputs.handle_accelerometer_update(acceleration);
                }
                InputEvent::Gyroscope { rotation } => {
                    self.inputs.handle_gyroscope_update(rotation);
                }
                InputEvent::Hotkey { hotkey, pressed } => {
                    self.handle_hotkey_event(hotkey, pressed)?;
                }
            }
        }

        self.runner.update_inputs(&self.inputs);

        ControlFlow::Continue(())
    }

    fn handle_runner_cmd_response(&mut self, response: RunnerCommandResponse) {
        match response {
            RunnerCommandResponse::SaveStateSucceeded { slot } => {
                self.renderer.add_modal(format!("Saved state to slot {slot}"), MODAL_DURATION);
                self.hotkey_state.save_state_slot = slot;
            }
            RunnerCommandResponse::LoadStateSucceeded { slot } => {
                // Force renderer to clear any interframe state
                self.renderer.reload();

                self.renderer.add_modal(format!("Loaded state from slot {slot}"), MODAL_DURATION);
                self.hotkey_state.save_state_slot = slot;
            }
            RunnerCommandResponse::SaveStateFailed { slot, err } => {
                self.renderer
                    .add_modal(format!("Failed to save state to slot {slot}"), MODAL_DURATION);
                log::error!("Failed to save state to slot {slot}: {err}");
            }
            RunnerCommandResponse::LoadStateFailed { slot, err } => {
                self.renderer
                    .add_modal(format!("Failed to load state from slot {slot}"), MODAL_DURATION);
                log::error!("Failed to load state from slot {slot}: {err}");
            }
            RunnerCommandResponse::ChangeDiscSucceeded { window_title } => {
                if let Some(WindowTitle(mut window_title)) = window_title {
                    window_title.retain(|c| (c as u8) != 0);

                    self.renderer
                        .set_window_title(&window_title)
                        .expect("Window title does not have any null characters");
                }
            }
            RunnerCommandResponse::ChangeDiscFailed(err) => {
                log::error!("Failed to change disc: {err}");
            }
        }
    }

    /// # Errors
    ///
    /// This method will return an error if unable to send the command to the emulator runner thread.
    pub fn soft_reset(&mut self) -> NativeEmulatorResult<()> {
        self.runner.send_command(RunnerCommand::SoftReset)
    }

    /// # Errors
    ///
    /// This method will return an error if unable to send the command to the emulator runner thread.
    pub fn hard_reset(&mut self) -> NativeEmulatorResult<()> {
        self.runner.send_command(RunnerCommand::HardReset)
    }

    /// # Errors
    ///
    /// This method will return an error if unable to send the command to the emulator runner thread.
    pub fn open_memory_viewer(&mut self) -> NativeEmulatorResult<()> {
        if self.hotkey_state.debugger_window.is_some() {
            return Ok(());
        }

        let (runner_process, main_process) = (self.hotkey_state.debug_fn)();

        let debugger_window = match DebuggerWindow::new(
            &self.video.borrow(),
            self.hotkey_state.egui_theme,
            self.renderer.config(),
            main_process,
        ) {
            Ok(window) => window,
            Err(err) => {
                log::error!("Error creating debugger window: {err}");
                return Ok(());
            }
        };

        self.hotkey_state.debugger_window = Some(debugger_window);
        self.runner.send_command(RunnerCommand::StartDebugger(runner_process))
    }

    /// # Errors
    ///
    /// Returns an error if runner thread has disconnected.
    pub fn save_state(&mut self, slot: usize) -> NativeEmulatorResult<()> {
        self.runner.send_command(RunnerCommand::SaveState { slot })
    }

    /// # Errors
    ///
    /// Returns an error if runner thread has disconnected.
    pub fn load_state(&mut self, slot: usize) -> NativeEmulatorResult<()> {
        self.runner.send_command(RunnerCommand::LoadState { slot })
    }

    /// Try to load the most recent save state.
    ///
    /// If there are no save states or the most recent save state is invalid, this method will log
    /// an error and not modify any emulator state.
    #[allow(clippy::missing_panics_doc)]
    pub fn try_load_most_recent_state(&mut self) {
        let max_time = self
            .runner
            .save_state_metadata()
            .lock()
            .unwrap()
            .times_nanos
            .into_iter()
            .enumerate()
            .filter_map(|(i, option)| option.map(|time| (i, time)))
            .max_by_key(|&(_, time)| time);

        let Some((slot, _)) = max_time else {
            log::error!("No save states found; not loading a save state at launch");
            return;
        };

        if let Err(err) = self.load_state(slot) {
            log::error!("Error loading save state slot {slot} at launch: {err}");
        }
    }

    #[allow(clippy::missing_panics_doc)]
    pub fn save_state_metadata(&self) -> SaveStateMetadata {
        self.runner.save_state_metadata().lock().unwrap().clone()
    }

    // Queue capturing to start after the next frame render
    pub fn start_capture(
        &mut self,
        output_path: PathBuf,
        audio_format: AudioCaptureFormat,
        capture_type: CaptureType,
    ) {
        if self.capture_thread.is_some() {
            self.end_capture();
        }

        self.pending_capture_start = Some((capture_type, audio_format, output_path));
    }

    // Actually start capturing (if capture is pending)
    fn start_capture_if_pending(&mut self) {
        let Some((capture_type, audio_format, output_path)) = self.pending_capture_start.take()
        else {
            return;
        };

        let start_capture = match capture_type {
            CaptureType::Video(renderer_capture_output, codec) => {
                let Some(frame_info) = self.renderer.capture_frame_info(renderer_capture_output)
                else {
                    log::error!(
                        "Unable to start capture because renderer is not fully initialized"
                    );
                    self.renderer.add_modal(
                        format!("Failed to initialize {} capture", capture_type.type_str()),
                        MODAL_DURATION,
                    );
                    return;
                };

                StartCapture::Video {
                    codec,
                    frame_size: FrameSize { width: frame_info.size.0, height: frame_info.size.1 },
                    pixel_aspect_ratio: frame_info.pixel_aspect_ratio,
                    fps: frame_info.fps,
                }
            }
            CaptureType::Audio => StartCapture::Audio,
        };

        self.capture_thread = Some(capture::spawn_thread(
            output_path,
            self.audio_output_handle.capture_buffer(),
            self.common_config.audio_output_frequency as u32,
            audio_format,
            start_capture,
            capture_type,
        ));

        self.audio_output_handle.start_capture();
        if let CaptureType::Video(renderer_capture_output, ..) = capture_type {
            self.renderer.start_capture(renderer_capture_output);
        }

        self.renderer.add_or_update_modal(
            Some("capture".into()),
            format!("Beginning {} capture", capture_type.type_str()),
            MODAL_DURATION,
        );
    }

    pub fn end_capture(&mut self) {
        self.audio_output_handle.end_capture();
        self.renderer.end_capture();

        if let Some(capture_thread) = self.capture_thread.take() {
            let capture_type_str = capture_thread.capture_type().type_str();
            capture_thread.end_capture();
            self.renderer.add_or_update_modal(
                Some("capture".into()),
                format!("Ended {capture_type_str} capture"),
                MODAL_DURATION,
            );
        }
    }

    pub fn is_capturing(&self) -> Option<CaptureType> {
        self.capture_thread.as_ref().map(CaptureThreadHandle::capture_type)
    }

    fn consume_captured_video_frame(&mut self) {
        let mut end_video_capture = false;

        if let Some(capture_thread) = &mut self.capture_thread
            && let Some(mut callback) = capture_thread.video_capture_callback()
        {
            match self.renderer.read_captured_frame(&mut callback) {
                Ok(()) | Err(ReadCapturedFrameError::NoFrameReady) => {}
                Err(ReadCapturedFrameError::NotCapturing) => {
                    end_video_capture = true;
                }
                Err(ReadCapturedFrameError::CaptureAborted(reason)) => {
                    log::error!("Capture aborted: {reason}");
                    end_video_capture = true;

                    let modal_msg = match reason {
                        CaptureAbortReason::FrameSizeChanged { .. } => {
                            "Aborting video capture due to resolution change"
                        }
                        CaptureAbortReason::FrameRateChanged { .. } => {
                            "Aborting video capture due to frame rate change"
                        }
                        CaptureAbortReason::UnexpectedTextureFormat(_) => {
                            "Aborting video capture due to internal error"
                        }
                    };
                    self.renderer.add_modal(modal_msg.into(), MODAL_DURATION);
                }
            }
        }

        if end_video_capture {
            self.end_capture();
        }
    }

    pub fn update_gui_focused(&mut self, gui_focused: bool) {
        if gui_focused != self.window_state.gui_focused {
            log::debug!("GUI window focus changed to: {gui_focused}");
        }

        self.window_state.gui_focused = gui_focused;
    }

    fn handle_hotkey_event(
        &mut self,
        hotkey: Hotkey,
        pressed: bool,
    ) -> ControlFlow<NativeEmulatorResult<NativeTickEffect>> {
        if pressed {
            match self.handle_hotkey_pressed(hotkey).into_control_flow()? {
                Some(effect) => ControlFlow::Break(Ok(effect)),
                None => ControlFlow::Continue(()),
            }
        } else {
            // hotkey released
            match hotkey {
                Hotkey::FastForward => self.set_fast_forwarding(false).into_control_flow(),
                Hotkey::Rewind => self.set_rewinding(false).into_control_flow(),
                _ => ControlFlow::Continue(()),
            }
        }
    }

    fn handle_hotkey_pressed(
        &mut self,
        hotkey: Hotkey,
    ) -> NativeEmulatorResult<Option<NativeTickEffect>> {
        let hotkey = hotkey.to_compact();
        match hotkey {
            CompactHotkey::PowerOff => return Ok(Some(NativeTickEffect::PowerOff)),
            CompactHotkey::Exit => return Ok(Some(NativeTickEffect::Exit)),
            CompactHotkey::ToggleFullscreen => self.toggle_fullscreen()?,
            CompactHotkey::SaveState => self.save_state(self.hotkey_state.save_state_slot)?,
            CompactHotkey::SaveStateSlot(slot) => self.save_state(slot)?,
            CompactHotkey::LoadState => self.hotkey_load_state(None),
            CompactHotkey::LoadStateSlot(slot) => self.hotkey_load_state(Some(slot)),
            CompactHotkey::SoftReset => self.soft_reset()?,
            CompactHotkey::HardReset => self.hard_reset()?,
            CompactHotkey::NextSaveStateSlot => self.next_save_state_slot(),
            CompactHotkey::PrevSaveStateSlot => self.prev_save_state_slot(),
            CompactHotkey::Pause => {
                self.hotkey_state.paused = !self.hotkey_state.paused;
                if self.hotkey_state.paused {
                    self.mouse_util.borrow().set_relative_mouse_mode(self.renderer.window(), false);
                }
            }
            CompactHotkey::StepFrame => {
                self.runner.send_command(RunnerCommand::StepFrame)?;
            }
            CompactHotkey::FastForward => self.set_fast_forwarding(true)?,
            CompactHotkey::Rewind => self.set_rewinding(true)?,
            CompactHotkey::CancelMouseInput => {
                self.mouse_util.borrow().set_relative_mouse_mode(self.renderer.window(), false);
            }
            CompactHotkey::EndCapture => self.end_capture(),
            CompactHotkey::ToggleOverclocking => self.toggle_overclocking()?,
            CompactHotkey::OpenDebugger => self.open_memory_viewer()?,
        }

        Ok(None)
    }

    fn toggle_fullscreen(&mut self) -> NativeEmulatorResult<()> {
        let fullscreen = self
            .renderer
            .toggle_fullscreen(self.common_config.borderless_window, &self.window_size)
            .map_err(NativeEmulatorError::SdlSetFullscreen)?;

        // Don't wait for mouse motion to hide cursor when entering fullscreen
        if fullscreen {
            self.mouse_util
                .borrow()
                .show_cursor(!self.hotkey_state.hide_mouse_cursor.should_hide(fullscreen));
        }

        Ok(())
    }

    fn hotkey_load_state(&mut self, slot: Option<usize>) {
        let slot = slot.unwrap_or(self.hotkey_state.save_state_slot);

        if let Err(err) = self.load_state(slot) {
            log::error!("Error loading save state from slot {slot}: {err}");
        }
    }

    fn next_save_state_slot(&mut self) {
        self.hotkey_state.save_state_slot =
            (self.hotkey_state.save_state_slot + 1) % SAVE_STATE_SLOTS;
        self.render_selected_slot_modal();
    }

    fn prev_save_state_slot(&mut self) {
        self.hotkey_state.save_state_slot = if self.hotkey_state.save_state_slot == 0 {
            SAVE_STATE_SLOTS - 1
        } else {
            self.hotkey_state.save_state_slot - 1
        };
        self.render_selected_slot_modal();
    }

    fn render_selected_slot_modal(&mut self) {
        self.renderer.add_or_update_modal(
            Some("selected_state_slot".into()),
            format!("Selected save state slot {}", self.hotkey_state.save_state_slot),
            MODAL_DURATION,
        );
    }

    fn set_fast_forwarding(&mut self, enabled: bool) -> NativeEmulatorResult<()> {
        self.runner.send_command(RunnerCommand::FastForward { enabled })?;
        self.hotkey_state.fast_forwarding = enabled;
        self.update_renderer_fast_forward_config();

        Ok(())
    }

    fn set_rewinding(&mut self, enabled: bool) -> NativeEmulatorResult<()> {
        self.runner.send_command(RunnerCommand::Rewind { enabled })?;
        self.hotkey_state.rewinding = enabled;
        self.update_renderer_fast_forward_config();

        Ok(())
    }

    fn update_renderer_fast_forward_config(&mut self) {
        let fast_forwarding = self.hotkey_state.fast_forwarding;
        let rewinding = self.hotkey_state.rewinding;

        let speed_multiplier = if fast_forwarding && !rewinding {
            self.common_config.fast_forward_multiplier
        } else {
            1
        };
        self.renderer.set_speed_multiplier(speed_multiplier);

        self.renderer.set_force_sync_off(rewinding);
    }

    fn toggle_overclocking(&mut self) -> NativeEmulatorResult<()> {
        self.hotkey_state.overclocking_enabled = !self.hotkey_state.overclocking_enabled;
        self.update_and_reload_config(&self.common_config.clone(), &self.raw_config.clone())?;

        let modal_text = if self.hotkey_state.overclocking_enabled {
            "Overclocking settings enabled"
        } else {
            "Overclocking settings disabled"
        };
        self.renderer.add_or_update_modal(
            Some("overclocking_settings".into()),
            modal_text.into(),
            MODAL_DURATION,
        );

        Ok(())
    }

    fn update_and_reload_config(
        &mut self,
        common_config: &CommonConfig,
        emulator_config: &Emulator::Config,
    ) -> NativeEmulatorResult<()> {
        self.reload_common_config(common_config)?;

        self.raw_config = emulator_config.clone();
        self.config = if self.hotkey_state.overclocking_enabled {
            self.raw_config.clone()
        } else {
            self.raw_config.with_overclocking_disabled()
        };

        self.runner.send_command(RunnerCommand::ReloadConfig(Box::new((
            self.common_config.clone(),
            self.config.clone(),
        ))))
    }
}

impl<Emulator: EmulatorTrait> Drop for NativeEmulator<Emulator> {
    fn drop(&mut self) {
        let _ = self.runner.send_command(RunnerCommand::Terminate);
        self.mouse_util.borrow().show_cursor(true);
        self.end_capture();
    }
}

fn file_name_no_ext<P: AsRef<Path>>(path: P) -> NativeEmulatorResult<String> {
    path.as_ref()
        .with_extension("")
        .file_name()
        .map(|file_name| file_name.to_string_lossy().into_owned())
        .ok_or_else(|| NativeEmulatorError::ParseFileName(path.as_ref().display().to_string()))
}

macro_rules! bincode_config {
    () => {
        bincode::config::standard()
            .with_little_endian()
            .with_fixed_int_encoding()
            .with_limit::<{ 100 * 1024 * 1024 }>()
    };
}

use bincode_config;
