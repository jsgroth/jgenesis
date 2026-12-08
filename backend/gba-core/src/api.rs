//! GBA emulator public interface and main loop

pub mod debug;

use crate::apu::Apu;
use crate::bus::{Bus, BusState};
use crate::cartridge::Cartridge;
use crate::dma::DmaState;
use crate::input::InputState;
use crate::interrupts::InterruptRegisters;
use crate::memory::Memory;
use crate::ppu;
use crate::ppu::Ppu;
use crate::prefetch::GamePakPrefetcher;
use crate::scheduler::{Scheduler, SchedulerEvent};
use crate::sio::SerialPort;
use crate::timers::Timers;
use arm7tdmi_emu::bus::BusInterface;
use arm7tdmi_emu::{Arm7Tdmi, Arm7TdmiResetArgs, CpuMode};
use bincode::{Decode, Encode};
use gba_config::{GbaAspectRatio, GbaAudioInterpolation, GbaButton, GbaInputs, GbaSaveMemory};
use jgenesis_common::frontend::{
    AudioOutput, Color, ColorCorrection, EmulatorConfigTrait, EmulatorTrait, FrameTiming,
    GamepadFeatures, InputPoller, PartialClone, RenderFrameOptions, Renderer, SaveWriter,
    SuggestedWindowSize, TickEffect, TickResult,
};
use jgenesis_proc_macros::ConfigDisplay;
use std::fmt::{Debug, Display};
use thiserror::Error;

// Roughly 59.73 fps
const TARGET_FPS: f64 =
    (crate::GBA_CLOCK_SPEED as f64) / (ppu::LINES_PER_FRAME as f64) / (ppu::DOTS_PER_LINE as f64);

#[derive(Debug, Clone, Copy, Encode, Decode, ConfigDisplay)]
pub struct GbaAudioConfig {
    pub audio_interpolation: GbaAudioInterpolation,
    pub psg_low_pass: bool,
    pub pulse_1_enabled: bool,
    pub pulse_2_enabled: bool,
    pub wavetable_enabled: bool,
    pub noise_enabled: bool,
    pub pcm_a_enabled: bool,
    pub pcm_b_enabled: bool,
}

impl Default for GbaAudioConfig {
    fn default() -> Self {
        Self {
            audio_interpolation: GbaAudioInterpolation::default(),
            psg_low_pass: false,
            pulse_1_enabled: true,
            pulse_2_enabled: true,
            wavetable_enabled: true,
            noise_enabled: true,
            pcm_a_enabled: true,
            pcm_b_enabled: true,
        }
    }
}

impl GbaAudioConfig {
    pub(crate) fn psg_channels_enabled(self) -> [bool; 4] {
        [self.pulse_1_enabled, self.pulse_2_enabled, self.wavetable_enabled, self.noise_enabled]
    }

    pub(crate) fn pcm_channels_enabled(self) -> [bool; 2] {
        [self.pcm_a_enabled, self.pcm_b_enabled]
    }
}

#[derive(Debug, Clone, Copy, Default, Encode, Decode, ConfigDisplay)]
pub struct GbaEmulatorConfig {
    pub skip_bios_animation: bool,
    pub aspect_ratio: GbaAspectRatio,
    pub color_correction: ColorCorrection,
    pub frame_blending: bool,
    pub forced_save_memory_type: Option<GbaSaveMemory>,
    pub allow_opposing_joypad_directions: bool,
    #[cfg_display(indent_nested)]
    pub audio: GbaAudioConfig,
}

impl GbaEmulatorConfig {
    fn render_options(&self) -> RenderFrameOptions {
        RenderFrameOptions {
            pixel_aspect_ratio: self.aspect_ratio.to_pixel_aspect_ratio(),
            color_correction: self.color_correction,
            frame_blending: self.frame_blending,
            ..RenderFrameOptions::default()
        }
    }
}

#[derive(Debug, Clone, Default, Encode, Decode)]
struct StoppedState {
    stopped_last_tick: bool,
    render_counter: u64,
    audio_output_counter: u64,
    output_frequency: u64,
    cycles_remaining: Option<u64>,
}

