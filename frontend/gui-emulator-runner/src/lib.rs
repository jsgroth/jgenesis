use genesis_config::cheats::GenesisCheats;
use genesis_core::api::GenesisHardware;
use jgenesis_native_config::{ActiveCheats, AppConfig};
use jgenesis_native_driver::config::{AppConfigExt, GamePaths};
use jgenesis_native_driver::extensions::Console;
use jgenesis_native_driver::{
    AudioCaptureFormat, CaptureType, NativeEmulatorError, NativeEmulatorResult,
    NativeGameBoyEmulator, NativeGbaEmulator, NativeGenesisEmulator, NativeNesEmulator,
    NativeSmsGgEmulator, NativeSnesEmulator, NativeTickEffect, SaveStateMetadata,
    VideoCaptureCodec,
};
use jgenesis_native_driver::{NativePcEngineEmulator, SdlSubsystems};
use jgenesis_proc_macros::MatchEachVariantMacro;
use jgenesis_renderer::renderer::RendererCaptureOutput;
use smsgg_config::cheats::SmsGgCheats;
use smsgg_core::SmsGgHardware;
use std::cell::{Cell, Ref, RefCell};
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(jgenesis_proc_macros::EnumAll))]
pub enum EmuRunnerStatus {
    Idle,
    WaitingForFirstCommand,
    RunningSms,
    RunningGameGear,
    RunningGenesis,
    RunningSegaCd,
    Running32X,
    RunningSegaCd32X,
    RunningNes,
    RunningSnes,
    RunningGameBoy,
    RunningGba,
    RunningPcEngine,
}

impl EmuRunnerStatus {
    #[inline]
    #[must_use]
    pub fn is_running(self) -> bool {
        matches!(
            self,
            Self::RunningSms
                | Self::RunningGenesis
                | Self::RunningSegaCd
                | Self::Running32X
                | Self::RunningSegaCd32X
                | Self::RunningNes
                | Self::RunningSnes
                | Self::RunningGameBoy
                | Self::RunningGba
                | Self::RunningGameGear
                | Self::RunningPcEngine
        )
    }

    #[inline]
    #[must_use]
    pub fn is_running_genesis(self) -> bool {
        matches!(
            self,
            Self::RunningGenesis | Self::RunningSegaCd | Self::Running32X | Self::RunningSegaCd32X
        )
    }

    #[inline]
    #[must_use]
    pub fn is_running_smsgg(self) -> bool {
        matches!(self, Self::RunningSms | Self::RunningGameGear)
    }

    #[inline]
    #[must_use]
    pub fn is_running_handheld(self) -> bool {
        matches!(self, Self::RunningGameGear | Self::RunningGameBoy | Self::RunningGba)
    }

    #[inline]
    #[must_use]
    pub fn is_running_disc_based(self) -> bool {
        matches!(self, Self::RunningSegaCd | Self::RunningSegaCd32X | Self::RunningPcEngine)
    }

    #[inline]
    #[must_use]
    pub fn running_console(self) -> Option<Console> {
        match self {
            Self::RunningSms => Some(Console::MasterSystem),
            Self::RunningGameGear => Some(Console::GameGear),
            Self::RunningGenesis => Some(Console::Genesis),
            Self::RunningSegaCd => Some(Console::SegaCd),
            Self::Running32X => Some(Console::Sega32X),
            Self::RunningSegaCd32X => Some(Console::SegaCd32X),
            Self::RunningNes => Some(Console::Nes),
            Self::RunningSnes => Some(Console::Snes),
            Self::RunningGameBoy => Some(Console::GameBoy),
            Self::RunningGba => Some(Console::GameBoyAdvance),
            Self::RunningPcEngine => Some(Console::PcEngine),
            EmuRunnerStatus::Idle | EmuRunnerStatus::WaitingForFirstCommand => None,
        }
    }
}

trait ConsoleExt {
    fn running_status(self) -> EmuRunnerStatus;
}

impl ConsoleExt for Console {
    #[inline]
    fn running_status(self) -> EmuRunnerStatus {
        match self {
            Self::MasterSystem | Self::Sg1000 => EmuRunnerStatus::RunningSms,
            Self::GameGear => EmuRunnerStatus::RunningGameGear,
            Self::Genesis => EmuRunnerStatus::RunningGenesis,
            Self::SegaCd | Self::SegaCd32X => EmuRunnerStatus::RunningSegaCd,
            Self::Sega32X => EmuRunnerStatus::Running32X,
            Self::Nes => EmuRunnerStatus::RunningNes,
            Self::Snes => EmuRunnerStatus::RunningSnes,
            Self::GameBoy | Self::GameBoyColor => EmuRunnerStatus::RunningGameBoy,
            Self::GameBoyAdvance => EmuRunnerStatus::RunningGba,
            Self::PcEngine | Self::PcEngineCd => EmuRunnerStatus::RunningPcEngine,
        }
    }
}

