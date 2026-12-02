//! MBC7 mapper, used by Kirby Tilt 'n' Tumble and Command Master
//!
//! Contains a 2-axis accelerometer and a 256-byte EEPROM chip (93LC56 with 128 x 16-bit memory)
//!
//! <https://gbdev.io/pandocs/MBC7.html>

use bincode::{Decode, Encode};
use gb_config::GameBoyInputs;
use jgenesis_common::boxedarray::BoxedByteArray;
use jgenesis_common::num::{GetBit, U16Ext};
use std::{array, mem};

const EEPROM_LEN_WORDS: usize = super::MBC7_EEPROM_LEN / 2;

const ACCELEROMETER_DEFAULT: [u16; 2] = [0x8000; 2];
const ACCELEROMETER_CENTER: u16 = 0x81D0;

const GRAVITY_ACCELERATION_MBC7: u16 = 0x70;
const GRAVITY_ACCELERATION_SI: f32 = 9.80665;
const ACCELERATION_SCALE_FACTOR: f32 = (GRAVITY_ACCELERATION_MBC7 as f32) / GRAVITY_ACCELERATION_SI;

#[derive(Debug, Clone, Encode, Decode)]
pub struct Mbc7 {
    eeprom: Box<Mbc7Eeprom>,
    rom_bank: u32,
    rom_address_mask: u32,
    ram_enabled_1: bool,
    ram_enabled_2: bool,
    accelerometer: [u16; 2],
    latched_accelerometer: Option<[u16; 2]>,
    // Buffer for save serialization only
    eeprom_bytes: BoxedByteArray<{ 2 * EEPROM_LEN_WORDS }>,
}

impl Mbc7 {
    pub fn new(rom_len: u32, initial_eeprom: Vec<u8>) -> Self {
        Self {
            eeprom: Box::new(Mbc7Eeprom::new(&initial_eeprom)),
            rom_bank: 1,
            rom_address_mask: rom_len - 1,
            ram_enabled_1: false,
            ram_enabled_2: false,
            accelerometer: [ACCELEROMETER_CENTER; 2],
            latched_accelerometer: None,
            eeprom_bytes: BoxedByteArray::new(),
        }
    }

    pub fn set_inputs(&mut self, inputs: GameBoyInputs) {
        self.accelerometer = inputs.mbc7_accelerometer.map(|acceleration| {
            let mbc7_units =
                acceleration.get() * ACCELERATION_SCALE_FACTOR + f32::from(ACCELEROMETER_CENTER);
            mbc7_units.round().clamp(0.0, u16::MAX.into()) as u16
        });
    }

    pub fn map_rom_address(&self, address: u16) -> u32 {
        super::basic_map_rom_address(address, self.rom_bank, true, self.rom_address_mask)
    }

    pub fn write_rom_address(&mut self, address: u16, value: u8) {
        match address {
            0x0000..=0x1FFF => {
                self.ram_enabled_1 = value & 0x0F == 0x0A;
                log::trace!("RAM enabled 1: {} (value {value:02X})", self.ram_enabled_1);
            }
            0x2000..=0x3FFF => {
                self.rom_bank = value.into();
            }
            0x4000..=0x5FFF => {
                self.ram_enabled_2 = value == 0x40;
                log::trace!("RAM enabled 2: {} (value {value:02X})", self.ram_enabled_2);
            }
            0x6000..=0x7FFF => {} // Unused
            0x8000..=0xFFFF => panic!("invalid ROM address {address:04X}"),
        }
    }

    fn ram_enabled(&self) -> bool {
        self.ram_enabled_1 && self.ram_enabled_2
    }