#[derive(Debug, Error)]
pub enum GbaLoadError {
    #[error("Invalid BIOS ROM; expected length of {expected} bytes, was {actual} bytes")]
    InvalidBiosLength { expected: usize, actual: usize },
}

#[derive(Debug, Error)]
pub enum GbaError<RErr, AErr, SErr> {
    #[error("Error rendering video output: {0}")]
    Render(RErr),
    #[error("Error outputting audio samples: {0}")]
    Audio(AErr),
    #[error("Error persisting save file: {0}")]
    SaveWrite(SErr),
}

#[derive(Debug, PartialClone, Encode, Decode)]
pub struct GameBoyAdvanceEmulator {
    cpu: Arm7Tdmi<Bus>,
    #[partial_clone(partial)]
    bus: Bus,
    config: GbaEmulatorConfig,
    last_apu_sync_cycles: u64,
    frame_count: u64,
    stop_state: StoppedState,
    last_inputs: GbaInputs,
}

impl GameBoyAdvanceEmulator {
    /// # Errors
    ///
    /// Returns an error if emulator initialization fails, e.g. because the BIOS ROM is invalid.
    pub fn create<S: SaveWriter>(
        rom: Vec<u8>,
        bios_rom: Vec<u8>,
        config: GbaEmulatorConfig,
        save_writer: &mut S,
    ) -> Result<Self, GbaLoadError> {
        let initial_save = save_writer.load_bytes("sav").ok();
        let initial_rtc = save_writer.load_serialized("rtc").ok();

        let memory = Memory::new(bios_rom, config)?;
        let cartridge =
            Cartridge::new(rom, initial_save, initial_rtc, config.forced_save_memory_type);

        let mut cpu = Arm7Tdmi::new();
        let mut bus = Bus {
            ppu: Ppu::new(config.skip_bios_animation),
            apu: Apu::new(config.audio),
            memory,
            cartridge,
            prefetch: GamePakPrefetcher::new(),
            dma: DmaState::new(),
            timers: Timers::new(),
            interrupts: InterruptRegisters::new(),
            sio: SerialPort::new(),
            inputs: InputState::new(&config),
            state: BusState::new(),
            scheduler: Scheduler::new(),
        };

        if !config.skip_bios_animation {
            cpu.reset(&mut bus);
        } else {
            // Based on values that the GBA BIOS sets
            cpu.manual_reset(
                Arm7TdmiResetArgs {
                    pc: 0x8000000,
                    sp_usr: 0x3007F00,
                    sp_svc: 0x3007FE0,
                    sp_irq: 0x3007FA0,
                    sp_fiq: 0,
                    mode: CpuMode::System,
                },
                &mut bus,
            );
        }

        // Schedule initial PPU event to guarantee that PPU starts running even if never accessed
        bus.scheduler.insert_or_update(SchedulerEvent::PpuEvent, ppu::DOTS_PER_LINE.into());

        Ok(Self {
            cpu,
            bus,
            config,
            last_apu_sync_cycles: 0,
            frame_count: 0,
            stop_state: StoppedState::default(),
            last_inputs: GbaInputs::default(),
        })
    }

    #[must_use]
    pub fn has_save_memory(&self) -> bool {
        self.bus.cartridge.rw_memory().is_some()
    }

    fn drain_apu<A: AudioOutput>(&mut self, audio_output: &mut A) -> Result<(), A::Err> {
        self.bus.apu.step_to(self.bus.state.cycles);
        self.bus.apu.drain_audio_output(audio_output)?;

        self.last_apu_sync_cycles = self.bus.state.cycles;

        Ok(())
    }

