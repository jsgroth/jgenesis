use gb_config::GbcColorCorrection;
use gb_core::api::GameBoyEmulatorConfig;
use gba_config::GbaColorCorrection;
use gba_core::api::{GbaAudioConfig, GbaEmulatorConfig};
use genesis_config::GenesisEmulatorConfig;
use genesis_config::cheats::GenesisCheats;
use genesis_config::{
    S32XVoidColor, S32XVoidColorType, Sega32XEmulatorConfig, SegaCdEmulatorConfig,
};
use genesis_core::api::GenesisHardware;
use jgenesis_common::frontend::{ColorCorrection, FiniteF32, WindowSize};
use jgenesis_native_config::common::{
    ApplyPatches, ConfigSavePath, HideMouseCursor, PauseEmulator, SavePath,
};
use jgenesis_native_config::input::mappings::PceInputConfig;
use jgenesis_native_config::input::mappings::{
    GameBoyInputConfig, GbaInputConfig, GenesisInputConfig, HotkeyConfig, NesInputConfig,
    SmsGgInputConfig, SnesInputConfig,
};
use jgenesis_native_config::input::{AccelerometerControl, GyroControl};
use jgenesis_native_config::{AppConfig, EguiTheme};
use jgenesis_proc_macros::ConfigDisplay;
use jgenesis_renderer::config::{PreprocessShader, PrescaleMode, RendererConfig};
use nes_core::api::NesEmulatorConfig;
use pce_core::api::PceEmulatorConfig;
use smsgg_config::cheats::SmsGgCheats;
use smsgg_core::{SmsGgEmulatorConfig, SmsGgHardware};
use snes_core::api::{CoprocessorRomFn, CoprocessorRoms, SnesEmulatorConfig};
use std::fs;
use std::num::{NonZeroU8, NonZeroU32};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct GamePaths {
    // Path opened from disk, possibly a playlist (e.g. M3U)
    pub open_path: PathBuf,
    // Paths to use when launching the emulator
    pub emu_load_path: PathBuf,
    pub emu_load_secondary_paths: Vec<PathBuf>,
    pub disc_change_options: Vec<(String, PathBuf)>,
}

impl GamePaths {
    pub const EMPTY: Self = Self {
        open_path: PathBuf::new(),
        emu_load_path: PathBuf::new(),
        emu_load_secondary_paths: Vec::new(),
        disc_change_options: Vec::new(),
    };
}

#[derive(Debug, Clone, ConfigDisplay)]
pub struct CommonConfig {
    #[cfg_display(path)]
    pub rom_file_path: PathBuf,
    #[cfg_display(path)]
    pub override_save_path: Option<PathBuf>,
    #[cfg_display(path)]
    pub secondary_file_paths: Vec<PathBuf>,
    pub mute_audio: bool,
    pub audio_output_frequency: u64,
    pub audio_sync: bool,
    pub audio_dynamic_resampling_ratio: bool,
    pub audio_buffer_size: u32,
    pub audio_hardware_queue_size: u32,
    pub audio_gain_db: f64,
    pub save_path: SavePath,
    pub state_path: SavePath,
    pub apply_patches: ApplyPatches,
    #[cfg_display(debug_fmt)]
    pub forced_window_size: Option<WindowSize>,
    pub auto_resize_window: bool,
    #[cfg_display(indent_nested)]
    pub renderer_config: RendererConfig,
    pub fast_forward_multiplier: u64,
    pub rewind_buffer_length_seconds: u64,
    pub turbo_frame_interval: NonZeroU32,
    pub load_recent_state_at_launch: bool,
    pub launch_in_fullscreen: bool,
    pub borderless_window: bool,
    pub initial_window_size: NonZeroU8,
    pub axis_deadzone: i16,
    pub rumble_enabled: bool,
    pub accelerometer_control: AccelerometerControl,
    pub invert_accelerometer_axes: bool,
    pub gyro_control: GyroControl,
    pub gyro_sensitivity: f32,
    pub invert_gyro_joy_axis: bool,
    #[cfg_display(indent_nested)]
    pub hotkey_config: HotkeyConfig,
    pub pause_emulator: PauseEmulator,
    pub hide_mouse_cursor: HideMouseCursor,
    pub egui_theme: EguiTheme,
}

