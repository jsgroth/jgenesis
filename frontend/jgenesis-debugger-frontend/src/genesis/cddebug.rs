use crate::fake_checkbox;
use egui::{Grid, ScrollArea, Ui, Window};
use segacd_core::api::debug::SegaCdDebugState;

pub const WINDOW_TITLE: &str = "CDD/CDC State";

pub fn render_debug_window(ui: &mut Ui, debug: &SegaCdDebugState, open: &mut bool) {
    Window::new(WINDOW_TITLE)
        .open(open)
        .constrain(false)
        .resizable(true)
        .default_pos(crate::rand_window_pos())
        .show(ui.ctx(), |ui| {
            let cdd = debug.cdd();
            let cdc = debug.cdc().debug_view();

            ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                ui.heading("CDD");
                Grid::new("cdd_debug_grid").num_columns(2).show(ui, |ui| {
                    ui.label("State");
                    ui.label(cdd.state.as_ref());
                    ui.end_row();

                    ui.label("Playing audio");
                    fake_checkbox(cdd.playing_audio, ui);
                    ui.end_row();

                    ui.label("Current track");
                    ui.label(cdd.position.track_number.to_string());
                    ui.end_row();

                    ui.label("Current time (Absolute)");
                    ui.label(cdd.position.absolute.to_string());
                    ui.end_row();

                    ui.label("Current time (Relative)");
                    ui.label(cdd.position.relative.to_string());
                    ui.end_row();

                    ui.label("Fader volume (Target)");
                    ui.label(format!("0x{:03X}", cdd.fader_volume));
                    ui.end_row();

                    ui.label("Fader volume (Current)");
                    ui.label(format!("0x{:03X}", cdd.current_volume));
                    ui.end_row();

                    ui.label("Raw CDD status");
                    ui.label(format!("{:02X?}", cdd.raw_status));
                    ui.end_row();
                });

                ui.separator();

                ui.heading("CDC");
                Grid::new("cdc_debug_grid").num_columns(2).show(ui, |ui| {
                    ui.label("Selected register");
                    ui.label(format!("0x{:02X}", cdc.selected_register()));
                    ui.end_row();

                    ui.label("DBC (Data byte counter)");
                    ui.label(format!("0x{:04X}", cdc.data_byte_counter()));
                    ui.end_row();

                    ui.label("DAC (Data address counter)");
                    ui.label(format!("0x{:04X}", cdc.data_address_counter()));
                    ui.end_row();

                    ui.label("PT (Block pointer)");
                    ui.label(format!("0x{:04X}", cdc.block_pointer()));
                    ui.end_row();

                    ui.label("WA (Write address)");
                    ui.label(format!("0x{:04X}", cdc.write_address()));
                    ui.end_row();

                    ui.label("Device destination");
                    ui.label(cdc.device_destination());
                    ui.end_row();

                    ui.label("DMA destination address");
                    ui.label(format!("0x{:05X}", cdc.dma_address()));
                    ui.end_row();

                    ui.label("DECEN (Decoder enabled)");
                    fake_checkbox(cdc.decoder_enabled(), ui);
                    ui.end_row();

                    ui.label("WRRQ (Decoder writes enabled)");
                    fake_checkbox(cdc.decoder_writes_enabled(), ui);
                    ui.end_row();

                    ui.label("DOUTEN (Data out enabled)");
                    fake_checkbox(cdc.data_out_enabled(), ui);
                    ui.end_row();

                    ui.label("DECIEN (Decoder interrupt enabled)");
                    fake_checkbox(cdc.decoder_interrupt_enabled(), ui);
                    ui.end_row();

                    ui.label("Decoder interrupt pending");
                    fake_checkbox(cdc.decoder_interrupt_pending(), ui);
                    ui.end_row();

                    ui.label("DTEIEN (Data transfer end interrupt enabled)");
                    fake_checkbox(cdc.transfer_end_interrupt_enabled(), ui);
                    ui.end_row();

                    ui.label("Data transfer end interrupt pending");
                    fake_checkbox(cdc.transfer_end_interrupt_pending(), ui);
                    ui.end_row();

                    ui.label("DTEN (Data transfer enabled)");
                    fake_checkbox(cdc.data_transfer_in_progress(), ui);
                    ui.end_row();

                    ui.label("EDT (End of data transfer)");
                    fake_checkbox(cdc.end_of_data_transfer(), ui);
                    ui.end_row();
                });
            });
        });
}