    fn tick_stopped<R: Renderer, A: AudioOutput, S: SaveWriter>(
        &mut self,
        renderer: &mut R,
        audio_output: &mut A,
    ) -> TickResult<GbaError<R::Err, A::Err, S::Err>> {
        // Arbitrarily advance by the equivalent of 2048 clock cycles
        const INCREMENT: u64 = 2048;

        const CYCLES_PER_FRAME: u64 = (ppu::LINES_PER_FRAME * ppu::DOTS_PER_LINE) as u64;

        // Actual hardware turns off the screen in stop mode; emulate this by displaying solid white
        const BLANK_FRAME: &[Color] = &[Color::rgb(255, 255, 255); ppu::FRAME_BUFFER_LEN];

        if !self.stop_state.stopped_last_tick {
            self.stop_state.stopped_last_tick = true;
            self.stop_state.render_counter = 0;
            self.stop_state.audio_output_counter = 0;
            self.stop_state.cycles_remaining = None;
        }

        // Output constant 0s for audio
        self.stop_state.audio_output_counter += INCREMENT * self.stop_state.output_frequency;
        while self.stop_state.audio_output_counter >= crate::GBA_CLOCK_SPEED {
            self.stop_state.audio_output_counter -= crate::GBA_CLOCK_SPEED;
            audio_output.push_sample(0.0, 0.0).map_err(GbaError::Audio)?;
        }

        let mut tick_effect = TickEffect::None;

        // Repeatedly render a blank frame
        self.stop_state.render_counter += INCREMENT;
        while self.stop_state.render_counter >= CYCLES_PER_FRAME {
            self.stop_state.render_counter -= CYCLES_PER_FRAME;
            renderer
                .render_frame(
                    BLANK_FRAME,
                    ppu::FRAME_SIZE,
                    FrameTiming::from_average_fps(TARGET_FPS),
                    self.config.render_options(),
                )
                .map_err(GbaError::Render)?;
            tick_effect = TickEffect::FrameRendered;
        }

        match &mut self.stop_state.cycles_remaining {
            Some(cycles_remaining) => {
                *cycles_remaining = cycles_remaining.saturating_sub(INCREMENT);
                if *cycles_remaining == 0 {
                    // Stop has ended
                    self.stop_state.stopped_last_tick = false;
                    self.bus.interrupts.clear_stop();
                }
            }
            None => {
                if self.bus.interrupts.stop_is_ending() {
                    // End stop after roughly 1/8 of a second
                    // Not sure this is accurate, but stop definitely does not end instantly on actual hardware
                    self.stop_state.cycles_remaining = Some(crate::GBA_CLOCK_SPEED / 8);
                }
            }
        }

        Ok(tick_effect)
    }
}

impl EmulatorConfigTrait for GbaEmulatorConfig {}

impl EmulatorTrait for GameBoyAdvanceEmulator {
    type Button = GbaButton;
    type Inputs = GbaInputs;
    type Config = GbaEmulatorConfig;
    type SaveState = Self;

    type Err<
        RErr: Debug + Display + Send + Sync + 'static,
        AErr: Debug + Display + Send + Sync + 'static,
        SErr: Debug + Display + Send + Sync + 'static,
    > = GbaError<RErr, AErr, SErr>;

