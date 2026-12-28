use crate::config::CommonConfig;
use crate::mainloop::audio::{SdlAudioOutput, SdlAudioOutputHandle};
use crate::mainloop::create::WindowTitle;
use crate::mainloop::input::{ThreadedInputPoller, ThreadedInputPollerHandle};
use crate::mainloop::render::{
    RecvFrameError, RenderDoneRunnerGuard, ThreadedRenderer, ThreadedRendererError,
    ThreadedRendererHandle,
};
use crate::mainloop::rewind::Rewinder;
use crate::mainloop::save::{DeterminedPaths, FsSaveWriter};
use crate::mainloop::state::{SaveStatePaths, StateSaverThreadHandle};
use crate::mainloop::{CreateEmulatorFn, CreatedEmulator, save, state};
use crate::{NativeEmulatorError, NativeEmulatorResult, SaveStateMetadata};
use jgenesis_common::frontend::{
    AudioOutput, EmulatorTrait, GamepadFeatures, Modal, Renderer, SaveWriter, TickEffect,
    WindowSize,
};
use jgenesis_debugger_frontend::DebuggerRunnerProcess;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;
use thiserror::Error;

pub type ChangeDiscFn<Emulator> = fn(
    &mut Emulator,
    &Path,
    &<Emulator as EmulatorTrait>::Config,
) -> NativeEmulatorResult<Option<WindowTitle>>;

pub type RemoveDiscFn<Emulator> = fn(&mut Emulator) -> Option<WindowTitle>;

pub enum RunnerCommand<Emulator: EmulatorTrait> {
    Terminate,
    SoftReset,
    HardReset,
    ChangeDisc(PathBuf),
    RemoveDisc,
    StepFrame,
    FastForward { enabled: bool },
    Rewind { enabled: bool },
    SaveState { slot: usize },
    LoadState { slot: usize },
    ReloadConfig(Box<(CommonConfig, Emulator::Config)>),
    StartDebugger(Box<NativeDebuggerRunnerProcess<Emulator>>),
    StopDebugger,
}

#[derive(Debug)]
pub enum RunnerCommandResponse {
    SaveStateSucceeded { slot: usize },
    LoadStateSucceeded { slot: usize },
    SaveStateFailed { slot: usize, err: NativeEmulatorError },
    LoadStateFailed { slot: usize, err: NativeEmulatorError },
    ChangeDiscSucceeded { window_title: Option<WindowTitle> },
    ChangeDiscFailed(NativeEmulatorError),
}

pub type NativeDebuggerRunnerProcess<Emulator> = dyn DebuggerRunnerProcess<
        Emulator,
        ThreadedRenderer,
        SdlAudioOutput,
        ThreadedInputPoller<<Emulator as EmulatorTrait>::Inputs>,
        FsSaveWriter,
    >;

struct AtomicWindowSize {
    size: AtomicU64,
}

impl AtomicWindowSize {
    fn new(initial_size: WindowSize) -> Self {
        Self { size: AtomicU64::new(Self::size_to_u64(initial_size)) }
    }

    fn get(&self) -> WindowSize {
        Self::u64_to_size(self.size.load(Ordering::Acquire))
    }

    fn set(&self, size: WindowSize) {
        self.size.store(Self::size_to_u64(size), Ordering::Release);
    }

    fn size_to_u64(size: WindowSize) -> u64 {
        u64::from(size.width) | (u64::from(size.height) << 32)
    }

    fn u64_to_size(size: u64) -> WindowSize {
        WindowSize { width: size as u32, height: (size >> 32) as u32 }
    }
}

