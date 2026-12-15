use crate::cartridge::external::ExternalMemory;
use crate::svp::Svp;
use bincode::{Decode, Encode};
use crc::Crc;
use genesis_config::{GenesisEmulatorConfig, GenesisRegion};
use jgenesis_common::cheats::CheatWordOverrides;
use jgenesis_common::debug::DebugBytesView;
use jgenesis_common::num::{GetBit, U16Ext};
use jgenesis_proc_macros::{FakeDecode, FakeEncode, PartialClone};
use regex::Regex;
use std::num::NonZeroU8;
use std::sync::LazyLock;
use std::{array, iter, mem};

pub mod eeprom;
pub mod external;

const CRC: Crc<u32> = Crc::<u32>::new(&crc::CRC_32_ISO_HDLC);

#[derive(Debug, Clone, Default, FakeEncode, FakeDecode)]
pub struct Rom(pub Box<[u16]>);

impl Rom {
    #[must_use]
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes_to_words(bytes))
    }

    #[must_use]
    pub fn read_byte(&self, address: u32) -> Option<u8> {
        let word_addr = (address >> 1) as usize;

        if word_addr < self.0.len() {
            let word = self.0[word_addr];
            let byte = word >> (8 * ((address & 1) ^ 1));
            Some(byte as u8)
        } else {
            log::debug!("Out of bounds ROM byte read {address:06X}");
            None
        }
    }

    #[must_use]
    pub fn read_word(&self, address: u32) -> Option<u16> {
        let word_addr = (address >> 1) as usize;

        if word_addr < self.0.len() {
            Some(self.0[word_addr])
        } else {
            log::debug!("Out of bounds ROM word read {address:06X}");
            None
        }
    }
}

fn bytes_to_words(bytes: Vec<u8>) -> Box<[u16]> {
    let words: Vec<_> = bytes
        .chunks(2)
        .map(|chunk| {
            let msb = chunk[0];
            let lsb = chunk.get(1).copied().unwrap_or(0);
            u16::from_be_bytes([msb, lsb])
        })
        .collect();
    words.into_boxed_slice()
}

fn words_to_bytes(words: Box<[u16]>) -> Vec<u8> {
    words.into_iter().flat_map(u16::to_be_bytes).collect()
}

#[derive(Debug, Clone, Copy, Encode, Decode)]
pub struct BasicMapper {
    ram_mapped: bool,
}

impl BasicMapper {
    #[must_use]
    pub fn new(initial_ram_mapped: bool) -> Self {
        Self { ram_mapped: initial_ram_mapped }
    }

    #[must_use]
    pub fn read_byte(self, address: u32, rom: &Rom, external: &ExternalMemory) -> Option<u8> {
        if self.ram_mapped
            && let Some(byte) = external.read_byte(address)
        {
            Some(byte)
        } else {
            rom.read_byte(address)
        }
    }

    #[must_use]
    pub fn read_word(self, address: u32, rom: &Rom, external: &ExternalMemory) -> Option<u16> {
        if self.ram_mapped
            && let Some(word) = external.read_word(address)
        {
            Some(word)
        } else {
            rom.read_word(address)
        }
    }

    pub fn write_byte(self, address: u32, value: u8, external: &mut ExternalMemory) {
        if self.ram_mapped {
            external.write_byte(address, value);
        }
    }

    pub fn write_word(self, address: u32, value: u16, external: &mut ExternalMemory) {
        if self.ram_mapped {
            external.write_word(address, value);
        }
    }

    pub fn write_register(&mut self, address: u32, value: u8) {
        if address == 0xA130F1 {
            write_ram_mapped_register(&mut self.ram_mapped, value);
        }
    }
}

fn write_ram_mapped_register(ram_mapped: &mut bool, value: u8) {
    *ram_mapped = value.bit(0);

    log::debug!("RAM map register write: {value:02X} (mapped = {ram_mapped})");
}

#[derive(Debug, Clone, Copy, Encode, Decode)]
pub struct SsfMapper {
    rom_banks: [u8; 8],
    ram_mapped: bool,
}

impl SsfMapper {
    #[must_use]
    pub fn new(initial_ram_mapped: bool) -> Self {
        Self { rom_banks: array::from_fn(|i| i as u8), ram_mapped: initial_ram_mapped }
    }

    #[must_use]
    pub fn map_address(self, address: u32) -> u32 {
        let idx = (address >> 19) & 0x07;
        let bank_number: u32 = self.rom_banks[idx as usize].into();
        (bank_number << 19) | (address & 0x07FFFF)
    }

    #[must_use]
    pub fn read_byte(self, address: u32, rom: &Rom, external: &ExternalMemory) -> Option<u8> {
        if self.ram_mapped
            && let Some(byte) = external.read_byte(address)
        {
            Some(byte)
        } else {
            let rom_addr = self.map_address(address);
            rom.read_byte(rom_addr)
        }
    }