#[derive(Debug, Clone, ConfigDisplay)]
pub struct SmsGgConfig {
    #[cfg_display(indent_nested)]
    pub common: CommonConfig,
    #[cfg_display(indent_nested)]
    pub inputs: SmsGgInputConfig,
    #[cfg_display(debug_fmt)]
    pub hardware: Option<SmsGgHardware>,
    #[cfg_display(indent_nested)]
    pub emulator_config: SmsGgEmulatorConfig,
    pub sms_boot_from_bios: bool,
    pub gg_boot_from_bios: bool,
    pub run_without_cartridge: bool,
    #[cfg_display(path)]
    pub sms_bios_path: Option<PathBuf>,
    #[cfg_display(path)]
    pub gg_bios_path: Option<PathBuf>,
}

#[derive(Debug, Clone, ConfigDisplay)]
pub struct GenesisConfig {
    #[cfg_display(indent_nested)]
    pub common: CommonConfig,
    #[cfg_display(indent_nested)]
    pub inputs: GenesisInputConfig,
    pub hardware: GenesisHardware,
    #[cfg_display(indent_nested)]
    pub emulator_config: GenesisEmulatorConfig,
    #[cfg_display(path)]
    pub scd_us_bios_path: Option<PathBuf>,
    #[cfg_display(path)]
    pub scd_eu_bios_path: Option<PathBuf>,
    #[cfg_display(path)]
    pub scd_jp_bios_path: Option<PathBuf>,
    pub scd_per_region_bios: bool,
    pub scd_run_without_disc: bool,
}

#[derive(Debug, Clone, ConfigDisplay)]
pub struct SegaCdConfig {
    #[cfg_display(indent_nested)]
    pub genesis: GenesisConfig,
    #[cfg_display(indent_nested)]
    pub emulator_config: SegaCdEmulatorConfig,
    #[cfg_display(path)]
    pub bios_file_path: Option<PathBuf>,
    #[cfg_display(path)]
    pub eu_bios_file_path: Option<PathBuf>,
    #[cfg_display(path)]
    pub jp_bios_file_path: Option<PathBuf>,
    pub per_region_bios: bool,
    pub run_without_disc: bool,
}

#[derive(Debug, Clone, ConfigDisplay)]
pub struct Sega32XConfig {
    #[cfg_display(indent_nested)]
    pub genesis: GenesisConfig,
    #[cfg_display(indent_nested)]
    pub emulator_config: Sega32XEmulatorConfig,
}

#[derive(Debug, Clone, ConfigDisplay)]
pub struct NesConfig {
    #[cfg_display(indent_nested)]
    pub common: CommonConfig,
    #[cfg_display(indent_nested)]
    pub inputs: NesInputConfig,
    #[cfg_display(indent_nested)]
    pub emulator_config: NesEmulatorConfig,
}

#[derive(Debug, Clone, ConfigDisplay)]
pub struct SnesConfig {
    #[cfg_display(indent_nested)]
    pub common: CommonConfig,
    #[cfg_display(indent_nested)]
    pub inputs: SnesInputConfig,
    #[cfg_display(indent_nested)]
    pub emulator_config: SnesEmulatorConfig,
    #[cfg_display(path)]
    pub dsp1_rom_path: Option<PathBuf>,
    #[cfg_display(path)]
    pub dsp2_rom_path: Option<PathBuf>,
    #[cfg_display(path)]
    pub dsp3_rom_path: Option<PathBuf>,
    #[cfg_display(path)]
    pub dsp4_rom_path: Option<PathBuf>,
    #[cfg_display(path)]
    pub st010_rom_path: Option<PathBuf>,
    #[cfg_display(path)]
    pub st011_rom_path: Option<PathBuf>,
    #[cfg_display(path)]
    pub st018_rom_path: Option<PathBuf>,
}