struct RunnerThreadState<Emulator: EmulatorTrait> {
    emulator: Emulator,
    renderer: ThreadedRenderer,
    audio_output: SdlAudioOutput,
    input_poller: ThreadedInputPoller<Emulator::Inputs>,
    save_writer: FsSaveWriter,
    common_config: CommonConfig,
    emulator_config: Emulator::Config,
    command_receiver: Receiver<RunnerCommand<Emulator>>,
    response_sender: Sender<RunnerCommandResponse>,
    error_sender: Sender<Box<dyn Error + Send + Sync + 'static>>,
    suggested_window_size: Arc<AtomicWindowSize>,
    rom_path: PathBuf,
    override_save_path: Option<PathBuf>,
    rom_extension: String,
    base_save_state_path: PathBuf,
    save_state_paths: SaveStatePaths,
    save_state_metadata: Arc<Mutex<SaveStateMetadata>>,
    state_saver_thread: StateSaverThreadHandle<Emulator>,
    paused: Arc<AtomicBool>,
    step_frame: bool,
    rewinder: Rewinder<Emulator>,
    change_disc_fn: ChangeDiscFn<Emulator>,
    remove_disc_fn: RemoveDiscFn<Emulator>,
    debugger_process: Option<Box<NativeDebuggerRunnerProcess<Emulator>>>,
}

impl<Emulator: EmulatorTrait> RunnerThreadState<Emulator> {
    fn update_save_paths(&mut self) -> NativeEmulatorResult<()> {
        let DeterminedPaths { save_path, save_state_path } = save::determine_save_paths(
            &self.common_config.save_path,
            &self.common_config.state_path,
            &self.rom_path,
            self.override_save_path.as_ref(),
            &self.rom_extension,
        )?;

        self.save_writer.update_path(save_path).map_err(NativeEmulatorError::SaveWrite)?;

        if save_state_path != self.base_save_state_path {
            self.save_state_paths = state::init_paths(&save_state_path)?;
            *self.save_state_metadata.lock().unwrap() =
                SaveStateMetadata::load(&self.save_state_paths, Emulator::save_state_version());
            self.base_save_state_path = save_state_path;
        }

        Ok(())
    }

    fn reload_configs(
        &mut self,
        common_config: CommonConfig,
        emulator_config: Emulator::Config,
    ) -> NativeEmulatorResult<()> {
        self.common_config = common_config;
        self.emulator_config = emulator_config;

        self.emulator.reload_config(&self.emulator_config);
        self.audio_output.reload_config(&self.common_config);
        self.emulator.update_audio_output_frequency(self.audio_output.output_frequency());

        // In case fast forward hotkey changed
        self.audio_output.set_speed_multiplier(1);

        self.update_save_paths()?;

        self.rewinder.set_buffer_duration(Duration::from_secs(
            self.common_config.rewind_buffer_length_seconds,
        ));

        Ok(())
    }
}

pub struct RunnerSpawnArgs<'a, Emulator: EmulatorTrait> {
    pub create_emulator_fn: Box<CreateEmulatorFn<Emulator>>,
    pub change_disc_fn: ChangeDiscFn<Emulator>,
    pub remove_disc_fn: RemoveDiscFn<Emulator>,
    pub common_config: CommonConfig,
    pub emulator_config: Emulator::Config,
    pub rom_extension: String,
    pub save_state_path: PathBuf,
    pub initial_inputs: Emulator::Inputs,
    pub audio_output_handle: &'a mut SdlAudioOutputHandle,
    pub audio_output: SdlAudioOutput,
    pub save_writer: FsSaveWriter,
}

pub struct RunnerThreadHandle<Emulator: EmulatorTrait> {
    initial_window_title: String,
    default_window_size: WindowSize,
    needed_gamepad_features: GamepadFeatures,
    suggested_window_size: Arc<AtomicWindowSize>,
    startup_modals: Vec<Modal>,
    renderer_handle: ThreadedRendererHandle,
    input_poller_handle: ThreadedInputPollerHandle<Emulator::Inputs>,
    command_sender: Sender<RunnerCommand<Emulator>>,
    response_receiver: Receiver<RunnerCommandResponse>,
    error_receiver: Receiver<Box<dyn Error + Send + Sync + 'static>>,
    save_state_metadata: Arc<Mutex<SaveStateMetadata>>,
    paused: Arc<AtomicBool>,
}

struct InitMessage {
    initial_window_title: String,
    default_window_size: WindowSize,
    needed_gamepad_features: GamepadFeatures,
    startup_modals: Vec<Modal>,
}