    #[must_use]
    pub fn read_word(self, address: u32, rom: &Rom, external: &ExternalMemory) -> Option<u16> {
        if self.ram_mapped
            && let Some(word) = external.read_word(address)
        {
            Some(word)
        } else {
            let rom_addr = self.map_address(address);
            rom.read_word(rom_addr)
        }
    }

    pub fn write_byte(self, address: u32, value: u8, external: &mut ExternalMemory) {
        if self.ram_mapped {
            external.write_byte(address, value);
        }
    }

    pub fn write_word(self, address: u32, value: u16, external: &mut ExternalMemory) {
        if self.ram_mapped {
            external.write_word(address, value);
        }
    }

    pub fn write_register(&mut self, address: u32, value: u8) {
        match address {
            0xA130F1 => write_ram_mapped_register(&mut self.ram_mapped, value),
            0xA130F3..=0xA130FF if address.bit(0) => {
                // ROM bank registers
                let idx = (address >> 1) & 7;
                self.rom_banks[idx as usize] = value;

                log::trace!("ROM bank {idx} set to {value:02X}");
            }
            _ => {}
        }
    }

    #[must_use]
    #[allow(clippy::missing_panics_doc)]
    pub fn should_use(rom: &[u8]) -> bool {
        // Enable the bank switching mapper for any cartridge that declares its system type as "SEGA SSF"
        if &rom[0x100..0x110] == b"SEGA SSF        " {
            return true;
        }

        // If ROM is larger than 4 MB but address range is specified as $000000-$3FFFFF, assume it
        // needs the SSF mapper (Super Street Fighter II, Demons of Asteborg, various homebrew)
        if rom.len() > 0x400000 {
            let rom_range_start = u32::from_be_bytes(rom[0x1A0..0x1A4].try_into().unwrap());
            let rom_range_end = u32::from_be_bytes(rom[0x1A4..0x1A8].try_into().unwrap());
            if rom_range_start == 0x000000 && rom_range_end == 0x3FFFFF {
                return true;
            }
        }

        false
    }
}

#[derive(Debug, Clone, Copy, Encode, Decode)]
struct UnlGamtecRegMapper {
    regs: [u8; 3],
    page: Option<NonZeroU8>,
}

impl UnlGamtecRegMapper {
    fn process_regs(&mut self) {
        // First register: operand
        // Second register: operation
        // Third register: result
        match self.regs[1] & 0b11 {
            0 => {
                // Shift operand to the left by 1
                self.regs[2] = self.regs[0] << 1;
            }
            1 => {
                // Shift operand to the right by 1
                self.regs[2] = self.regs[0] >> 1;
            }
            2 => {
                // Swap nibbles of the operand.
                self.regs[2] = self.regs[0].rotate_left(4);
            }
            3 => {
                // Swap bits of the operand.
                self.regs[2] = self.regs[0].reverse_bits();
            }
            _ => unreachable!(),
        }
    }

    fn translate_rom(self, address: u32) -> u32 {
        match self.page {
            Some(page) => {
                if address < 0x0FFFFF {
                    address | (u32::from(page.get()) << 15)
                } else {
                    address
                }
            }
            None => address,
        }
    }

    #[must_use]
    pub fn new() -> Self {
        Self { regs: [0_u8; 3], page: None }
    }

    pub fn read_byte(self, address: u32, rom: &Rom, _external: &ExternalMemory) -> Option<u8> {
        if address & 0xF00000 == 0x600000 {
            // check if the read is for the 4th register, since that doesn't exist.
            if address & 0b110 == 0b110 {
                return Some(0);
            }

            if address & 1 == 1 {
                Some(self.regs[((address & 0b110) >> 1) as usize])
            } else {
                Some(0)
            }
        } else {
            rom.read_byte(self.translate_rom(address))
        }
    }

    pub fn read_word(self, address: u32, rom: &Rom, _external: &ExternalMemory) -> Option<u16> {
        if address & 0xF00000 == 0x600000 {
            // check if the read is for the 4th register, since that doesn't exist.
            if address & 0b110 == 0b110 {
                return Some(0);
            }

            Some(u16::from(self.regs[((address & 0b110) >> 1) as usize]))
        } else {
            rom.read_word(self.translate_rom(address))
        }
    }

    pub fn write_byte(&mut self, address: u32, value: u8, _external: &mut ExternalMemory) {
        if address > 0x6FFFFF {
            log::debug!("ROM changed page. (value: {value:02X})");

            self.page = NonZeroU8::new(value & 0x3F);
            return;
        }

        if address & 0xF00000 == 0x600000 && address & 1 == 1 {
            let reg = ((address & 0b110) >> 1) as usize;

            if reg > 2 {
                return;
            }

            self.regs[reg] = value;

            self.process_regs();
        }
    }