impl SnesConfig {
    pub(crate) fn to_coprocessor_roms(&self) -> CoprocessorRoms {
        let dsp1 = self.dsp1_rom_path.clone().map(coprocessor_read_fn);
        let dsp2 = self.dsp2_rom_path.clone().map(coprocessor_read_fn);
        let dsp3 = self.dsp3_rom_path.clone().map(coprocessor_read_fn);
        let dsp4 = self.dsp4_rom_path.clone().map(coprocessor_read_fn);
        let st010 = self.st010_rom_path.clone().map(coprocessor_read_fn);
        let st011 = self.st011_rom_path.clone().map(coprocessor_read_fn);
        let st018 = self.st018_rom_path.clone().map(coprocessor_read_fn);

        CoprocessorRoms { dsp1, dsp2, dsp3, dsp4, st010, st011, st018 }
    }
}

fn coprocessor_read_fn(path: PathBuf) -> Box<CoprocessorRomFn> {
    Box::new(move || fs::read(&path).map_err(|err| (err, path.display().to_string())))
}

#[derive(Debug, Clone, ConfigDisplay)]
pub struct GameBoyConfig {
    #[cfg_display(indent_nested)]
    pub common: CommonConfig,
    #[cfg_display(indent_nested)]
    pub inputs: GameBoyInputConfig,
    #[cfg_display(indent_nested)]
    pub emulator_config: GameBoyEmulatorConfig,
    pub dmg_boot_rom: bool,
    pub cgb_boot_rom: bool,
    #[cfg_display(path)]
    pub dmg_boot_rom_path: Option<PathBuf>,
    #[cfg_display(path)]
    pub cgb_boot_rom_path: Option<PathBuf>,
}

#[derive(Debug, Clone, ConfigDisplay)]
pub struct GameBoyAdvanceConfig {
    #[cfg_display(indent_nested)]
    pub common: CommonConfig,
    #[cfg_display(indent_nested)]
    pub inputs: GbaInputConfig,
    #[cfg_display(indent_nested)]
    pub emulator_config: GbaEmulatorConfig,
    #[cfg_display(path)]
    pub bios_path: Option<PathBuf>,
    pub solar_brightness_step: u8,
    pub solar_min_brightness: u8,
    pub solar_max_brightness: u8,
}

#[derive(Debug, Clone, ConfigDisplay)]
pub struct PcEngineConfig {
    #[cfg_display(indent_nested)]
    pub common: CommonConfig,
    #[cfg_display(indent_nested)]
    pub inputs: PceInputConfig,
    #[cfg_display(indent_nested)]
    pub emulator_config: PceEmulatorConfig,
    #[cfg_display(path)]
    pub cd_bios_path: Option<PathBuf>,
}

pub trait AppConfigExt {
    #[must_use]
    fn common_config(&self, paths: GamePaths) -> CommonConfig;

    #[must_use]
    fn genesis_config(
        &self,
        paths: GamePaths,
        hardware: Option<GenesisHardware>,
        cheats: &GenesisCheats,
    ) -> Box<GenesisConfig>;

    #[must_use]
    fn smsgg_config(
        &self,
        paths: GamePaths,
        hardware: Option<SmsGgHardware>,
        cheats: &SmsGgCheats,
    ) -> Box<SmsGgConfig>;

    #[must_use]
    fn nes_config(&self, paths: GamePaths) -> Box<NesConfig>;

    #[must_use]
    fn snes_config(&self, paths: GamePaths) -> Box<SnesConfig>;

    #[must_use]
    fn gb_config(&self, paths: GamePaths) -> Box<GameBoyConfig>;

    #[must_use]
    fn gba_config(&self, paths: GamePaths) -> Box<GameBoyAdvanceConfig>;

    #[must_use]
    fn pce_config(&self, paths: GamePaths) -> Box<PcEngineConfig>;
}

