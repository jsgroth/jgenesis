//! Gyroscope sensor, used by WarioWare Twisted

use bincode::{Decode, Encode};
use jgenesis_common::frontend::FiniteF32;
use jgenesis_common::num::GetBit;

const GYRO_CENTER: u16 = 0x6C0;

// Fairly arbitrary, feels about right in WarioWare compared to actual hardware (with default gyro sensitivity)
const ROTATION_SCALE_FACTOR: f32 = 35.0;

pub struct GyroWrite {
    pub reset: bool,
    pub clock: bool,
}

#[derive(Debug, Clone, Encode, Decode)]
pub struct Gyroscope {
    rotation: u16,
    latched_rotation: u16,
    prev_clock: bool,
}

impl Gyroscope {
    pub fn new() -> Self {
        Self { rotation: GYRO_CENTER, latched_rotation: GYRO_CENTER, prev_clock: false }
    }

    pub fn update_gyroscope(&mut self, gyroscope: FiniteF32) {
        const U12_MAX: f32 = ((1 << 12) - 1) as f32;

        // Invert to make - counterclockwise and + clockwise
        let gyroscope = -gyroscope.get();
        self.rotation = (gyroscope * ROTATION_SCALE_FACTOR + f32::from(GYRO_CENTER))
            .round()
            .clamp(0.0, U12_MAX) as u16;

        log::trace!("Rotation update {:03X}", self.rotation);
    }

    pub fn read(&self) -> bool {
        self.latched_rotation.bit(15)
    }

    pub fn write(&mut self, GyroWrite { reset, clock }: GyroWrite) {
        if reset {
            self.latched_rotation = self.rotation;
            log::trace!("Latched rotation {:03X}", self.rotation);
        } else if !self.prev_clock && clock {
            self.latched_rotation <<= 1;
        }

        self.prev_clock = clock;
    }
}