    pub fn write_word(&mut self, address: u32, value: u16, _external: &mut ExternalMemory) {
        if address > 0x6FFFFF {
            log::debug!("ROM changed page. (value: {:02X})", value as u8);

            self.page = NonZeroU8::new((value & 0x3F) as u8);
        }

        if address & 0xF00000 == 0x600000 {
            let reg = ((address & 0b110) >> 1) as usize;

            if reg > 2 {
                return;
            }

            self.regs[reg] = value as u8;

            self.process_regs();
        }
    }
}

#[derive(Debug, Clone, Encode, Decode)]
enum Mapper {
    Basic(BasicMapper),
    Ssf(SsfMapper),
    Svp(Box<Svp>),
    // TODO this mapper is probably not implemented correctly - seems to have ROM banking
    UnlRockmanX3,
    // constant bytes mapped over $400000-$400006
    UnlGamtec([u8; 4]),
    // register-based mapper over $600000-$600005
    UnlGamtecReg(UnlGamtecRegMapper),
}

impl Mapper {
    fn read_byte(&mut self, address: u32, rom: &Rom, external: &ExternalMemory) -> Option<u8> {
        match self {
            Self::Basic(mapper) => mapper.read_byte(address, rom, external),
            Self::Ssf(mapper) => mapper.read_byte(address, rom, external),
            Self::Svp(svp) => {
                let word = svp.m68k_read(address, &rom.0);
                let byte = if !address.bit(0) { word.msb() } else { word.lsb() };
                Some(byte)
            }
            Self::UnlRockmanX3 => rom.read_byte(address),
            Self::UnlGamtec(words) => {
                if address & 0xFFFF00 == 0x400000 {
                    if address & 1 == 1 {
                        // odd addresses should return 0
                        Some(0)
                    } else {
                        Some(words[((address & 0b110) >> 1) as usize])
                    }
                } else {
                    rom.read_byte(address)
                }
            }
            Self::UnlGamtecReg(mapper) => mapper.read_byte(address, rom, external),
        }
    }

    fn read_word(&mut self, address: u32, rom: &Rom, external: &ExternalMemory) -> Option<u16> {
        match self {
            Self::Basic(mapper) => mapper.read_word(address, rom, external),
            Self::Ssf(mapper) => mapper.read_word(address, rom, external),
            Self::Svp(svp) => Some(svp.m68k_read(address, &rom.0)),
            Self::UnlRockmanX3 => {
                match address {
                    // The unlicensed Rockman X3 port depends on $A13000 reads returning a value where the lower
                    // 4 bits are $C or else it will immediately crash and display "decode error"
                    0xA13000 => Some(0xC),
                    _ => rom.read_word(address),
                }
            }
            Self::UnlGamtec(words) => {
                // some games read from the mapper using word accesses, the rest should be using
                // byte accesses.
                if address & 0xFFFF00 == 0x400000 {
                    Some(u16::from(words[((address & 0b110) >> 1) as usize]) << 8)
                } else {
                    rom.read_word(address)
                }
            }
            Self::UnlGamtecReg(mapper) => mapper.read_word(address, rom, external),
        }
    }

    fn peek_word(&self, address: u32, rom: &Rom, external: &ExternalMemory) -> Option<u16> {
        match self {
            Self::Basic(mapper) => mapper.read_word(address, rom, external),
            Self::Ssf(mapper) => mapper.read_word(address, rom, external),
            Self::Svp(svp) => Some(svp.m68k_peek(address, &rom.0)),
            Self::UnlRockmanX3 | Self::UnlGamtec(..) => rom.read_word(address),
            Self::UnlGamtecReg(mapper) => mapper.read_word(address, rom, external),
        }
    }

    fn write_byte(&mut self, address: u32, value: u8, external: &mut ExternalMemory) {
        match self {
            Self::Basic(mapper) => mapper.write_byte(address, value, external),
            Self::Ssf(mapper) => mapper.write_byte(address, value, external),
            Self::Svp(svp) => svp.m68k_write_byte(address, value),
            Self::UnlRockmanX3 | Self::UnlGamtec(..) => {}
            Self::UnlGamtecReg(mapper) => mapper.write_byte(address, value, external),
        }
    }

    fn write_word(&mut self, address: u32, value: u16, external: &mut ExternalMemory) {
        match self {
            Self::Basic(mapper) => mapper.write_word(address, value, external),
            Self::Ssf(mapper) => mapper.write_word(address, value, external),
            Self::Svp(svp) => svp.m68k_write_word(address, value),
            Self::UnlRockmanX3 | Self::UnlGamtec(..) => {}
            Self::UnlGamtecReg(mapper) => mapper.write_word(address, value, external),
        }
    }