impl AppConfigExt for AppConfig {
    fn common_config(&self, paths: GamePaths) -> CommonConfig {
        fn save_path(path: ConfigSavePath, custom_path: &Path) -> SavePath {
            match path {
                ConfigSavePath::RomFolder => SavePath::RomFolder,
                ConfigSavePath::EmulatorFolder => SavePath::EmulatorFolder,
                ConfigSavePath::Custom => SavePath::Custom(custom_path.into()),
            }
        }

        let override_save_path =
            (paths.open_path != paths.emu_load_path).then_some(paths.open_path);

        CommonConfig {
            rom_file_path: paths.emu_load_path,
            override_save_path,
            secondary_file_paths: paths.emu_load_secondary_paths,
            mute_audio: self.common.mute_audio,
            audio_output_frequency: self.common.audio_output_frequency,
            audio_sync: self.common.audio_sync,
            audio_dynamic_resampling_ratio: self.common.audio_dynamic_resampling_ratio,
            audio_buffer_size: self.common.audio_buffer_size,
            audio_hardware_queue_size: self.common.audio_hardware_queue_size,
            audio_gain_db: self.common.audio_gain_db,
            save_path: save_path(self.common.save_path, &self.common.custom_save_path),
            state_path: save_path(self.common.state_path, &self.common.custom_state_path),
            apply_patches: if self.common.apply_patches {
                ApplyPatches::Yes
            } else {
                ApplyPatches::No
            },
            forced_window_size: self.common.window_size(),
            auto_resize_window: self.common.auto_resize_window,
            renderer_config: RendererConfig {
                wgpu_backend: self.common.wgpu_backend,
                wgpu_power_preference: self.common.wgpu_power_preference,
                vsync_mode: self.common.vsync_mode,
                frame_time_sync: self.common.frame_time_sync,
                prescale_mode: if self.common.auto_prescale {
                    PrescaleMode::Auto
                } else {
                    PrescaleMode::Manual {
                        width: self.common.prescale_width,
                        height: self.common.prescale_height,
                    }
                },
                scanlines_enabled: self.common.scanlines_enabled,
                scanlines_brightness: self.common.scanlines_brightness,
                force_integer_height_scaling: self.common.force_integer_height_scaling,
                filter_mode: self.common.filter_mode,
                supersample_minification: self.common.supersample_minification,
                preprocess_shader: self.common.preprocess_shader,
                anti_dither_shader: self.common.anti_dither_shader,
                frame_rotation: self.common.frame_rotation,
                ntsc_config: self.common.ntsc,
            },
            fast_forward_multiplier: self.common.fast_forward_multiplier,
            rewind_buffer_length_seconds: self.common.rewind_buffer_length_seconds,
            turbo_frame_interval: self.common.turbo_frame_interval,
            load_recent_state_at_launch: self.common.load_recent_state_at_launch,
            launch_in_fullscreen: self.common.launch_in_fullscreen,
            borderless_window: self.common.borderless_window,
            initial_window_size: self.common.initial_window_size,
            axis_deadzone: self.input.axis_deadzone,
            rumble_enabled: self.input.rumble_enabled,
            accelerometer_control: self.input.accelerometer_control(),
            invert_accelerometer_axes: self.input.invert_accelerometer_axes,
            gyro_control: self.input.gyro_control(),
            gyro_sensitivity: self.input.gyro_sensitivity,
            invert_gyro_joy_axis: self.input.invert_gyro_joy_axis,
            hotkey_config: self.input.hotkeys.clone(),
            pause_emulator: self.common.pause_emulator,
            hide_mouse_cursor: self.common.hide_mouse_cursor,
            egui_theme: self.egui_theme,
        }
    }