    #[allow(clippy::match_same_arms)]
    pub fn read_ram(&self, address: u16) -> u8 {
        log::trace!("MBC7 RAM read {address:04X}");

        if address >= 0xB000 {
            // $B000-$BFFF is unmapped
            return 0xFF;
        }

        if !self.ram_enabled() {
            log::debug!("RAM read from {address:04X} while disabled");
            return 0xFF;
        }

        match (address >> 4) & 0xF {
            0x0 | 0x1 => 0xFF, // Write-only (accelerometer latch)
            0x2 => self.latched_accelerometer.unwrap_or(ACCELEROMETER_DEFAULT)[0].lsb(),
            0x3 => self.latched_accelerometer.unwrap_or(ACCELEROMETER_DEFAULT)[0].msb(),
            0x4 => self.latched_accelerometer.unwrap_or(ACCELEROMETER_DEFAULT)[1].lsb(),
            0x5 => self.latched_accelerometer.unwrap_or(ACCELEROMETER_DEFAULT)[1].msb(),
            0x6 => 0x00, // Unknown, probably placeholder for Z LSB
            0x7 => 0xFF, // Unknown, probably placeholder for Z MSB
            0x8 => self.eeprom.read().into(),
            0x9..=0xF => 0xFF, // Unused
            _ => unreachable!("value & 0xF is always <= 0xF"),
        }
    }

    #[allow(clippy::match_same_arms)]
    pub fn write_ram(&mut self, address: u16, value: u8) {
        log::trace!("MBC7 RAM write {address:04X} {value:02X}");

        if address >= 0xB000 {
            // $B000-$BFFF is unmapped
            return;
        }

        if !self.ram_enabled() {
            log::debug!("RAM write to {address:04X} {value:02X} while disabled");
            return;
        }

        match (address >> 4) & 0xF {
            0x0 => {
                // Accelerometer latch reset
                if value == 0x55 {
                    self.latched_accelerometer = None;
                }
            }
            0x1 => {
                // Accelerometer latch
                if self.latched_accelerometer.is_none() && value == 0xAA {
                    self.latched_accelerometer = Some(self.accelerometer);
                }
            }
            0x2..=0x7 => {} // Read-only (accelerometer values)
            0x8 => {
                self.eeprom.write(value.into());
            }
            0x9..=0xF => {} // Unused
            _ => unreachable!("value & 0xF is always <= 0xF"),
        }
    }

    pub fn eeprom(&mut self) -> &[u8] {
        // Doing this here is a bit nasty, but this only gets called at most once per frame and it's
        // only 128 words / 256 bytes
        for (i, byte) in self.eeprom_bytes.iter_mut().enumerate() {
            *byte = self.eeprom.memory[i >> 1].to_le_bytes()[i & 1];
        }

        self.eeprom_bytes.as_ref()
    }

    pub fn take_eeprom_dirty(&mut self) -> bool {
        self.eeprom.take_dirty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Encode, Decode)]
struct EepromPins {
    data_out: bool,
    data_in: bool,
    clock: bool,
    chip_select: bool,
}

impl From<u8> for EepromPins {
    fn from(value: u8) -> Self {
        Self {
            data_out: value.bit(0),
            data_in: value.bit(1),
            clock: value.bit(6),
            chip_select: value.bit(7),
        }
    }
}

impl From<EepromPins> for u8 {
    fn from(value: EepromPins) -> Self {
        // Make unused bits read 1
        0b0011_1100
            | (u8::from(value.chip_select) << 7)
            | (u8::from(value.clock) << 6)
            | (u8::from(value.data_in) << 1)
            | u8::from(value.data_out)
    }
}

#[derive(Debug, Clone, Copy, Encode, Decode)]
enum Command {
    Read,          // READ
    Write,         // WRITE
    WriteAll,      // WRAL
    Erase,         // ERASE
    EraseAll,      // ERAL
    EnableWrites,  // EWEN
    DisableWrites, // EWDS
}

#[derive(Debug, Clone, Copy, Encode, Decode)]
enum WriteTarget {
    Single { address: u8 },
    All,
}