    fn write_register_byte(&mut self, address: u32, value: u8) {
        match self {
            Self::Basic(mapper) => mapper.write_register(address, value),
            Self::Ssf(mapper) => mapper.write_register(address, value),
            Self::Svp(svp) => svp.m68k_write_byte(address, value),
            Self::UnlRockmanX3 | Self::UnlGamtec(..) | Self::UnlGamtecReg(..) => {}
        }
    }

    fn write_register_word(&mut self, address: u32, value: u16) {
        match self {
            Self::Basic(mapper) => mapper.write_register(address | 1, value as u8),
            Self::Ssf(mapper) => mapper.write_register(address | 1, value as u8),
            Self::Svp(svp) => svp.m68k_write_word(address, value),
            Self::UnlRockmanX3 | Self::UnlGamtec(..) | Self::UnlGamtecReg(..) => {}
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Basic(..) => "Basic",
            Self::Ssf(..) => "SSF",
            Self::Svp(..) => "SVP",
            Self::UnlRockmanX3 => "Unlicensed Rockman X3 (counterfeit)",
            Self::UnlGamtec(..) => "Unlicensed Gamtec/Chuanpu",
            Self::UnlGamtecReg(..) => "Unlicensed Gamtec/Chuanpu (register-based)",
        }
    }
}

pub trait GenesisRegionExt: Sized + Copy {
    #[must_use]
    fn from_rom(rom: &[u8]) -> Option<Self>;
}

impl GenesisRegionExt for GenesisRegion {
    fn from_rom(rom: &[u8]) -> Option<Self> {
        // European games with incorrect region headers that indicate US or JP support
        const DEFAULT_EUROPE_CHECKSUMS: &[u32] = &[
            0x28165BD1, // Alisia Dragoon (Europe)
            0x224256C7, // Andre Agassi Tennis (Europe)
            0x90F5C2B7, // Brian Lara Cricket (Europe)
            0xEB8F4374, // Indiana Jones and the Last Crusade (Europe)
            0xD97D1699, // International Rugby (Europe)
            0xC0DCE0E5, // Midway Presents Arcade's Greatest Hits (Europe)
            0x924E57D3, // Olympic Gold (Europe)
            0xFA537A45, // Winter Olympics (Europe)
            0xDACA01C3, // World Class Leader Board (Europe)
            0x4C926BF6, // Nuance Xmas-Intro 2024
            0x0F51DD6A, // Chaekopon by Limp Ninja
        ];

        // Unlicensed Taiwanese games with no header.
        const DEFAULT_NTSC_CHECKSUMS: &[u32] = &[
            0x095B9A15, // Ya Se Chuan Shuo
            0x188DA9F0, // Rockman X3 (original)
            0xF26F88D1, // Soul Blade
            0x4820A161, // Super Bubble Bobble
            0xC37E6858, // Chaoji Poker
            0xDECDF740, // Huan Le Tao Qi Shu - Smart Mouse
            0xF75519DC, // Top Fighter 2000 MK VIII
            0xB11BD611, // Soul Edge VS Samurai Spirits
            0x796882B8, // Mulan
            0x30F7031F, // Pocket Monsters II
            0x413DFEE2, // Super King Kong 99
            0x8E7D9177, // Super Donkey Kong 99
            0xE5785D45, // Gunfight 3-in-1
            0xFE187C5D, // Pokemon Stadium
        ];

        if DEFAULT_EUROPE_CHECKSUMS.contains(&CRC.checksum(rom)) {
            return Some(GenesisRegion::Pal);
        }

        if DEFAULT_NTSC_CHECKSUMS.contains(&CRC.checksum(rom)) {
            return Some(GenesisRegion::NtscJp);
        }

        // $100 contains the system name
        // If it's "SEGA GENESIS" instead of "SEGA MEGA DRIVE", ignore region string and assume US
        if &rom[0x100..0x100 + b"SEGA GENESIS".len()] == b"SEGA GENESIS" {
            return Some(GenesisRegion::NtscUs);
        }

        // Shadow Squadron / Stellar Assault (UE) reports its region as E in the header,
        // but it's NTSC-compatible; prefer Americas if region is not forced so it will run at
        // 60Hz instead of 50Hz
        if &rom[0x180..0x18E] == "GM MK-84509-00".as_bytes() {
            return Some(GenesisRegion::NtscUs);
        }

        if &rom[0x1F0..0x1F6] == b"EUROPE" {
            // Another World (E) has the string "EUROPE" in the region section; special case this
            // so that it's not detected as U (this game does not work with NTSC timings)
            return Some(GenesisRegion::Pal);
        }

        let region_bytes = &rom[0x1F0..0x1F3];

        // Prefer Americas if region code contains a 'U'
        if region_bytes.contains(&b'U') {
            return Some(GenesisRegion::NtscUs);
        }

        // Otherwise, prefer Japan if it contains a 'J'
        if region_bytes.contains(&b'J') {
            return Some(GenesisRegion::NtscJp);
        }

        // Finally, prefer Europe if it contains an 'E'
        if region_bytes.contains(&b'E') {
            return Some(GenesisRegion::Pal);
        }

        // If region code contains neither a 'U' nor a 'J', treat it as a hex char
        let c = region_bytes[0] as char;
        let value = u8::from_str_radix(&c.to_string(), 16).ok()?;
        if value.bit(2) {
            // Bit 2 = Americas
            Some(GenesisRegion::NtscUs)
        } else if value.bit(0) {
            // Bit 0 = Asia
            Some(GenesisRegion::NtscJp)
        } else if value.bit(3) {
            // Bit 3 = Europe
            Some(GenesisRegion::Pal)
        } else {
            // Invalid
            None
        }
    }
}