    fn genesis_config(
        &self,
        paths: GamePaths,
        hardware: Option<GenesisHardware>,
        cheats: &GenesisCheats,
    ) -> Box<GenesisConfig> {
        Box::new(GenesisConfig {
            common: self.common_config(paths),
            inputs: self.input.genesis.clone(),
            hardware: hardware.unwrap_or(GenesisHardware::Standalone),
            emulator_config: GenesisEmulatorConfig {
                sega_cd: SegaCdEmulatorConfig {
                    pcm_interpolation: self.sega_cd.pcm_interpolation,
                    enable_ram_cartridge: self.sega_cd.enable_ram_cartridge,
                    load_disc_into_ram: self.sega_cd.load_disc_into_ram,
                    disc_drive_speed: self.sega_cd.disc_drive_speed,
                    sub_cpu_divider: self.sega_cd.sub_cpu_divider,
                    render_green_led: self.sega_cd.render_green_led,
                    render_red_led: self.sega_cd.render_red_led,
                    hide_leds_when_off: self.sega_cd.hide_leds_when_off,
                    led_opacity: FiniteF32::try_from(self.sega_cd.led_opacity)
                        .unwrap_or(FiniteF32::ONE),
                    pcm_lpf_enabled: self.sega_cd.pcm_lpf_enabled,
                    pcm_lpf_cutoff: self.sega_cd.pcm_lpf_cutoff,
                    apply_genesis_lpf_to_pcm: self.sega_cd.apply_genesis_lpf_to_pcm,
                    apply_genesis_lpf_to_cd_da: self.sega_cd.apply_genesis_lpf_to_cd_da,
                    pcm_enabled: self.sega_cd.pcm_enabled,
                    cd_audio_enabled: self.sega_cd.cd_audio_enabled,
                    pcm_volume_adjustment_db: self.sega_cd.pcm_volume_adjustment_db,
                    cd_volume_adjustment_db: self.sega_cd.cd_volume_adjustment_db,
                },
                sega_32x: Sega32XEmulatorConfig {
                    sh2_clock_multiplier: self.sega_32x.sh2_clock_multiplier,
                    video_out: self.sega_32x.video_out,
                    darken_genesis_colors: self.sega_32x.darken_genesis_colors,
                    color_tint: self.sega_32x.color_tint,
                    show_high_priority: self.sega_32x.show_high_priority,
                    show_low_priority: self.sega_32x.show_low_priority,
                    void_color: match self.sega_32x.void_color_type {
                        S32XVoidColorType::PaletteRam => {
                            S32XVoidColor::PaletteRam { idx: self.sega_32x.void_palette_index }
                        }
                        S32XVoidColorType::Direct => {
                            let [r, g, b] = self.sega_32x.void_direct;
                            S32XVoidColor::Direct { r, g, b, a: self.sega_32x.void_direct_priority }
                        }
                    },
                    apply_genesis_lpf_to_pwm: self.sega_32x.apply_genesis_lpf_to_pwm,
                    pwm_resampling: self.sega_32x.pwm_resampling,
                    pwm_enabled: self.sega_32x.pwm_enabled,
                    pwm_volume_adjustment_db: self.sega_32x.pwm_volume_adjustment_db,
                },
                forced_region: self.genesis.forced_region,
                pretend_to_be_region: self.genesis.pretend_to_be_region,
                allow_opposing_joypad_directions: self.genesis.allow_opposing_joypad_directions,
                mega_mouse_sensitivity: self.genesis.mega_mouse_sensitivity,
                auto_3_button_mode: self.genesis.auto_3_button_mode,
                aspect_ratio: self.genesis.aspect_ratio,
                force_square_pixels_in_h40: self.genesis.force_square_pixels_in_h40,
                anamorphic_widescreen: self.genesis.anamorphic_widescreen,
                adjust_aspect_ratio_in_2x_resolution: self
                    .genesis
                    .adjust_aspect_ratio_in_2x_resolution,
                remove_sprite_limits: self.genesis.remove_sprite_limits,
                m68k_clock_divider: self.genesis.m68k_clock_divider,
                non_linear_color_scale: self.genesis.non_linear_color_scale,
                deinterlace: self.genesis.deinterlace,
                render_vertical_border: self.genesis.render_vertical_border,
                render_horizontal_border: self.genesis.render_horizontal_border,
                plane_a_enabled: self.genesis.plane_a_enabled,
                plane_b_enabled: self.genesis.plane_b_enabled,
                sprites_enabled: self.genesis.sprites_enabled,
                window_enabled: self.genesis.window_enabled,
                quantize_ym2612_output: self.genesis.quantize_ym2612_output,
                emulate_ym2612_ladder_effect: self.genesis.emulate_ym2612_ladder_effect,
                opn2_busy_behavior: self.genesis.opn2_busy_behavior,
                genesis_lpf_enabled: self.genesis.genesis_lpf_enabled,
                genesis_lpf_cutoff: self.genesis.genesis_lpf_cutoff,
                ym2612_2nd_lpf_enabled: self.genesis.ym2612_2nd_lpf_enabled,
                ym2612_2nd_lpf_cutoff: self.genesis.ym2612_2nd_lpf_cutoff,
                ym2612_channels_enabled: self.genesis.ym2612_channels_enabled,
                psg_channels_enabled: self.genesis.psg_channels_enabled,
                ym2612_enabled: self.genesis.ym2612_enabled,
                psg_enabled: self.genesis.psg_enabled,
                ym2612_volume_adjustment_db: self.genesis.ym2612_volume_adjustment_db,
                psg_volume_adjustment_db: self.genesis.psg_volume_adjustment_db,
                cheat_codes: cheats.to_memory_override_vec(),
            },
            scd_us_bios_path: self.sega_cd.bios_path.clone(),
            scd_eu_bios_path: self.sega_cd.eu_bios_path.clone(),
            scd_jp_bios_path: self.sega_cd.jp_bios_path.clone(),
            scd_per_region_bios: self.sega_cd.per_region_bios,
            scd_run_without_disc: false,
        })
    }