#[derive(Debug, Clone)]
pub enum EmulatorRunInput {
    OpenFile(GamePaths),
    RunBios,
}

#[derive(Debug, Clone)]
pub enum EmuRunnerCommand {
    Run {
        console: Console,
        config: Box<AppConfig>,
        cheats: Arc<ActiveCheats>,
        input: EmulatorRunInput,
    },
    ReloadConfig(Box<AppConfig>, Arc<ActiveCheats>),
    StopEmulator,
    SoftReset,
    HardReset,
    OpenMemoryViewer,
    SaveState {
        slot: usize,
    },
    LoadState {
        slot: usize,
    },
    StartVideoCapture(PathBuf, RendererCaptureOutput, VideoCaptureCodec, AudioCaptureFormat),
    StartAudioCapture(PathBuf, AudioCaptureFormat),
    EndCapture,
    SegaCdRemoveDisc,
    SegaCdChangeDisc(PathBuf),
}

pub struct GuiEmulatorRunner {
    emulator: Option<GenericEmulator>,
    emulator_error: Rc<RefCell<Option<NativeEmulatorError>>>,
    sdl: SdlSubsystems,
    egui_ctx: egui::Context,
    status: Rc<Cell<EmuRunnerStatus>>,
    exit_signal: Rc<Cell<bool>>,
    capturing: Rc<Cell<Option<CaptureType>>>,
    gui_focused: Rc<Cell<bool>>,
    save_state_metadata: Rc<RefCell<SaveStateMetadata>>,
    queued_commands: Rc<RefCell<Vec<EmuRunnerCommand>>>,
}

pub struct GuiEmulatorRunnerHandle {
    emulator_error: Rc<RefCell<Option<NativeEmulatorError>>>,
    status: Rc<Cell<EmuRunnerStatus>>,
    exit_signal: Rc<Cell<bool>>,
    capturing: Rc<Cell<Option<CaptureType>>>,
    gui_focused: Rc<Cell<bool>>,
    save_state_metadata: Rc<RefCell<SaveStateMetadata>>,
    queued_commands: Rc<RefCell<Vec<EmuRunnerCommand>>>,
}

impl GuiEmulatorRunner {
    #[must_use]
    pub fn new(sdl: SdlSubsystems, egui_ctx: egui::Context) -> (Self, GuiEmulatorRunnerHandle) {
        let runner = Self {
            emulator: None,
            emulator_error: Rc::new(RefCell::new(None)),
            sdl,
            egui_ctx,
            status: Rc::new(Cell::new(EmuRunnerStatus::WaitingForFirstCommand)),
            exit_signal: Rc::new(Cell::new(false)),
            capturing: Rc::new(Cell::new(None)),
            gui_focused: Rc::new(Cell::new(true)),
            save_state_metadata: Rc::new(RefCell::new(SaveStateMetadata::default())),
            queued_commands: Rc::new(RefCell::new(Vec::new())),
        };

        let handle = GuiEmulatorRunnerHandle {
            emulator_error: Rc::clone(&runner.emulator_error),
            status: Rc::clone(&runner.status),
            exit_signal: Rc::clone(&runner.exit_signal),
            capturing: Rc::clone(&runner.capturing),
            gui_focused: Rc::clone(&runner.gui_focused),
            save_state_metadata: Rc::clone(&runner.save_state_metadata),
            queued_commands: Rc::clone(&runner.queued_commands),
        };

        (runner, handle)
    }

    pub fn run(&mut self, sdl_event_handler: &mut dyn FnMut(&sdl3::event::Event)) {
        self.process_commands();

        self.capturing.set(self.emulator.as_ref().and_then(GenericEmulator::is_capturing));

        let Some(emulator) = &mut self.emulator else {
            self.drain_sdl_events(sdl_event_handler);
            return;
        };

        emulator.update_gui_focused(self.gui_focused.get());
        *self.save_state_metadata.borrow_mut() = emulator.save_state_metadata();

        match emulator.run(sdl_event_handler) {
            ControlFlow::Break(result) => {
                self.stop_emulator();

                match result {
                    Ok(NativeTickEffect::PowerOff) => {}
                    Ok(NativeTickEffect::Exit) => {
                        self.exit_signal.set(true);
                    }
                    Err(err) => {
                        log::error!("Emulator terminated with an error: {err}");
                        *self.emulator_error.borrow_mut() = Some(err);
                    }
                }
            }
            ControlFlow::Continue(()) => {}
        }
    }