#[derive(Debug, Clone, Copy, Encode, Decode)]
enum EepromState {
    Standby,
    ReadingOpcode { opcode: u8, remaining: u8 },
    ReadingSecondaryOpcode { opcode: u8, remaining: u8 },
    ReadingAddress { address: u8, remaining: u8, command: Command },
    PreparingRead { address: u8 },
    SendingWord { address: u8, bits_remaining: u8 },
    ReceivingWord { target: WriteTarget, value: u16, bits_remaining: u8 },
    Finished,
}

#[derive(Debug, Clone, Encode, Decode)]
struct Mbc7Eeprom {
    memory: [u16; EEPROM_LEN_WORDS],
    state: EepromState,
    writes_enabled: bool,
    last_pins: EepromPins,
    dirty: bool,
}

impl Mbc7Eeprom {
    fn new(initial_eeprom: &[u8]) -> Self {
        let memory = if initial_eeprom.len() >= 2 * EEPROM_LEN_WORDS {
            array::from_fn(|i| {
                u16::from_le_bytes([initial_eeprom[2 * i], initial_eeprom[2 * i + 1]])
            })
        } else {
            array::from_fn(|_| 0xFFFF)
        };

        Self {
            memory,
            state: EepromState::Standby,
            writes_enabled: false,
            last_pins: EepromPins::default(),
            dirty: false,
        }
    }

    fn read(&self) -> EepromPins {
        let data_out = match self.state {
            EepromState::SendingWord { address, bits_remaining } => {
                let value = self.memory[(address & 0x7F) as usize];
                value.bit(bits_remaining - 1)
            }
            // Dummy 0 before READ data out
            EepromState::PreparingRead { .. } => false,
            // Make DO read high during all other states
            // Write/erase commands use this to signal ready (high) or busy (low), high-Z in other states
            _ => true,
        };

        log::trace!("EEPROM read, DO={}", u8::from(data_out));

        EepromPins { data_out, ..self.last_pins }
    }

    fn write(&mut self, pins: EepromPins) {
        log::trace!(
            "EEPROM write: CS={} CLK={} DI={}",
            u8::from(pins.chip_select),
            u8::from(pins.clock),
            u8::from(pins.data_in)
        );

        if !pins.chip_select {
            self.state = EepromState::Standby;
        }

        if pins.chip_select && !self.last_pins.clock && pins.clock {
            self.clock(pins);
        }

        self.last_pins = pins;
    }

    // Rising clock edge with CS high
    fn clock(&mut self, pins: EepromPins) {
        self.state = match self.state {
            EepromState::Standby => Self::clock_standby(pins),
            EepromState::ReadingOpcode { opcode, remaining } => {
                Self::clock_reading_opcode(pins, opcode, remaining)
            }
            EepromState::ReadingSecondaryOpcode { opcode, remaining } => {
                Self::clock_reading_secondary_opcode(pins, opcode, remaining)
            }
            EepromState::ReadingAddress { address, remaining, command } => {
                self.clock_reading_address(pins, address, remaining, command)
            }
            EepromState::PreparingRead { address } => {
                EepromState::SendingWord { address, bits_remaining: 16 }
            }
            EepromState::SendingWord { address, bits_remaining } => {
                Self::clock_sending_word(address, bits_remaining)
            }
            EepromState::ReceivingWord { target, value, bits_remaining } => {
                self.clock_receiving_word(pins, target, value, bits_remaining)
            }
            EepromState::Finished => EepromState::Finished,
        };

        log::trace!("EEPROM clocked, new state: {:?}", self.state);
    }

    fn clock_standby(pins: EepromPins) -> EepromState {
        if pins.data_in {
            // Start condition detected
            EepromState::ReadingOpcode { opcode: 0, remaining: 2 }
        } else {
            EepromState::Standby
        }
    }