    fn smsgg_config(
        &self,
        paths: GamePaths,
        hardware: Option<SmsGgHardware>,
        cheats: &SmsGgCheats,
    ) -> Box<SmsGgConfig> {
        Box::new(SmsGgConfig {
            common: self.common_config(paths),
            inputs: self.input.smsgg.clone(),
            hardware,
            emulator_config: SmsGgEmulatorConfig {
                sms_timing_mode: self.smsgg.sms_timing_mode,
                sms_model: self.smsgg.sms_model,
                forced_psg_version: self.smsgg.psg_version,
                remove_sprite_limit: self.smsgg.remove_sprite_limit,
                sms_aspect_ratio: self.smsgg.sms_aspect_ratio,
                gg_aspect_ratio: self.smsgg.gg_aspect_ratio,
                forced_region: self.smsgg.forced_region,
                sms_crop_vertical_border: self.smsgg.sms_crop_vertical_border,
                sms_crop_left_border: self.smsgg.sms_crop_left_border,
                gg_frame_blending: self.smsgg.gg_frame_blending,
                gg_use_sms_resolution: self.smsgg.gg_use_sms_resolution,
                psg_channels_enabled: self.smsgg.psg_channels_enabled,
                fm_sound_unit_enabled: self.smsgg.fm_sound_unit_enabled,
                z80_divider: self.smsgg.z80_divider,
                allow_opposing_joypad_directions: self.smsgg.allow_opposing_joypad_directions,
                cheat_codes: cheats.to_memory_override_vec(),
            },
            sms_boot_from_bios: self.smsgg.sms_boot_from_bios,
            gg_boot_from_bios: self.smsgg.gg_boot_from_bios,
            run_without_cartridge: false,
            sms_bios_path: self.smsgg.sms_bios_path.clone(),
            gg_bios_path: self.smsgg.gg_bios_path.clone(),
        })
    }

    fn nes_config(&self, paths: GamePaths) -> Box<NesConfig> {
        Box::new(NesConfig {
            common: self.common_config(paths),
            inputs: self.input.nes.clone(),
            emulator_config: NesEmulatorConfig {
                forced_timing_mode: self.nes.forced_timing_mode,
                aspect_ratio: self.nes.aspect_ratio,
                palette: self.nes.palette,
                ntsc_crop_vertical_overscan: self.nes.ntsc_crop_vertical_overscan,
                overscan: self.nes.overscan,
                emulate_ntsc_output: self.common.preprocess_shader
                    == PreprocessShader::NtscComposite,
                remove_sprite_limit: self.nes.remove_sprite_limit,
                pal_black_border: self.nes.pal_black_border,
                silence_ultrasonic_triangle_output: self.nes.silence_ultrasonic_triangle_output,
                audio_resampler: self.nes.audio_resampler,
                audio_refresh_rate_adjustment: self.nes.audio_60hz_hack,
                allow_opposing_joypad_directions: self.nes.allow_opposing_joypad_directions,
                dma_dummy_joy_reads: self.nes.dma_dummy_joy_reads,
            },
        })
    }

