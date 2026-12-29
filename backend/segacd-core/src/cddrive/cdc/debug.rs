use crate::cddrive::cdc::{DeviceDestination, Rchip};

pub struct RchipDebugView<'rchip>(&'rchip Rchip);

impl RchipDebugView<'_> {
    #[must_use]
    pub fn selected_register(&self) -> u8 {
        self.0.register_address
    }

    #[must_use]
    pub fn dma_address(&self) -> u32 {
        self.0.dma_address
    }

    #[must_use]
    pub fn data_byte_counter(&self) -> u16 {
        self.0.data_byte_counter
    }

    #[must_use]
    pub fn data_address_counter(&self) -> u16 {
        self.0.data_address_counter
    }

    #[must_use]
    pub fn block_pointer(&self) -> u16 {
        self.0.block_pointer
    }

    #[must_use]
    pub fn write_address(&self) -> u16 {
        self.0.write_address
    }

    #[must_use]
    pub fn decoder_enabled(&self) -> bool {
        self.0.decoder_enabled
    }

    #[must_use]
    pub fn decoder_writes_enabled(&self) -> bool {
        self.0.decoder_writes_enabled
    }

    #[must_use]
    pub fn data_out_enabled(&self) -> bool {
        self.0.data_out_enabled
    }

    #[must_use]
    pub fn decoder_interrupt_enabled(&self) -> bool {
        self.0.decoder_interrupt_enabled
    }

    #[must_use]
    pub fn decoder_interrupt_pending(&self) -> bool {
        self.0.decoder_interrupt_pending
    }

    #[must_use]
    pub fn transfer_end_interrupt_enabled(&self) -> bool {
        self.0.transfer_end_interrupt_enabled
    }

    #[must_use]
    pub fn transfer_end_interrupt_pending(&self) -> bool {
        self.0.transfer_end_interrupt_pending
    }

    #[must_use]
    pub fn data_transfer_in_progress(&self) -> bool {
        self.0.data_transfer_in_progress
    }

    #[must_use]
    pub fn end_of_data_transfer(&self) -> bool {
        self.0.end_of_data_transfer
    }

    #[must_use]
    pub fn device_destination(&self) -> &'static str {
        match self.0.device_destination {
            DeviceDestination::None(_) => "None",
            DeviceDestination::MainCpuRegister => "Main CPU host data",
            DeviceDestination::SubCpuRegister => "Sub CPU host data",
            DeviceDestination::PrgRam => "PRG RAM",
            DeviceDestination::WordRam => "Word RAM",
            DeviceDestination::Pcm => "PCM waveform RAM",
        }
    }
}

impl Rchip {
    pub fn debug_view(&self) -> RchipDebugView<'_> {
        RchipDebugView(self)
    }
}
