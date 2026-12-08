//! Rumble motor, used by Drill Dozer and WarioWare Twisted

use bincode::{Decode, Encode};
use std::mem;

#[derive(Debug, Clone, Encode, Decode)]
pub struct RumbleMotor {
    active: bool,
    active_start_cycles: u64, // Cycle counter last time active changed from false to true
    total_active_cycles: u64, // Active cycles since last take() call, excluding current period if currently active
    last_take_cycles: u64,    // Cycle counter at last take() call
    last_take_active_ratio: f64,
}

impl RumbleMotor {
    pub fn new() -> Self {
        Self {
            active: false,
            active_start_cycles: 0,
            total_active_cycles: 0,
            last_take_cycles: 0,
            last_take_active_ratio: 0.0,
        }
    }

    pub fn set_active(&mut self, active: bool, cycles: u64) {
        if active == self.active {
            return;
        }

        self.active = active;

        if active {
            self.active_start_cycles = cycles;
        } else {
            self.total_active_cycles += cycles - self.active_start_cycles;
        }
    }

    pub fn take_intensity(&mut self, cycles: u64) -> u16 {
        if cycles <= self.last_take_cycles {
            // Shouldn't ever happen, but don't div by 0 if it does
            return 0;
        }

        let mut active_cycles = mem::take(&mut self.total_active_cycles);
        if self.active {
            active_cycles += cycles - self.active_start_cycles;
            self.active_start_cycles = cycles;
        }

        let active_ratio = (active_cycles as f64) / ((cycles - self.last_take_cycles) as f64);
        self.last_take_cycles = cycles;

        // Smooth rumble intensity decreases, feels better on modern gamepads
        let intensity = if active_ratio >= self.last_take_active_ratio {
            active_ratio
        } else {
            f64::midpoint(active_ratio, self.last_take_active_ratio)
        };
        self.last_take_active_ratio = active_ratio;

        // Clamp very low intensity values to 0
        if intensity >= 0.1 {
            (intensity * f64::from(u16::MAX)).round().clamp(0.0, u16::MAX.into()) as u16
        } else {
            0
        }
    }
}