    fn snes_config(&self, paths: GamePaths) -> Box<SnesConfig> {
        Box::new(SnesConfig {
            common: self.common_config(paths),
            inputs: self.input.snes.clone(),
            emulator_config: SnesEmulatorConfig {
                forced_timing_mode: self.snes.forced_timing_mode,
                initial_ram: self.snes.initial_ram,
                aspect_ratio: self.snes.aspect_ratio,
                deinterlace: self.snes.deinterlace,
                audio_interpolation: self.snes.audio_interpolation,
                audio_60hz_hack: self.snes.audio_60hz_hack,
                gsu_overclock_factor: self.snes.gsu_overclock_factor,
                allow_opposing_joypad_directions: self.snes.allow_opposing_joypad_directions,
                mouse_sensitivity: self.snes.mouse_sensitivity,
            },
            dsp1_rom_path: self.snes.dsp1_rom_path.clone(),
            dsp2_rom_path: self.snes.dsp2_rom_path.clone(),
            dsp3_rom_path: self.snes.dsp3_rom_path.clone(),
            dsp4_rom_path: self.snes.dsp4_rom_path.clone(),
            st010_rom_path: self.snes.st010_rom_path.clone(),
            st011_rom_path: self.snes.st011_rom_path.clone(),
            st018_rom_path: self.snes.st018_rom_path.clone(),
        })
    }

    fn gb_config(&self, paths: GamePaths) -> Box<GameBoyConfig> {
        let color_correction = match self.game_boy.gbc_color_correction {
            GbcColorCorrection::None => ColorCorrection::None,
            GbcColorCorrection::GbcLcd => ColorCorrection::GbcLcd {
                screen_gamma: convert_color_correct_gamma(self.game_boy.gbc_correction_gamma),
            },
            GbcColorCorrection::GbaLcd => ColorCorrection::GbaLcd {
                screen_gamma: convert_color_correct_gamma(self.game_boy.gba_correction_gamma),
            },
        };

        Box::new(GameBoyConfig {
            common: self.common_config(paths),
            inputs: self.input.game_boy.clone(),
            emulator_config: GameBoyEmulatorConfig {
                force_dmg_mode: self.game_boy.force_dmg_mode,
                force_cgb_mode: self.game_boy.force_cgb_mode,
                pretend_to_be_gba: self.game_boy.pretend_to_be_gba,
                aspect_ratio: self.game_boy.aspect_ratio,
                gb_palette: self.game_boy.gb_palette,
                gb_custom_palette: self.game_boy.gb_custom_palette,
                gbc_color_correction: color_correction,
                frame_blending: self.game_boy.frame_blending,
                audio_resampler: self.game_boy.audio_resampler,
                allow_opposing_joypad_directions: self.game_boy.allow_opposing_joypad_directions,
            },
            dmg_boot_rom: self.game_boy.dmg_boot_rom,
            cgb_boot_rom: self.game_boy.cgb_boot_rom,
            dmg_boot_rom_path: self.game_boy.dmg_boot_rom_path.clone(),
            cgb_boot_rom_path: self.game_boy.cgb_boot_rom_path.clone(),
        })
    }