    fn process_commands(&mut self) {
        for command in Rc::clone(&self.queued_commands).borrow_mut().drain(..) {
            match command {
                EmuRunnerCommand::Run { console, config, cheats, input } => {
                    self.launch_emulator(console, config, cheats, input);
                }
                EmuRunnerCommand::ReloadConfig(config, cheats) => {
                    self.do_with_emulator(|emulator| emulator.reload_config(config, cheats));
                }
                EmuRunnerCommand::StopEmulator => {
                    self.stop_emulator();
                }
                EmuRunnerCommand::SoftReset => {
                    self.do_with_emulator(GenericEmulator::soft_reset);
                }
                EmuRunnerCommand::HardReset => {
                    self.do_with_emulator(GenericEmulator::hard_reset);
                }
                EmuRunnerCommand::OpenMemoryViewer => {
                    self.do_with_emulator(GenericEmulator::open_memory_viewer);
                }
                EmuRunnerCommand::SaveState { slot } => {
                    self.do_with_emulator(|emulator| emulator.save_state(slot));
                }
                EmuRunnerCommand::LoadState { slot } => {
                    self.do_with_emulator(|emulator| emulator.load_state(slot));
                }
                EmuRunnerCommand::StartVideoCapture(
                    output_path,
                    renderer_capture_output,
                    codec,
                    audio_format,
                ) => {
                    if let Some(emulator) = &mut self.emulator {
                        emulator.start_capture(
                            output_path,
                            CaptureType::Video(renderer_capture_output, codec),
                            audio_format,
                        );
                    }
                }
                EmuRunnerCommand::StartAudioCapture(output_path, format) => {
                    if let Some(emulator) = &mut self.emulator {
                        emulator.start_capture(output_path, CaptureType::Audio, format);
                    }
                }
                EmuRunnerCommand::EndCapture => {
                    if let Some(emulator) = &mut self.emulator {
                        emulator.end_capture();
                    }
                }
                EmuRunnerCommand::SegaCdRemoveDisc => {
                    self.do_with_emulator(GenericEmulator::remove_disc);
                }
                EmuRunnerCommand::SegaCdChangeDisc(path) => {
                    self.do_with_emulator(|emulator| emulator.change_disc(path));
                }
            }
        }
    }

    fn drain_sdl_events(&mut self, sdl_event_handler: &mut dyn FnMut(&sdl3::event::Event)) {
        assert!(
            self.emulator.is_none(),
            "drain_sdl_events() should never be called while an emulator is running"
        );

        let mut event_pump = self.sdl.event_pump.borrow_mut();

        for event in event_pump.poll_iter() {
            sdl_event_handler(&event);

            if let Err(err) = self.sdl.joysticks.borrow_mut().handle_sdl_event(&event) {
                log::error!("Error handling joystick event: {err}");
            }
        }
    }

    fn launch_emulator(
        &mut self,
        console: Console,
        config: Box<AppConfig>,
        cheats: Arc<ActiveCheats>,
        input: EmulatorRunInput,
    ) {
        if self.emulator.is_some() {
            self.stop_emulator();
        }

        let emulator = match input {
            EmulatorRunInput::OpenFile(paths) => {
                GenericEmulator::create(self.sdl.clone(), console, config, cheats, paths).map(Some)
            }
            EmulatorRunInput::RunBios => {
                GenericEmulator::create_run_bios(self.sdl.clone(), console, config)
            }
        };

        let emulator = match emulator {
            Ok(Some(emulator)) => emulator,
            Ok(None) => return,
            Err(err) => {
                log::error!("Error initializing emulator: {err}");
                self.status.set(EmuRunnerStatus::Idle);
                *self.emulator_error.borrow_mut() = Some(err);
                self.egui_ctx.request_repaint();
                return;
            }
        };

        self.emulator = Some(emulator);
        self.status.set(console.running_status());
        self.egui_ctx.request_repaint();
    }

    fn stop_emulator(&mut self) {
        self.emulator = None;
        self.status.set(EmuRunnerStatus::Idle);

        // Force a repaint after an emulator exits. This will immediately display the error window
        // if there was an error, and it will also force quit immediately if auto-close is enabled
        self.egui_ctx.request_repaint();
    }

