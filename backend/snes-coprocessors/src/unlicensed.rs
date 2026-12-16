//! Unlicensed/bootleg coprocessors, mostly used for copy protection.
//!
//! Information used for implementation: <https://www.problemkaputt.de/fullsnes.htm#snescartunlicensedvariants>
//! Used by some unlicensed/bootleg SNES games (such as: Street Fighter EX Plus Alpha, King of
//! Fighters 98, etc.)

use bincode::{Decode, Encode};
use jgenesis_proc_macros::PartialClone;

/// Unknown bitswapping chip.
#[derive(Debug, Clone, Encode, Decode, PartialClone)]
pub struct UnkBitswap {
    latch: u8,
}

impl UnkBitswap {
    #[must_use]
    pub fn new() -> UnkBitswap {
        UnkBitswap { latch: 0 }
    }

    pub fn write(&mut self, byte: u8) {
        let mut value = byte;

        log::debug!("Latch written: {byte:02X}");

        // Bitswap and unscramble the value.
        value = value.reverse_bits();
        value = ((value & 0b0111_1100) >> 2) | ((value & 0b11) << 5) | (value & 0b1000_0000);

        log::debug!("Latch decoded: {value:02X}");
        self.latch = value;
    }

    #[must_use]
    pub fn read(&self) -> u8 {
        log::debug!("Latch read: {:02X}", self.latch);

        self.latch
    }
}

impl Default for UnkBitswap {
    fn default() -> Self {
        Self::new()
    }
}

/// Unknown bank-switching chip, usually used in combination with the bitswapping chip.
/// TODO: This chip is undocumented and has only been reverse engineered from the ROM. (meaning
/// just guesswork here)
#[derive(Debug, Clone, Encode, Decode, PartialClone)]
pub struct UnkBankswitch {
    page: u8,
}

impl UnkBankswitch {
    #[must_use]
    pub fn new() -> UnkBankswitch {
        UnkBankswitch { page: 0 }
    }

    pub fn write(&mut self, byte: u8) {
        self.page = byte & 0x7F;
    }

    pub fn translate_bank(&mut self, bank: u8) -> u8 {
        bank.wrapping_add(self.page)
    }
}

impl Default for UnkBankswitch {
    fn default() -> Self {
        Self::new()
    }
}

/// Unknown ALU/shifting register-based chip.
#[derive(Debug, Clone, Encode, Decode, PartialClone)]
pub struct UnkCalculator {
    // actually 4-bit
    value: u8,
    operation: CalculatorOp,
    direction: bool,
    cancel: bool,
}

#[derive(Debug, Clone, Encode, Decode, PartialClone)]
enum CalculatorOp {
    Arithmetic,
    Shift,
}

impl UnkCalculator {
    #[must_use]
    pub fn new() -> UnkCalculator {
        UnkCalculator {
            value: 0,
            operation: CalculatorOp::Arithmetic,
            direction: false,
            cancel: false,
        }
    }

    fn process_result(&self) -> u8 {
        if self.cancel {
            // If the operation has been cancelled, then we shouldn't do anything to the
            // value.
            return self.value & 0x0F;
        }

        let value = match self.operation {
            CalculatorOp::Arithmetic => {
                if self.direction {
                    // decrement
                    self.value.wrapping_sub(1)
                } else {
                    // increment
                    self.value + 1
                }
            }
            CalculatorOp::Shift => {
                if self.direction {
                    // shift right
                    self.value >> 1
                } else {
                    // shift left
                    self.value << 1
                }
            }
        };

        value & 0x0F
    }

    fn process(&mut self, address: u16) -> u8 {
        match (address >> 8) & 0b1111 {
            0x00 => {
                // Clear all
                self.value = 0;
                self.operation = CalculatorOp::Arithmetic;
                self.direction = false;
                self.cancel = false;
            }
            0x01 => {
                // Do nothing
            }
            0x02 => {
                // Set bit 0
                self.value |= 0b1;
            }
            0x03 => {
                // Set bit 1
                self.value |= 0b10;
            }
            0x04 => {
                // Set bit 2
                self.value |= 0b100;
            }
            0x05 => {
                // Set bit 3
                self.value |= 0b1000;
            }
            0x06 => {
                // Set direction
                self.direction = true;
                self.cancel = false;
            }
            0x07 => {
                // Set operation
                self.operation = CalculatorOp::Shift;
                self.cancel = false;
            }
            0x08 => {
                // Do not apply operation to value (until the next change to the
                // operation/direction happens).
                // NOTE: guessed from A Bug's Life's code
                self.cancel = true;
            }
            0x0F => {
                // Apply operation to the value and store it.
                // NOTE: guessed from A Bug's Life's code
                self.value = self.process_result();
            }
            _ => {
                log::warn!("Unknown command sent to the mapper: [{address:02X}]");
                self.cancel = false;
            }
        }

        self.process_result()
    }

    pub fn write(&mut self, address: u16, _value: u8) {
        // We don't care about the value.
        self.process(address);
    }

    pub fn read(&mut self, address: u16) -> Option<u8> {
        Some(self.process(address))
    }
}

impl Default for UnkCalculator {
    fn default() -> Self {
        Self::new()
    }
}

/// Mapper chip used by the unlicensed Korean multicart, Super 20 in 1 Collection.
#[derive(Debug, Clone, Encode, Decode, PartialClone)]
pub struct Super20 {
    base_bank: u8,
}

impl Super20 {
    #[must_use]
    pub fn new() -> Super20 {
        Super20 { base_bank: 0 }
    }

    pub fn write(&mut self, value: u8) {
        log::debug!("bank written: {value:02X}");
        self.base_bank = value & 0xDF;
    }

    #[must_use]
    pub fn translate_addr(&self, address: u32) -> u32 {
        // Check if single chunk mode is on. (wraps around the same 32KB bank)
        let single_chunk = (self.base_bank & 0b1100_0000) == 0b1000_0000;
        let bank = if single_chunk { 0 } else { address >> 16 };

        (((u32::from(self.base_bank) & 0x1F) + bank) << 16) + (address & 0xFFFF)
    }
}

impl Default for Super20 {
    fn default() -> Self {
        Self::new()
    }
}