#[derive(Debug, Clone, Encode, Decode)]
pub struct CartridgeMetadata {
    pub program_title: String,
    pub region: GenesisRegion,
    // If the game has known issues when sprite limits are removed (e.g. Sonic 1)
    pub sprite_limit_compatibility_issues: bool,
    pub six_button_incompatible: bool,
}

type CartridgeCheatOverrides = CheatWordOverrides<0x000000, 0x3FFFFF>;

#[derive(Debug, Clone, Encode, Decode, PartialClone)]
pub struct Cartridge {
    #[partial_clone(default)]
    rom: Rom,
    external: ExternalMemory,
    mapper: Mapper,
    forced_region: Option<GenesisRegion>,
    metadata: CartridgeMetadata,
    cheat_overrides: CartridgeCheatOverrides,
}

const TRIPLE_PLAY_GOLD_SERIAL: &[u8] = b"T-172116";
const TRIPLE_PLAY_96_SERIAL: &[u8] = b"T-172026";

const QUACKSHOT_REV_A_SERIAL: &[u8] = b"GM 00004054-01";

const ROCKMAN_X3_CHECKSUM: u32 = 0x3EE639F0;

impl Cartridge {
    #[must_use]
    pub fn new(
        rom_bytes: Vec<u8>,
        initial_ram_bytes: Option<Vec<u8>>,
        forced_region: Option<GenesisRegion>,
        cheat_codes: &[(u32, u16)],
    ) -> Self {
        // Take checksum before potentially byteswapping the ROM
        let checksum = CRC.checksum(&rom_bytes);
        log::info!("ROM CRC32: {checksum:08X}");

        let mut rom_bytes = ensure_rom_in_expected_format(rom_bytes);

        let region = GenesisRegion::from_rom(&rom_bytes).unwrap_or_else(|| {
            log::warn!("Unable to determine cartridge region from ROM header; using NTSC US");
            GenesisRegion::NtscUs
        });

        log::info!("Cartridge region: {region:?}");

        let external_memory = ExternalMemory::from_rom(&rom_bytes, checksum, initial_ram_bytes);

        let serial_number = &rom_bytes[0x183..0x18B];
        let is_triple_play = rom_bytes.len() >= 0x300000
            && (serial_number == TRIPLE_PLAY_GOLD_SERIAL || serial_number == TRIPLE_PLAY_96_SERIAL);
        if is_triple_play {
            fix_triple_play_rom(&mut rom_bytes);
        }

        // Initialize ram_mapped to true if external memory is present and the address range is past
        // the end of ROM, _or_ if the cartridge has EEPROM (some >2MB EEPROM games depend on this).
        // Some games with cartridge RAM will never write to $A130F1, assuming RAM is always mapped.
        //
        // Special case Triple Play because its RAM is mapped to $200000-$20FFFF while ROM is mapped
        // to $000000-$1FFFFF + $300000-$3FFFFF, and it never writes to $A130F1
        let external_present = !matches!(external_memory, ExternalMemory::None);
        let is_eeprom = matches!(external_memory, ExternalMemory::Eeprom { .. });
        let ram_start_past_rom = external_memory.address_range().start >= rom_bytes.len() as u32;
        let initial_ram_mapped =
            external_present && (ram_start_past_rom || is_eeprom || is_triple_play);

        let serial_number = &rom_bytes[0x183..0x18B];
        let mapper = if is_virtua_racing(serial_number) {
            // Only one game uses the SVP, Virtua Racing
            Mapper::Svp(Box::new(Svp::new()))
        } else if SsfMapper::should_use(&rom_bytes) {
            Mapper::Ssf(SsfMapper::new(initial_ram_mapped))
        } else if checksum == ROCKMAN_X3_CHECKSUM {
            Mapper::UnlRockmanX3
        } else if let Some(mapper) = is_unl_gamtec(checksum) {
            mapper
        } else {
            Mapper::Basic(BasicMapper::new(initial_ram_mapped))
        };

        log::info!("Using mapper {}", mapper.name());

        if rom_bytes.len() == 0x80000 && &rom_bytes[0x180..0x18E] == QUACKSHOT_REV_A_SERIAL {
            rom_bytes = fix_quackshot_rev_a_rom(rom_bytes);
        }

        let program_title = parse_title_from_header(&rom_bytes, region);
        let sprite_limit_compatibility_issues = has_sprite_limit_compatibility_issues(&rom_bytes);
        let six_button_incompatible_game = is_six_button_incompatible(&rom_bytes);

        let metadata = CartridgeMetadata {
            program_title,
            region,
            sprite_limit_compatibility_issues,
            six_button_incompatible: six_button_incompatible_game,
        };

        let cheat_overrides = CartridgeCheatOverrides::new(cheat_codes);

        Self {
            rom: Rom::new(rom_bytes),
            external: external_memory,
            mapper,
            forced_region,
            metadata,
            cheat_overrides,
        }
    }