    fn do_with_emulator(
        &mut self,
        action: impl FnOnce(&mut GenericEmulator) -> NativeEmulatorResult<()>,
    ) {
        let Some(emulator) = &mut self.emulator else { return };

        if let Err(err) = action(emulator) {
            self.stop_emulator();
            *self.emulator_error.borrow_mut() = Some(err);
        }
    }
}

impl GuiEmulatorRunnerHandle {
    #[must_use]
    pub fn status(&self) -> EmuRunnerStatus {
        self.status.get()
    }

    #[must_use]
    pub fn emulator_error(&self) -> Rc<RefCell<Option<NativeEmulatorError>>> {
        Rc::clone(&self.emulator_error)
    }

    pub fn update_gui_focused(&self, gui_focused: bool) {
        self.gui_focused.set(gui_focused);
    }

    #[must_use]
    pub fn save_state_metadata(&self) -> Ref<'_, SaveStateMetadata> {
        self.save_state_metadata.borrow()
    }

    #[must_use]
    pub fn exit_signal(&self) -> bool {
        self.exit_signal.get()
    }

    #[must_use]
    pub fn capturing(&self) -> Option<CaptureType> {
        self.capturing.get()
    }

    pub fn push_command(&self, command: EmuRunnerCommand) {
        self.queued_commands.borrow_mut().push(command);
    }

    pub fn clear_waiting_for_first_command(&mut self) {
        if self.status.get() == EmuRunnerStatus::WaitingForFirstCommand {
            self.status.set(EmuRunnerStatus::Idle);
        }
    }
}

#[derive(MatchEachVariantMacro)]
enum GenericEmulator {
    SmsGg(Box<NativeSmsGgEmulator>),
    Genesis(Box<NativeGenesisEmulator>),
    Nes(Box<NativeNesEmulator>),
    Snes(Box<NativeSnesEmulator>),
    GameBoy(Box<NativeGameBoyEmulator>),
    GameBoyAdvance(Box<NativeGbaEmulator>),
    PcEngine(Box<NativePcEngineEmulator>),
}

impl GenericEmulator {
    fn create(
        sdl: SdlSubsystems,
        console: Console,
        config: Box<AppConfig>,
        cheats: Arc<ActiveCheats>,
        paths: GamePaths,
    ) -> NativeEmulatorResult<Self> {
        let emulator = match console {
            Console::MasterSystem | Console::GameGear | Console::Sg1000 => {
                Self::SmsGg(Box::new(NativeSmsGgEmulator::create(
                    sdl,
                    config.smsgg_config(
                        paths,
                        console.to_smsgg_hardware(),
                        cheats.smsgg_or_default(),
                    ),
                )?))
            }
            Console::Genesis | Console::SegaCd | Console::Sega32X | Console::SegaCd32X => {
                Self::Genesis(Box::new(NativeGenesisEmulator::create(
                    sdl,
                    config.genesis_config(
                        paths,
                        console.to_genesis_hardware(),
                        cheats.genesis_or_default(),
                    ),
                )?))
            }
            Console::Nes => {
                Self::Nes(Box::new(NativeNesEmulator::create(sdl, config.nes_config(paths))?))
            }
            Console::Snes => {
                Self::Snes(Box::new(NativeSnesEmulator::create(sdl, config.snes_config(paths))?))
            }
            Console::GameBoy | Console::GameBoyColor => Self::GameBoy(Box::new(
                NativeGameBoyEmulator::create(sdl, config.gb_config(paths))?,
            )),
            Console::GameBoyAdvance => Self::GameBoyAdvance(Box::new(NativeGbaEmulator::create(
                sdl,
                config.gba_config(paths),
            )?)),
            Console::PcEngine | Console::PcEngineCd => Self::PcEngine(Box::new(
                NativePcEngineEmulator::create(sdl, config.pce_config(paths))?,
            )),
        };

        Ok(emulator)
    }

