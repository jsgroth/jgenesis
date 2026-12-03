//! Accelerometer/tilt sensor, used by Yoshi Topsy-Turvy and Koro Koro Puzzle

// Per https://mgba-emu.github.io/gbatek/#gbacarttiltsensor
const ACCELERATION_CENTER: [u16; 2] = [0x392, 0x3A0];

// Scaled to try and make Koro Koro Puzzle feel reasonable to play with an actual gamepad accelerometer
const GRAVITY_ACCELERATION_GBA: u16 = 0x40;
const GRAVITY_ACCELERATION_SI: f32 = 9.80665;
const ACCELERATION_SCALE_FACTOR: f32 = (GRAVITY_ACCELERATION_GBA as f32) / GRAVITY_ACCELERATION_SI;

use bincode::{Decode, Encode};
use gba_config::GbaInputs;
use jgenesis_common::num::U16Ext;
use std::iter;

#[derive(Debug, Clone, Encode, Decode)]
pub struct Accelerometer {
    accelerometer: [u16; 2],
    latched_accelerometer: Option<[u16; 2]>,
    last_inputs: GbaInputs,
}

impl Accelerometer {
    pub fn new() -> Self {
        Self {
            accelerometer: ACCELERATION_CENTER,
            latched_accelerometer: None,
            last_inputs: GbaInputs::default(),
        }
    }

    pub fn set_inputs(&mut self, inputs: GbaInputs) {
        const U12_MAX: f32 = ((1 << 12) - 1) as f32;

        if inputs == self.last_inputs {
            return;
        }

        for (accelerometer, (acceleration, center)) in
            iter::zip(&mut self.accelerometer, iter::zip(inputs.accelerometer, ACCELERATION_CENTER))
        {
            let gba_acceleration =
                acceleration.get() * ACCELERATION_SCALE_FACTOR + f32::from(center);
            *accelerometer = gba_acceleration.round().clamp(0.0, U12_MAX) as u16;
        }

        self.last_inputs = inputs;
    }

    pub fn read(&self, address: u32) -> Option<u8> {
        // TODO what does this actually return when not latched?
        let accelerometer = self.latched_accelerometer.unwrap_or([0x400; 2]);

        match address & 0xFFFF {
            0x8200 => Some(accelerometer[0].lsb()),
            0x8300 => Some(accelerometer[0].msb() | (1 << 7)), // Bit 7 means busy/ready, 1 = ready
            0x8400 => Some(accelerometer[1].lsb()),
            0x8500 => Some(accelerometer[1].msb()),
            _ => None,
        }
    }

    pub fn write(&mut self, address: u32, value: u8) {
        match address & 0xFFFF {
            0x8000 => {
                // Accelerometer latch reset
                if value == 0x55 {
                    self.latched_accelerometer = None;
                }
            }
            0x8100 => {
                // Accelerometer latch
                if self.latched_accelerometer.is_none() && value == 0xAA {
                    self.latched_accelerometer = Some(self.accelerometer);
                    log::trace!("Latched acceleration: {:03X?}", self.accelerometer);
                }
            }
            _ => {}
        }
    }
}