    #[inline]
    pub fn read<const WORD: bool>(&mut self, address: u32, open_bus: u16) -> u16 {
        if WORD {
            self.read_word(address, open_bus)
        } else {
            self.read_byte(address, open_bus).into()
        }
    }

    #[inline]
    pub fn read_byte(&mut self, address: u32, open_bus: u16) -> u8 {
        if let Some(cheat) = self.cheat_overrides.get(address) {
            return cheat.to_be_bytes()[(address & 1) as usize];
        }

        self.mapper
            .read_byte(address, &self.rom, &self.external)
            .unwrap_or_else(|| open_bus.to_be_bytes()[(address & 1) as usize])
    }

    #[inline]
    pub fn read_word(&mut self, address: u32, open_bus: u16) -> u16 {
        if let Some(cheat) = self.cheat_overrides.get(address) {
            return cheat;
        }

        self.mapper.read_word(address, &self.rom, &self.external).unwrap_or(open_bus)
    }

    #[inline]
    pub fn read_word_for_dma(&mut self, address: u32, open_bus: &mut u16) -> u16 {
        // SVP cartridge memory has the same delay issue as Sega CD word RAM; Virtua Racing sets
        // DMA source address 2 higher than the "correct" address
        match &mut self.mapper {
            Mapper::Svp(svp) => mem::replace(open_bus, svp.m68k_read(address, &self.rom.0)),
            _ => {
                *open_bus = self.read_word(address, *open_bus);
                *open_bus
            }
        }
    }

    #[inline]
    pub fn write<const WORD: bool>(&mut self, address: u32, value: u16) {
        if WORD {
            self.write_word(address, value);
        } else {
            self.write_byte(address, value as u8);
        }
    }

    #[inline]
    pub fn write_byte(&mut self, address: u32, value: u8) {
        match address {
            0x000000..=0x7FFFFF => {
                self.mapper.write_byte(address, value, &mut self.external);
            }
            0xA13000..=0xA15FFF => {
                self.mapper.write_register_byte(address, value);
            }
            _ => {
                log::debug!("Write to invalid cartridge address: {address:06X} {value:02X}");
            }
        }
    }

    #[inline]
    pub fn write_word(&mut self, address: u32, value: u16) {
        match address {
            0x000000..=0x7FFFFF => {
                self.mapper.write_word(address, value, &mut self.external);
            }
            0xA13000..=0xA15FFF => {
                self.mapper.write_register_word(address, value);
            }
            _ => {
                log::debug!("Write to invalid cartridge address: {address:06X} {value:04X}");
            }
        }
    }

    #[must_use]
    #[inline]
    pub fn region(&self) -> GenesisRegion {
        self.forced_region.unwrap_or(self.metadata.region)
    }

    #[inline]
    pub fn tick(&mut self, m68k_cycles: u32) {
        if let Mapper::Svp(svp) = &mut self.mapper {
            svp.tick(&self.rom.0, m68k_cycles);
        }
    }

    #[must_use]
    pub fn take_rom(&mut self) -> Vec<u8> {
        let words = mem::take(&mut self.rom.0);
        words_to_bytes(words)
    }

    pub fn take_rom_from(&mut self, other: &mut Self) {
        self.rom = mem::take(&mut other.rom);
    }

    #[inline]
    #[must_use]
    pub fn external_ram(&self) -> &[u8] {
        self.external.get_memory()
    }

    #[inline]
    #[must_use]
    pub fn is_ram_persistent(&self) -> bool {
        self.external.is_persistent()
    }

    #[inline]
    #[must_use]
    pub fn get_and_clear_ram_dirty(&mut self) -> bool {
        self.external.get_and_clear_dirty_bit()
    }

    #[inline]
    #[must_use]
    pub fn metadata(&self) -> &CartridgeMetadata {
        &self.metadata
    }

    #[inline]
    #[must_use]
    pub fn program_title(&self) -> &str {
        &self.metadata.program_title
    }

    pub fn reload_config(&mut self, config: &GenesisEmulatorConfig) {
        self.forced_region = config.forced_region;
        self.cheat_overrides.update_cheat_codes(&config.cheat_codes);
    }