/// Spawn a runner thread and return a handle to it.
///
/// # Errors
///
/// Propagates any errors encountered while initializing the emulator in the runner thread.
///
/// If this function returns an error, the runner thread has terminated (or was not started).
pub fn spawn<Emulator: EmulatorTrait>(
    RunnerSpawnArgs {
        create_emulator_fn,
        change_disc_fn,
        remove_disc_fn,
        common_config,
        emulator_config,
        rom_extension,
        save_state_path,
        initial_inputs,
        audio_output_handle,
        audio_output,
        mut save_writer,
    }: RunnerSpawnArgs<'_, Emulator>,
) -> NativeEmulatorResult<RunnerThreadHandle<Emulator>> {
    let (init_sender, init_receiver) = mpsc::sync_channel(0);
    let (command_sender, command_receiver) = mpsc::channel();
    let (response_sender, response_receiver) = mpsc::channel();
    let (error_sender, error_receiver) = mpsc::channel();

    // Value doesn't matter, thread will replace it before this function returns
    let suggested_window_size =
        Arc::new(AtomicWindowSize::new(WindowSize { width: 320, height: 224 }));

    let paused = Arc::new(AtomicBool::new(false));

    let (renderer, renderer_handle) = ThreadedRenderer::new();
    let input_poller = ThreadedInputPoller::new(initial_inputs);
    let input_poller_handle = input_poller.handle();

    let save_state_paths = state::init_paths(&save_state_path)?;
    let save_state_metadata = Arc::new(Mutex::new(SaveStateMetadata::load(
        &save_state_paths,
        Emulator::save_state_version(),
    )));

    let runner_handle = {
        let suggested_window_size = Arc::clone(&suggested_window_size);
        let paused = Arc::clone(&paused);
        let save_state_metadata = Arc::clone(&save_state_metadata);

        let common_config = common_config.clone();

        thread::spawn(move || match create_emulator_fn(&mut save_writer) {
            Ok(CreatedEmulator { emulator, window_title }) => {
                let startup_modals = emulator.startup_modals();

                let initial_window_size = emulator
                    .suggested_window_size()
                    .to_window_size(common_config.initial_window_size);
                suggested_window_size.set(initial_window_size);

                init_sender
                    .send(Ok(InitMessage {
                        initial_window_title: window_title,
                        default_window_size: initial_window_size,
                        needed_gamepad_features: emulator.needed_gamepad_features(),
                        startup_modals,
                    }))
                    .unwrap();

                let state_saver_thread = state::spawn_state_saver_thread();

                let rewinder =
                    Rewinder::new(Duration::from_secs(common_config.rewind_buffer_length_seconds));

                let rom_path = common_config.rom_file_path.clone();
                let override_save_path = common_config.override_save_path.clone();

                run_thread(RunnerThreadState {
                    emulator,
                    renderer,
                    audio_output,
                    input_poller,
                    save_writer,
                    common_config,
                    emulator_config,
                    command_receiver,
                    response_sender,
                    error_sender,
                    suggested_window_size,
                    rom_path,
                    override_save_path,
                    rom_extension,
                    base_save_state_path: save_state_path,
                    save_state_paths,
                    save_state_metadata,
                    state_saver_thread,
                    paused,
                    step_frame: false,
                    rewinder,
                    change_disc_fn,
                    remove_disc_fn,
                    debugger_process: None,
                });

                log::info!("Runner thread has terminated");
            }
            Err(err) => {
                init_sender.send(Err(err)).unwrap();
            }
        })
    };

    audio_output_handle.set_emulator_thread(runner_handle.thread().clone());

    let InitMessage {
        initial_window_title,
        default_window_size,
        needed_gamepad_features,
        startup_modals,
    } = init_receiver.recv().unwrap()?;

    Ok(RunnerThreadHandle {
        initial_window_title,
        default_window_size,
        needed_gamepad_features,
        suggested_window_size,
        startup_modals,
        renderer_handle,
        input_poller_handle,
        command_sender,
        response_receiver,
        error_receiver,
        save_state_metadata,
        paused,
    })
}