    fn clock_reading_opcode(pins: EepromPins, mut opcode: u8, mut remaining: u8) -> EepromState {
        opcode = (opcode << 1) | u8::from(pins.data_in);
        remaining -= 1;

        if remaining != 0 {
            return EepromState::ReadingOpcode { opcode, remaining };
        }

        let command = match opcode & 3 {
            0b00 => {
                // Need to read 2 more opcode bits (first 2 address bits, these commands don't use address)
                return EepromState::ReadingSecondaryOpcode { opcode: 0, remaining: 2 };
            }
            0b01 => Command::Write,
            0b10 => Command::Read,
            0b11 => Command::Erase,
            _ => unreachable!("value & 3 is always one of the above values"),
        };

        // Address is only 7-bit but the chip expects 8, highest bit is unused
        EepromState::ReadingAddress { address: 0, remaining: 8, command }
    }

    fn clock_reading_secondary_opcode(
        pins: EepromPins,
        mut opcode: u8,
        mut remaining: u8,
    ) -> EepromState {
        opcode = (opcode << 1) | u8::from(pins.data_in);
        remaining -= 1;

        if remaining != 0 {
            return EepromState::ReadingSecondaryOpcode { opcode, remaining };
        }

        let command = match opcode & 3 {
            0b00 => Command::DisableWrites,
            0b01 => Command::WriteAll,
            0b10 => Command::EraseAll,
            0b11 => Command::EnableWrites,
            _ => unreachable!("value & 3 is always one of the above values"),
        };

        // Need to discard the remaining 6 address bits
        EepromState::ReadingAddress { address: 0, remaining: 6, command }
    }

    fn clock_reading_address(
        &mut self,
        pins: EepromPins,
        mut address: u8,
        mut remaining: u8,
        command: Command,
    ) -> EepromState {
        address = (address << 1) | u8::from(pins.data_in);
        remaining -= 1;

        if remaining != 0 {
            return EepromState::ReadingAddress { address, remaining, command };
        }

        match command {
            Command::Read => EepromState::PreparingRead { address },
            Command::Write => EepromState::ReceivingWord {
                target: WriteTarget::Single { address },
                value: 0,
                bits_remaining: 16,
            },
            Command::WriteAll => EepromState::ReceivingWord {
                target: WriteTarget::All,
                value: 0,
                bits_remaining: 16,
            },
            Command::Erase => {
                self.execute_write(address, 0xFFFF);
                EepromState::Finished
            }
            Command::EraseAll => {
                self.execute_write_all(0xFFFF);
                EepromState::Finished
            }
            Command::EnableWrites => {
                self.writes_enabled = true;
                EepromState::Finished
            }
            Command::DisableWrites => {
                self.writes_enabled = false;
                EepromState::Finished
            }
        }
    }

    fn clock_sending_word(mut address: u8, mut bits_remaining: u8) -> EepromState {
        bits_remaining -= 1;
        if bits_remaining == 0 {
            // Reads continue sequentially until CS goes low
            address = address.wrapping_add(1);
            bits_remaining = 16;
        }

        EepromState::SendingWord { address, bits_remaining }
    }

    fn clock_receiving_word(
        &mut self,
        pins: EepromPins,
        target: WriteTarget,
        mut value: u16,
        mut bits_remaining: u8,
    ) -> EepromState {
        value = (value << 1) | u16::from(pins.data_in);
        bits_remaining -= 1;

        if bits_remaining != 0 {
            return EepromState::ReceivingWord { target, value, bits_remaining };
        }

        match target {
            WriteTarget::Single { address } => {
                self.execute_write(address, value);
            }
            WriteTarget::All => {
                self.execute_write_all(value);
            }
        }

        EepromState::Finished
    }

    fn execute_write(&mut self, address: u8, value: u16) {
        if !self.writes_enabled {
            return;
        }

        self.memory[(address & 0x7F) as usize] = value;
        self.dirty = true;
    }

    fn execute_write_all(&mut self, value: u16) {
        if !self.writes_enabled {
            return;
        }

        self.memory.fill(value);
        self.dirty = true;
    }

    fn take_dirty(&mut self) -> bool {
        mem::take(&mut self.dirty)
    }
}