    #[must_use]
    pub fn peek_word(&self, address: u32) -> u16 {
        self.mapper.peek_word(address, &self.rom, &self.external).unwrap_or(0xFFFF)
    }

    #[must_use]
    pub fn debug_rom_view(&mut self) -> &mut [u16] {
        self.rom.0.as_mut()
    }

    #[must_use]
    pub fn debug_ram_view(&mut self) -> Option<DebugBytesView<'_>> {
        self.external.debug_ram_view()
    }
}

fn ensure_rom_in_expected_format(mut rom: Vec<u8>) -> Vec<u8> {
    // For very tiny ROMs, pad to 1KB before doing anything else
    // e.g. "Mona in 344 bytes" demo
    const MIN_ROM_LEN: usize = 1024;

    if rom.len() < MIN_ROM_LEN {
        jgenesis_common::rom::mirror_to_next_power_of_two(&mut rom);

        while rom.len() < MIN_ROM_LEN {
            for i in 0..rom.len() {
                rom.push(rom[i]);
            }
        }
    }

    rom = remove_copier_header(rom);
    rom = deinterleave_rom(rom);
    ensure_big_endian(rom)
}

fn remove_copier_header(rom: Vec<u8>) -> Vec<u8> {
    // Some older ROMs contain a useless 512-byte copier header; remove it if present
    if rom.len() & 0x3FF != 0x200 {
        // ROM length is not off by 512 from a reasonable number
        return rom;
    }

    // TMSS header is normally at $100-$103, would be at $303-$304 with the 512-byte header
    let tmss_header = &rom[0x300..0x304];

    // Interleaved header bytes are normally at $80-$81 for even and $2080-$2081 for odd
    let interleaved_tmss_even = &rom[0x0280..0x0282];
    let interleaved_tmss_odd = &rom[0x2280..0x2282];

    if tmss_header != b"SEGA"
        && tmss_header != b"ESAG"
        && !(interleaved_tmss_even == b"EA" && interleaved_tmss_odd == b"SG")
    {
        // Removing the copier header would not produce a valid TMSS header
        return rom;
    }

    log::info!("ROM image appears to have a 512-byte copier header; removing it");

    rom.into_iter().skip(512).collect()
}

fn ensure_big_endian(mut rom: Vec<u8>) -> Vec<u8> {
    // Every licensed game contains the ASCII string "SEGA" at $100-$104 in ROM
    // If the string "ESAG" is detected there, byteswap the ROM
    if &rom[0x100..0x104] == "ESAG".as_bytes() {
        log::info!("Byteswapping ROM because it appears to be little-endian");

        for chunk in rom.as_chunks_mut::<2>().0 {
            chunk.swap(0, 1);
        }
    }

    rom
}

fn deinterleave_rom(rom: Vec<u8>) -> Vec<u8> {
    // Some older ROM images, usually with the .smd file extension, are interleaved.
    // This format consists of 16KB blocks where each block contains 8KB of even bytes followed by
    // 8KB of odd bytes.
    if !rom.len().is_multiple_of(16 * 1024) {
        // Interleaved ROM sizes should always be a multiple of 16KB
        return rom;
    }

    if &rom[0x100..0x104] == b"SEGA" || &rom[0x100..0x104] == b"ESAG" {
        // ROM image already contains valid TMSS text; don't try to deinterleave
        return rom;
    }

    if &rom[0x0080..0x0082] != b"EA" || &rom[0x2080..0x2082] != b"SG" {
        // Deinterleaving would not produce valid TMSS text; don't try to deinterleave
        return rom;
    }

    log::info!("ROM image appears to be interleaved; deinterleaving it");

    let mut deinterleaved = vec![0; rom.len()];
    for block_addr in (0..rom.len()).step_by(0x4000) {
        for i in 0..0x2000 {
            deinterleaved[block_addr + 2 * i] = rom[block_addr + 0x2000 + i];
            deinterleaved[block_addr + 2 * i + 1] = rom[block_addr + i];
        }
    }

    deinterleaved
}

fn fix_triple_play_rom(rom: &mut Vec<u8>) {
    // Triple Play expects the third MB of the ROM to be mapped to $300000-$3FFFFF instead
    // of $200000-$2FFFFF; accomplish this by duplicating the data
    if rom.len() < 0x400000 {
        rom.extend(iter::repeat_n(0xFF, 0x400000 - rom.len()));
    }

    let (first, second) = rom.split_at_mut(0x300000);
    second[..0x100000].copy_from_slice(&first[0x200000..0x300000]);
}