impl<Emulator: EmulatorTrait> RunnerThreadHandle<Emulator> {
    /// Receive and render a pending frame if one is available. Blocks for up to `timeout`.
    ///
    /// If this returns `Ok`, the runner thread will not continue running until after the returned
    /// `RenderDoneRunnerGuard` is dropped.
    ///
    /// # Errors
    ///
    /// Returns an error on timeout, if the runner thread has disconnected, or if `renderer`
    /// returns an error rendering the received frame.
    pub fn try_recv_frame<R: Renderer>(
        &self,
        renderer: &mut R,
        timeout: Duration,
    ) -> Result<RenderDoneRunnerGuard, RecvFrameError<R::Err>> {
        self.renderer_handle.try_recv_frame(renderer, timeout)
    }

    /// Receive and propagate an error from the runner thread if one is available. Does not block.
    ///
    /// # Errors
    ///
    /// Returns an error if one is received or if the runner thread has disconnected.
    pub fn try_recv_error(&self) -> NativeEmulatorResult<()> {
        match self.error_receiver.try_recv() {
            Ok(err) => Err(NativeEmulatorError::Emulator(err)),
            Err(TryRecvError::Empty) => Ok(()),
            Err(TryRecvError::Disconnected) => Err(NativeEmulatorError::LostRunnerConnection),
        }
    }

    /// Receive a command response from the runner thread if one is available. Does not block.
    ///
    /// The main thread should *not* wait for a response after sending a command; this is very
    /// likely to cause a deadlock since the runner may be waiting for the main thread to receive
    /// a frame.
    pub fn try_recv_command_response(&self) -> Option<RunnerCommandResponse> {
        self.response_receiver.try_recv().ok()
    }

    /// Tell the runner thread whether it should pause emulation.
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    /// Send updated inputs to the runner thread.
    pub fn update_inputs(&mut self, inputs: &Emulator::Inputs) {
        self.input_poller_handle.update_inputs(inputs);
    }

    pub fn take_rumble_intensity(&self) -> u16 {
        self.input_poller_handle.take_rumble_intensity()
    }

    /// Send a command to the runner thread.
    ///
    /// # Errors
    ///
    /// Returns an error if the runner thread has disconnected.
    pub fn send_command(&self, command: RunnerCommand<Emulator>) -> NativeEmulatorResult<()> {
        self.command_sender.send(command).map_err(|_| NativeEmulatorError::LostRunnerConnection)
    }

    pub fn save_state_metadata(&self) -> &Arc<Mutex<SaveStateMetadata>> {
        &self.save_state_metadata
    }

    pub fn initial_window_title(&self) -> &str {
        &self.initial_window_title
    }

    pub fn default_window_size(&self) -> WindowSize {
        self.default_window_size
    }

    pub fn needed_gamepad_features(&self) -> GamepadFeatures {
        self.needed_gamepad_features
    }

    pub fn suggested_window_size(&self) -> WindowSize {
        self.suggested_window_size.get()
    }

    pub fn startup_modals(&self) -> &[Modal] {
        &self.startup_modals
    }
}