    fn create_run_bios(
        sdl: SdlSubsystems,
        console: Console,
        config: Box<AppConfig>,
    ) -> NativeEmulatorResult<Option<Self>> {
        let emulator = match console {
            Console::MasterSystem => {
                let mut sms_config = config.smsgg_config(
                    GamePaths::EMPTY,
                    Some(SmsGgHardware::MasterSystem),
                    &SmsGgCheats::default(),
                );
                sms_config.sms_boot_from_bios = true;
                sms_config.run_without_cartridge = true;

                Self::SmsGg(Box::new(NativeSmsGgEmulator::create(sdl, sms_config)?))
            }
            Console::GameGear => {
                let mut gg_config = config.smsgg_config(
                    GamePaths::EMPTY,
                    Some(SmsGgHardware::GameGear),
                    &SmsGgCheats::default(),
                );
                gg_config.gg_boot_from_bios = true;
                gg_config.run_without_cartridge = true;

                Self::SmsGg(Box::new(NativeSmsGgEmulator::create(sdl, gg_config)?))
            }
            Console::SegaCd | Console::SegaCd32X => {
                let hardware = match console {
                    Console::SegaCd32X => GenesisHardware::SegaCd32X,
                    _ => GenesisHardware::SegaCd,
                };
                let mut genesis_config = config.genesis_config(
                    GamePaths::EMPTY,
                    Some(hardware),
                    &GenesisCheats::default(),
                );
                genesis_config.scd_run_without_disc = true;

                Self::Genesis(Box::new(NativeGenesisEmulator::create(sdl, genesis_config)?))
            }
            _ => return Ok(None),
        };

        Ok(Some(emulator))
    }

    fn reload_config(
        &mut self,
        config: Box<AppConfig>,
        cheats: Arc<ActiveCheats>,
    ) -> NativeEmulatorResult<()> {
        match self {
            Self::SmsGg(emulator) => emulator.reload_config(config.smsgg_config(
                GamePaths::EMPTY,
                None,
                cheats.smsgg_or_default(),
            )),
            Self::Genesis(emulator) => emulator.reload_config(config.genesis_config(
                GamePaths::EMPTY,
                None,
                cheats.genesis_or_default(),
            )),
            Self::Nes(emulator) => emulator.reload_config(config.nes_config(GamePaths::EMPTY)),
            Self::Snes(emulator) => emulator.reload_config(config.snes_config(GamePaths::EMPTY)),
            Self::GameBoy(emulator) => emulator.reload_config(config.gb_config(GamePaths::EMPTY)),
            Self::GameBoyAdvance(emulator) => {
                emulator.reload_config(config.gba_config(GamePaths::EMPTY))
            }
            Self::PcEngine(emulator) => emulator.reload_config(config.pce_config(GamePaths::EMPTY)),
        }
    }

    fn remove_disc(&mut self) -> NativeEmulatorResult<()> {
        match_each_variant!(self, emulator => emulator.remove_disc())
    }

    fn change_disc(&mut self, path: PathBuf) -> NativeEmulatorResult<()> {
        match_each_variant!(self, emulator => emulator.change_disc(path))
    }

    fn run(
        &mut self,
        sdl_event_handler: &mut dyn FnMut(&sdl3::event::Event),
    ) -> ControlFlow<NativeEmulatorResult<NativeTickEffect>> {
        match_each_variant!(self, emulator => emulator.run(sdl_event_handler))
    }

    fn soft_reset(&mut self) -> NativeEmulatorResult<()> {
        match_each_variant!(self, emulator => emulator.soft_reset())
    }

    fn hard_reset(&mut self) -> NativeEmulatorResult<()> {
        match_each_variant!(self, emulator => emulator.hard_reset())
    }

    fn open_memory_viewer(&mut self) -> NativeEmulatorResult<()> {
        match_each_variant!(self, emulator => emulator.open_memory_viewer())
    }

    fn save_state(&mut self, slot: usize) -> NativeEmulatorResult<()> {
        match_each_variant!(self, emulator => emulator.save_state(slot))
    }

    fn load_state(&mut self, slot: usize) -> NativeEmulatorResult<()> {
        match_each_variant!(self, emulator => emulator.load_state(slot))
    }

    fn save_state_metadata(&self) -> SaveStateMetadata {
        match_each_variant!(self, emulator => emulator.save_state_metadata())
    }

    fn start_capture(
        &mut self,
        output_path: PathBuf,
        capture_type: CaptureType,
        format: AudioCaptureFormat,
    ) {
        match_each_variant!(self, emulator => emulator.start_capture(output_path, format, capture_type));
    }

    fn end_capture(&mut self) {
        match_each_variant!(self, emulator => emulator.end_capture());
    }

    fn is_capturing(&self) -> Option<CaptureType> {
        match_each_variant!(self, emulator => emulator.is_capturing())
    }

    fn update_gui_focused(&mut self, gui_focused: bool) {
        match_each_variant!(self, emulator => emulator.update_gui_focused(gui_focused));
    }
}
