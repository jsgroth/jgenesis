//! Cartridge GPIO port
//!
//! Used to communicate with any cartridge peripherals (RTC, solar sensor, gyro sensor, etc.)

use crate::cartridge::gyro::{GyroWrite, Gyroscope};
use crate::cartridge::rtc::{RtcWrite, SeikoRealTimeClock};
use crate::cartridge::rumble::RumbleMotor;
use crate::cartridge::solar::{SolarSensor, SolarSensorWrite};
use bincode::{Decode, Encode};
use jgenesis_common::define_bit_enum;
use jgenesis_common::num::GetBit;
use std::array;

define_bit_enum!(GpioPinDirection, [Input, Output]);
define_bit_enum!(GpioMode, [WriteOnly, ReadWrite]);

#[derive(Debug, Clone, Encode, Decode)]
pub struct GpioPort {
    pin_directions: [GpioPinDirection; 4],
    mode: GpioMode,
    last_write: u8,
}

#[derive(Debug, Clone, Encode, Decode)]
pub struct GpioPeripherals {
    pub rtc: Option<SeikoRealTimeClock>,
    pub solar: Option<SolarSensor>,
    pub gyro: Option<Gyroscope>,
    pub rumble: Option<RumbleMotor>,
}

impl GpioPort {
    pub fn new() -> Self {
        Self {
            pin_directions: [GpioPinDirection::default(); 4],
            mode: GpioMode::default(),
            last_write: 0,
        }
    }

    // $080000C4
    pub fn write_data(&mut self, value: u16, peripherals: &mut GpioPeripherals, cycles: u64) {
        let pin = |i: u8| match self.pin_directions[i as usize] {
            GpioPinDirection::Input => i != 3, // Pin 3 is pulled low when set to input and peripheral does not respond
            GpioPinDirection::Output => value.bit(i),
        };

        log::trace!("GPIO data write: {:04b}", value & 0b1111);

        if let Some(rtc) = &mut peripherals.rtc {
            rtc.write(RtcWrite { chip_select: pin(2), clock: pin(0), data: pin(1) });
        }

        if let Some(solar) = &mut peripherals.solar {
            solar.write(SolarSensorWrite { reset: pin(1), clock: pin(0) });
        }

        if let Some(gyro) = &mut peripherals.gyro {
            gyro.write(GyroWrite { reset: pin(0), clock: pin(1) });
        }

        if let Some(rumble) = &mut peripherals.rumble {
            rumble.set_active(pin(3), cycles);
        }

        self.last_write = value as u8;
    }

    // $080000C4
    pub fn read_data(&self, peripherals: &GpioPeripherals) -> Option<u16> {
        if self.mode == GpioMode::WriteOnly {
            return None;
        }

        let data0 = match self.pin_directions[0] {
            GpioPinDirection::Input => true,
            GpioPinDirection::Output => self.last_write.bit(0),
        };

        let data1 = match self.pin_directions[1] {
            GpioPinDirection::Input => {
                peripherals.rtc.as_ref().is_none_or(SeikoRealTimeClock::read)
            }
            GpioPinDirection::Output => self.last_write.bit(1),
        };

        let data2 = match self.pin_directions[2] {
            GpioPinDirection::Input => peripherals.gyro.as_ref().is_none_or(Gyroscope::read),
            GpioPinDirection::Output => self.last_write.bit(2),
        };

        // Pin 3 is pulled low when set to input and peripheral does not respond
        let data3 = match self.pin_directions[3] {
            GpioPinDirection::Input => peripherals.solar.as_ref().is_some_and(SolarSensor::read),
            GpioPinDirection::Output => self.last_write.bit(3),
        };

        Some(
            u16::from(data0)
                | (u16::from(data1) << 1)
                | (u16::from(data2) << 2)
                | (u16::from(data3) << 3),
        )
    }

    // $080000C6
    pub fn write_pin_directions(&mut self, value: u16) {
        self.pin_directions = array::from_fn(|i| GpioPinDirection::from_bit(value.bit(i as u8)));

        log::trace!("GPIO pin directions write ({value:04X}): {:?}", self.pin_directions);
    }

    // $080000C6
    pub fn read_pin_directions(&self) -> Option<u16> {
        if self.mode == GpioMode::WriteOnly {
            return None;
        }

        let value = self
            .pin_directions
            .into_iter()
            .enumerate()
            .map(|(i, direction)| (direction as u16) << i)
            .reduce(|a, b| a | b)
            .unwrap();

        Some(value)
    }

    // $080000C8
    pub fn write_mode(&mut self, value: u16) {
        self.mode = GpioMode::from_bit(value.bit(0));

        log::debug!("GPIO mode write ({value:04X}): {:?}", self.mode);
    }

    // $080000C8
    pub fn read_mode(&self) -> Option<u16> {
        if self.mode == GpioMode::WriteOnly {
            return None;
        }

        Some(self.mode as u16)
    }
}