fn fix_quackshot_rev_a_rom(rom: Vec<u8>) -> Vec<u8> {
    // QuackShot (Rev A) is a 512KB ROM with an unusual ROM address mapping:
    //   $000000-$0FFFFF: First 256KB of ROM mirrored 4x
    //   $100000-$1FFFFF: Second 256KB of ROM mirrored 4x
    // Rather than implement custom mapping logic, just remap the ROM while loading it
    let mut remapped_rom = vec![0; 0x200000];
    for i in (0x000000..0x100000).step_by(0x40000) {
        remapped_rom[i..i + 0x40000].copy_from_slice(&rom[..0x40000]);
        remapped_rom[i + 0x100000..i + 0x140000].copy_from_slice(&rom[0x40000..]);
    }

    remapped_rom
}

#[must_use]
#[allow(clippy::missing_panics_doc, clippy::items_after_statements)]
pub fn parse_title_from_header(rom: &[u8], region: GenesisRegion) -> String {
    let addr = match region {
        GenesisRegion::NtscUs | GenesisRegion::Pal => 0x0150,
        GenesisRegion::NtscJp => 0x0120,
    };
    let bytes = &rom[addr..addr + 48];
    let title = bytes.iter().copied().map(|b| b as char).collect::<String>();

    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" +").unwrap());
    RE.replace_all(title.trim(), " ").into()
}

fn is_virtua_racing(serial_number: &[u8]) -> bool {
    serial_number == b"MK-1229 " || serial_number == b"G-7001  "
}

fn has_sprite_limit_compatibility_issues(rom: &[u8]) -> bool {
    const SERIAL_NUMBERS: &[&[u8]] = &[
        b"GM 00001009", // Sonic the Hedgehog (USA, Europe)
        b"GM 00004049", // Sonic the Hedgehog (Japan, Europe, Korea)
    ];

    let serial_number = &rom[0x180..0x18B];
    SERIAL_NUMBERS.contains(&serial_number)
}

#[must_use]
pub fn is_six_button_incompatible(rom: &[u8]) -> bool {
    // List of games from https://segaretro.org/Six_Button_Control_Pad_(Mega_Drive)
    const SERIAL_NUMBERS: &[&[u8]] = &[
        b"GM_T-081056", // Arch Rivals - The Arcade Game (USA, Europe)
        b"GM T-49116 ", // Beast Wrestler (USA)
        b"GM T-74023-", // Double Dragon II - The Revenge (Japan)
        b"GM T-50156 ", // The Faery Tale Adventure (USA, Europe)
        b"GM 00004016", // Forgotten Worlds (World)
        b"GM 00001122", // Golden Axe II (World)
        b"T-88056-50 ", // International Rugby (Europe)
        b"GM T-50016 ", // John Madden Football (USA, Europe)
        b"GM T-103026", // King of the Monsters (USA)
        b"GM G-4104 0", // King of the Monsters (Japan)
        b"GM MK-1086-", // King of the Monsters (Europe)
        b"GM MK-1210 ", // Mario Lemieux Hockey (USA, Europe)
        b"GM T-48036 ", // Ms. Pac-Man (USA, Europe)
        b"GM  T-79016", // Olympic Gold (Japan, USA, Europe)
        b"GM T-113106", // Second Samurai (Europe)
        b"GM T-50216 ", // Starflight (USA, Europe)
        b"GM T-95026-", // Sunset Riders (USA, Europe)
        b"GM T-70015-", // The Terminator (USA, Europe) (Sega CD)
    ];

    let serial_number = &rom[0x180..0x18B];
    SERIAL_NUMBERS.contains(&serial_number)
}

fn is_unl_gamtec(crc: u32) -> Option<Mapper> {
    macro_rules! gamtec {
        ($arr:expr) => {
            Some(Mapper::UnlGamtec($arr))
        };
    }

    match crc {
        // Ya Se Chuan Shuo
        0x095B9A15 => gamtec!([0x63, 0x98, 0xC9, 0x18]),
        // Rockman X3 (original)
        // Soul Blade
        0x188DA9F0 | 0xF26F88D1 => gamtec!([0x63, 0x98, 0xC9, 0xF0]),
        // Super Bubble Bobble
        0x4820A161 => gamtec!([0x55, 0x0F, 0x00, 0x00]),
        // Chaoji Poker
        // Huan Le Tao Qi Shu - Smart Mouse
        0xC37E6858 | 0xDECDF740 => gamtec!([0x55, 0x0F, 0xAA, 0xF0]),
        // Top Fighter 2000 MK VIII
        // Soul Edge VS Samurai Spirits
        // Mulan
        // Pocket Monsters II
        // Super King Kong 99
        // Super Donkey Kong 99
        // Gunfight 3-in-1
        // Pokemon Stadium
        0xF75519DC | 0xB11BD611 | 0x796882B8 | 0x30F7031F | 0x413DFEE2 | 0x8E7D9177
        | 0xE5785D45 | 0xFE187C5D => Some(Mapper::UnlGamtecReg(UnlGamtecRegMapper::new())),
        _ => None,
    }
}