    fn gba_config(&self, paths: GamePaths) -> Box<GameBoyAdvanceConfig> {
        let color_correction = match self.game_boy_advance.color_correction {
            GbaColorCorrection::None => ColorCorrection::None,
            GbaColorCorrection::GbaLcd => ColorCorrection::GbaLcd {
                screen_gamma: convert_color_correct_gamma(
                    self.game_boy_advance.color_correction_gamma,
                ),
            },
        };

        Box::new(GameBoyAdvanceConfig {
            common: self.common_config(paths),
            inputs: self.input.game_boy_advance.clone(),
            emulator_config: GbaEmulatorConfig {
                skip_bios_animation: self.game_boy_advance.skip_bios_animation,
                aspect_ratio: self.game_boy_advance.aspect_ratio,
                color_correction,
                frame_blending: self.game_boy_advance.frame_blending,
                forced_save_memory_type: self.game_boy_advance.forced_save_memory_type,
                allow_opposing_joypad_directions: self
                    .game_boy_advance
                    .allow_opposing_joypad_directions,
                audio: GbaAudioConfig {
                    audio_interpolation: self.game_boy_advance.audio_interpolation,
                    psg_low_pass: self.game_boy_advance.psg_low_pass,
                    pulse_1_enabled: self.game_boy_advance.pulse_1_enabled,
                    pulse_2_enabled: self.game_boy_advance.pulse_2_enabled,
                    wavetable_enabled: self.game_boy_advance.wavetable_enabled,
                    noise_enabled: self.game_boy_advance.noise_enabled,
                    pcm_a_enabled: self.game_boy_advance.pcm_a_enabled,
                    pcm_b_enabled: self.game_boy_advance.pcm_b_enabled,
                },
            },
            bios_path: self.game_boy_advance.bios_path.clone(),
            solar_brightness_step: self.game_boy_advance.solar_brightness_step,
            solar_min_brightness: self.game_boy_advance.solar_min_brightness,
            solar_max_brightness: self.game_boy_advance.solar_max_brightness,
        })
    }

    fn pce_config(&self, paths: GamePaths) -> Box<PcEngineConfig> {
        Box::new(PcEngineConfig {
            common: self.common_config(paths),
            inputs: self.input.pc_engine.clone(),
            emulator_config: PceEmulatorConfig {
                load_disc_into_ram: self.pc_engine.load_disc_into_ram,
                always_emulate_cd_rom: self.pc_engine.always_emulate_cd_rom,
                region: self.pc_engine.region,
                system_card_model: self.pc_engine.system_card_model,
                cpu_fast_clock_divider: self.pc_engine.cpu_fast_clock_divider,
                aspect_ratio: self.pc_engine.aspect_ratio,
                palette: self.pc_engine.palette,
                crop_overscan: self.pc_engine.crop_overscan,
                remove_sprite_limits: self.pc_engine.remove_sprite_limits,
                quantize_adpcm_output: self.pc_engine.quantize_adpcm_output,
                psg_audio_resampler: self.pc_engine.audio_resampler,
                psg_channels_enabled: self.pc_engine.psg_channels_enabled,
                psg_enabled: self.pc_engine.psg_enabled,
                cd_da_enabled: self.pc_engine.cd_da_enabled,
                adpcm_enabled: self.pc_engine.adpcm_enabled,
                psg_volume_adjustment_db: self.pc_engine.psg_volume_adjustment_db,
                cd_da_volume_adjustment_db: self.pc_engine.cd_da_volume_adjustment_db,
                adpcm_volume_adjustment_db: self.pc_engine.adpcm_volume_adjustment_db,
                input_device: self.pc_engine.input_device,
                turbo_tap_connected: self.pc_engine.turbo_tap_connected,
                turbo_tap_gamepad_types: self.pc_engine.turbo_tap_gamepad_types,
                allow_opposing_joypad_directions: self.pc_engine.allow_opposing_joypad_directions,
                allow_simultaneous_run_select: self.pc_engine.allow_simultaneous_run_select,
            },
            cd_bios_path: self.pc_engine.cd_bios_path.clone(),
        })
    }
}

fn convert_color_correct_gamma(gamma: f64) -> FiniteF32 {
    FiniteF32::try_from(gamma as f32).unwrap_or(fallback_color_correct_gamma())
}

fn fallback_color_correct_gamma() -> FiniteF32 {
    FiniteF32::try_from(2.2).unwrap()
}