    #[inline]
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
        S: SaveWriter,
    {
        let inputs = *input_poller.poll();

        if self.bus.interrupts.stopped() {
            // All hardware is stopped
            // Stop can only be broken by a keypad interrupt or a Game Pak interrupt
            self.bus.inputs.update_inputs(inputs, self.bus.state.cycles, &mut self.bus.interrupts);
            self.bus.cartridge.update_rtc_time(self.bus.state.cycles, &mut self.bus.interrupts);

            return self.tick_stopped::<_, _, S>(renderer, audio_output);
        }

        if inputs != self.last_inputs {
            self.bus.inputs.update_inputs(inputs, self.bus.state.cycles, &mut self.bus.interrupts);
            self.bus.cartridge.update_inputs(inputs);

            self.last_inputs = inputs;
        }

        // TODO halt should let the CPU execute for 1 more cycle before halting
        // This is difficult/impossible to implement without being able to suspend CPU execution
        // mid-instruction
        if !self.bus.interrupts.cpu_halted() {
            self.cpu.execute_instruction(&mut self.bus);
        } else {
            self.bus.internal_cycles(1);
            if !self.bus.interrupts.cpu_halted() {
                // 1-cycle delay when CPU unhalts
                self.bus.internal_cycles(1);
            }
        }

        // Forcibly sync the APU roughly once per line
        if self.bus.state.cycles - self.last_apu_sync_cycles >= u64::from(ppu::DOTS_PER_LINE) {
            self.drain_apu(audio_output).map_err(GbaError::Audio)?;
        }

        self.bus.sio.check_for_interrupt(self.bus.state.cycles, &mut self.bus.interrupts);

        if self.bus.ppu.frame_complete() {
            self.bus.ppu.clear_frame_complete();

            self.drain_apu(audio_output).map_err(GbaError::Audio)?;

            if let Some(rumble_intensity) =
                self.bus.cartridge.take_rumble_intensity(self.bus.state.cycles)
            {
                input_poller.set_rumble(rumble_intensity);
            }

            renderer
                .render_frame(
                    self.bus.ppu.frame_buffer(),
                    ppu::FRAME_SIZE,
                    FrameTiming::from_average_fps(TARGET_FPS),
                    self.config.render_options(),
                )
                .map_err(GbaError::Render)?;

            self.bus.cartridge.update_rtc_time(self.bus.state.cycles, &mut self.bus.interrupts);

            if self.bus.cartridge.take_rw_memory_dirty()
                && let Some(rw_memory) = self.bus.cartridge.rw_memory()
            {
                save_writer.persist_bytes("sav", rw_memory).map_err(GbaError::SaveWrite)?;
            }

            self.frame_count += 1;

            if let Some(rtc) = self.bus.cartridge.rtc() {
                // Limit how frequently RTC state is persisted to disk (roughly once per 10 seconds)
                if self.frame_count.is_multiple_of(600) {
                    save_writer.persist_serialized("rtc", rtc).map_err(GbaError::SaveWrite)?;
                }
            }

            return Ok(TickEffect::FrameRendered);
        }

        Ok(TickEffect::None)
    }

    fn force_render<R>(&mut self, renderer: &mut R) -> Result<(), R::Err>
    where
        R: Renderer,
    {
        renderer.render_frame(
            self.bus.ppu.frame_buffer(),
            ppu::FRAME_SIZE,
            FrameTiming::from_average_fps(TARGET_FPS),
            self.config.render_options(),
        )
    }

    fn reload_config(&mut self, config: &Self::Config) {
        self.config = *config;
        self.bus.apu.reload_config(config.audio);
        self.bus.inputs.reload_config(config);
    }

    fn soft_reset(&mut self) {
        log::warn!("GBA does not support soft reset except in software");
    }

    fn hard_reset<S: SaveWriter>(&mut self, save_writer: &mut S) {
        let rom = self.bus.cartridge.take_rom();
        let bios_rom = self.bus.memory.clone_bios_rom();

        *self = Self::create(rom, bios_rom, self.config, save_writer)
            .expect("Emulator creation should never fail during hard reset");
    }

    fn load_state(&mut self, mut state: Self::SaveState) {
        state.bus.cartridge.take_rom_from(&mut self.bus.cartridge);
        *self = state;
    }

    fn to_save_state(&self) -> Self::SaveState {
        self.partial_clone()
    }

    #[inline]
    fn update_audio_output_frequency(&mut self, output_frequency: u64) {
        self.bus.apu.update_output_frequency(output_frequency);
        self.stop_state.output_frequency = output_frequency;
    }

    fn suggested_window_size(&self) -> SuggestedWindowSize {
        // Only GBA aspect ratio options are square pixels and stretched
        SuggestedWindowSize {
            width: ppu::SCREEN_WIDTH.into(),
            height: ppu::SCREEN_HEIGHT.into(),
            fallback_aspect_ratio: self.config.aspect_ratio.to_pixel_aspect_ratio().is_none(),
        }
    }

    fn needed_gamepad_features(&self) -> GamepadFeatures {
        GamepadFeatures {
            accelerometer: self.bus.cartridge.has_accelerometer(),
            gyroscope: self.bus.cartridge.has_gyroscope(),
        }
    }
}