fn run_thread<Emulator: EmulatorTrait>(mut state: RunnerThreadState<Emulator>) {
    loop {
        match handle_commands(&mut state) {
            Ok(CommandEffect::None) => {}
            Ok(CommandEffect::Terminate) => return,
            Err(CommandError::ReloadConfig(err)) => {
                log::error!("{}", CommandError::ReloadConfig(err));
            }
            Err(CommandError::Render(err)) => {
                log::error!("Error rendering frame: {err}");
                let _ = state.error_sender.send(err.into());
                return;
            }
            Err(CommandError::LostConnection) => {
                log::error!("{}", CommandError::LostConnection);
                return;
            }
        }

        let paused = state.paused.load(Ordering::Relaxed);
        let rewinding = state.rewinder.is_rewinding();

        let should_run_emulator = !rewinding && (!paused || state.step_frame);

        if should_run_emulator {
            if let Err(err) = run_till_next_frame(&mut state) {
                let _ = state.error_sender.send(err.into());
                return;
            }

            state.rewinder.record_frame(&state.emulator);

            state.audio_output.adjust_dynamic_resampling_ratio();
            state.emulator.update_audio_output_frequency(state.audio_output.output_frequency());
        }

        state.step_frame = false;

        if let Err(err) = state.save_writer.flush_old_writes() {
            let _ = state.error_sender.send(err.into());
            return;
        }

        let suggested_window_size = state.emulator.suggested_window_size();
        if !suggested_window_size.fallback_aspect_ratio {
            state
                .suggested_window_size
                .set(suggested_window_size.to_window_size(state.common_config.initial_window_size));
        }

        if rewinding
            && let Err(err) = state.rewinder.tick(
                &mut state.emulator,
                &mut state.renderer,
                &state.emulator_config,
            )
        {
            let _ = state.error_sender.send(err.into());
            return;
        }

        if let Some(debugger_process) = &mut state.debugger_process
            && let Err(err) = debugger_process.run(&mut state.emulator)
        {
            log::error!("Error updating debugger in runner thread: {err}");
        }

        if !should_run_emulator {
            // Don't spin loop when the emulator is paused or rewinding
            thread::sleep(Duration::from_millis(1));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommandEffect {
    None,
    Terminate,
}

#[derive(Debug, Error)]
enum CommandError {
    #[error("Error reloading config: {0}")]
    ReloadConfig(#[source] NativeEmulatorError),
    #[error("Error rendering frame: {0}")]
    Render(#[from] ThreadedRendererError),
    #[error("Lost connection to main thread")]
    LostConnection,
}

fn handle_commands<Emulator: EmulatorTrait>(
    state: &mut RunnerThreadState<Emulator>,
) -> Result<CommandEffect, CommandError> {
    loop {
        match state.command_receiver.try_recv() {
            Ok(command) => match handle_command(state, command) {
                Ok(CommandEffect::None) => {}
                other => return other,
            },
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => return Err(CommandError::LostConnection),
        }
    }

    try_recv_save_state_responses(state)?;

    Ok(CommandEffect::None)
}

fn handle_command<Emulator: EmulatorTrait>(
    state: &mut RunnerThreadState<Emulator>,
    command: RunnerCommand<Emulator>,
) -> Result<CommandEffect, CommandError> {
    match command {
        RunnerCommand::Terminate => {
            return Ok(CommandEffect::Terminate);
        }
        RunnerCommand::SoftReset => {
            state.emulator.soft_reset();
        }
        RunnerCommand::HardReset => {
            state.emulator.hard_reset(&mut state.save_writer);
        }
        RunnerCommand::ChangeDisc(path) => {
            change_disc(state, path)?;
        }
        RunnerCommand::RemoveDisc => {
            remove_disc(state)?;
        }
        RunnerCommand::StepFrame => {
            state.step_frame = true;
        }
        RunnerCommand::FastForward { enabled: true } => {
            state.audio_output.set_speed_multiplier(state.common_config.fast_forward_multiplier);
            state.rewinder.set_speed_multiplier(state.common_config.fast_forward_multiplier);
        }
        RunnerCommand::FastForward { enabled: false } => {
            state.audio_output.set_speed_multiplier(1);
            state.rewinder.set_speed_multiplier(1);
        }
        RunnerCommand::Rewind { enabled: true } => {
            state.rewinder.start_rewinding();
        }
        RunnerCommand::Rewind { enabled: false } => {
            state.rewinder.stop_rewinding();
        }
        RunnerCommand::SaveState { slot } => {
            save_state(state, slot)?;
        }
        RunnerCommand::LoadState { slot } => {
            load_state(state, slot)?;
        }
        RunnerCommand::ReloadConfig(configs) => {
            state.reload_configs(configs.0, configs.1).map_err(CommandError::ReloadConfig)?;
        }
        RunnerCommand::StartDebugger(debugger_process) => {
            state.debugger_process = Some(debugger_process);
        }
        RunnerCommand::StopDebugger => {
            state.debugger_process = None;
        }
    }

    Ok(CommandEffect::None)
}

pub(crate) type RunTillNextErr<Emulator> = <Emulator as EmulatorTrait>::Err<
    <ThreadedRenderer as Renderer>::Err,
    <SdlAudioOutput as AudioOutput>::Err,
    <FsSaveWriter as SaveWriter>::Err,
>;

fn run_till_next_frame<Emulator: EmulatorTrait>(
    state: &mut RunnerThreadState<Emulator>,
) -> Result<(), RunTillNextErr<Emulator>> {
    match &mut state.debugger_process {
        Some(debugger_process) => debugger_process.run_emulator_till_next_frame(
            &mut state.emulator,
            &mut state.renderer,
            &mut state.audio_output,
            &mut state.input_poller,
            &mut state.save_writer,
        ),
        None => {
            while state.emulator.tick(
                &mut state.renderer,
                &mut state.audio_output,
                &mut state.input_poller,
                &mut state.save_writer,
            )? != TickEffect::FrameRendered
            {}

            Ok(())
        }
    }
}

fn save_state<Emulator: EmulatorTrait>(
    state: &mut RunnerThreadState<Emulator>,
    slot: usize,
) -> Result<(), CommandError> {
    if state
        .state_saver_thread
        .send_save_request(
            &state.emulator,
            &state.save_state_paths,
            slot,
            Arc::clone(&state.save_state_metadata),
        )
        .is_err()
    {
        log::error!("Lost connection to state saver thread; this is probably a bug");
        return state
            .response_sender
            .send(RunnerCommandResponse::SaveStateFailed {
                slot,
                err: NativeEmulatorError::LostRunnerConnection,
            })
            .map_err(|_| CommandError::LostConnection);
    }

    Ok(())
}

fn try_recv_save_state_responses<Emulator: EmulatorTrait>(
    state: &mut RunnerThreadState<Emulator>,
) -> Result<(), CommandError> {
    while let Some(result) = state.state_saver_thread.try_recv_save_response() {
        match result {
            Ok(response) => {
                state
                    .response_sender
                    .send(RunnerCommandResponse::SaveStateSucceeded { slot: response.slot })
                    .map_err(|_| CommandError::LostConnection)?;
            }
            Err((err, response)) => {
                state
                    .response_sender
                    .send(RunnerCommandResponse::SaveStateFailed { slot: response.slot, err })
                    .map_err(|_| CommandError::LostConnection)?;
            }
        }
    }

    Ok(())
}

fn load_state<Emulator: EmulatorTrait>(
    state: &mut RunnerThreadState<Emulator>,
    slot: usize,
) -> Result<(), CommandError> {
    let result =
        state::load(&mut state.emulator, &state.emulator_config, &state.save_state_paths, slot);

    let message = match result {
        Ok(()) => RunnerCommandResponse::LoadStateSucceeded { slot },
        Err(err) => RunnerCommandResponse::LoadStateFailed { slot, err },
    };

    state.response_sender.send(message).map_err(|_| CommandError::LostConnection)
}

fn change_disc<Emulator: EmulatorTrait>(
    state: &mut RunnerThreadState<Emulator>,
    path: PathBuf,
) -> Result<(), CommandError> {
    let result = (state.change_disc_fn)(&mut state.emulator, &path, &state.emulator_config);

    if result.is_ok() {
        state.rom_path.clone_from(&path);

        if let Err(err) = state.update_save_paths() {
            log::error!("Error updating save paths after disc change: {err}");
        }
    }

    let message = match result {
        Ok(window_title) => RunnerCommandResponse::ChangeDiscSucceeded { window_title },
        Err(err) => RunnerCommandResponse::ChangeDiscFailed(err),
    };

    state.response_sender.send(message).map_err(|_| CommandError::LostConnection)
}

fn remove_disc<Emulator: EmulatorTrait>(
    state: &mut RunnerThreadState<Emulator>,
) -> Result<(), CommandError> {
    let window_title = (state.remove_disc_fn)(&mut state.emulator);

    state
        .response_sender
        .send(RunnerCommandResponse::ChangeDiscSucceeded { window_title })
        .map_err(|_| CommandError::LostConnection)
}
