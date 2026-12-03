use egui::{Grid, ScrollArea, Ui, Window};
use genesis_core::{ControllerDebugState, InputDebugState, PinDirection};

pub const WINDOW_TITLE: &str = "Controller Ports";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ControllerPort {
    #[default]
    One,
    Two,
}

pub fn render_debug_window(
    ui: &mut Ui,
    state: &InputDebugState,
    port: &mut ControllerPort,
    open: &mut bool,
) {
    Window::new(WINDOW_TITLE)
        .open(open)
        .constrain(false)
        .resizable(true)
        .default_pos(crate::rand_window_pos())
        .show(ui.ctx(), |ui| {
            ui.horizontal(|ui| {
                ui.radio_value(port, ControllerPort::One, "Port 1");
                ui.radio_value(port, ControllerPort::Two, "Port 2");
            });

            let (port_label, port) = match port {
                ControllerPort::One => ("Port 1", &state.p1),
                ControllerPort::Two => ("Port 2", &state.p2),
            };

            ui.separator();

            ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                ui.heading("Pins");

                Grid::new(format!("{port_label}_pins_grid")).num_columns(3).show(ui, |ui| {
                    ui.heading("Pin");
                    ui.heading("Direction");
                    ui.heading("Value");
                    ui.end_row();

                    for (pin_label, pin) in [
                        ("TH", port.th),
                        ("TR", port.tr),
                        ("TL", port.tl),
                        ("D3", port.d3),
                        ("D2", port.d2),
                        ("D1", port.d1),
                        ("D0", port.d0),
                    ] {
                        ui.label(pin_label);
                        ui.label(match pin.direction {
                            PinDirection::Input => "Input",
                            PinDirection::Output => "Output",
                        });
                        ui.label(bool_str(pin.value));
                        ui.end_row();
                    }
                });

                ui.separator();

                let controller_label = match &port.controller {
                    ControllerDebugState::ThreeButton => "3-button Gamepad",
                    ControllerDebugState::SixButton { .. } => "6-button Gamepad",
                    ControllerDebugState::MegaMouse { .. } => "Mega Mouse",
                    ControllerDebugState::Xe1ap { .. } => "XE-1 AP",
                    ControllerDebugState::None => "None",
                };
                ui.heading(format!("Controller - {controller_label}"));

                match &port.controller {
                    ControllerDebugState::ThreeButton => {
                        three_button_view(ui, port.th.value, port_label);
                    }
                    &ControllerDebugState::SixButton { counter } => {
                        six_button_view(ui, port.th.value, counter, port_label);
                    }
                    &ControllerDebugState::MegaMouse { counter, latched_x, latched_y } => {
                        mega_mouse_view(ui, counter, latched_x, latched_y, port_label);
                    }
                    &ControllerDebugState::Xe1ap {
                        counter,
                        latched_x,
                        latched_y,
                        latched_slider,
                        transfer_active,
                    } => {
                        xe1ap_view(
                            ui,
                            counter,
                            latched_x,
                            latched_y,
                            latched_slider,
                            transfer_active,
                            port_label,
                        );
                    }
                    ControllerDebugState::None => {}
                }
            });
        });
}

fn bool_str(b: bool) -> &'static str {
    ["0", "1"][usize::from(b)]
}

fn three_button_view(ui: &mut Ui, th: bool, port_label: &str) {
    Grid::new(format!("{port_label}_controller_grid")).num_columns(2).show(ui, |ui| {
        ui.label("TH");
        ui.label(bool_str(th));
        ui.end_row();

        ui.label("Data");
        ui.label(if th { "B, C, D-Pad" } else { "A, Start" });
        ui.end_row();
    });
}

fn six_button_view(ui: &mut Ui, th: bool, counter: u8, port_label: &str) {
    Grid::new(format!("{port_label}_controller_grid")).num_columns(2).show(ui, |ui| {
        ui.label("Internal Counter");
        ui.label(counter.to_string());
        ui.end_row();

        ui.label("TH");
        ui.label(bool_str(th));
        ui.end_row();

        ui.label("Cycle Step");
        ui.label((2 * counter + u8::from(!th)).to_string());
        ui.end_row();

        ui.label("Data");
        ui.label(match (counter, th) {
            (0..=2 | 4, true) => "B, C, D-Pad",
            (0 | 1 | 4, false) => "A, Start",
            (2, false) => "A, Start, all 0s in low bits",
            (3, true) => "X, Y, Z, Mode",
            (3, false) => "A, Start, all 1s in low bits",
            _ => "(invalid)",
        });
        ui.end_row();
    });
}

fn mega_mouse_view(ui: &mut Ui, counter: u8, x: i16, y: i16, port_label: &str) {
    Grid::new(format!("{port_label}_controller_grid")).num_columns(2).show(ui, |ui| {
        ui.label("Counter");
        ui.label(counter.to_string());
        ui.end_row();

        ui.label("Data");
        ui.label(match counter {
            0 => "All 0s",
            1..=3 => "Mouse ID",
            4 => "Sign and overflow bits",
            5 => "Mouse buttons",
            6 => "X high",
            7 => "X low",
            8 => "Y high",
            9 => "Y low",
            _ => "(invalid)",
        });
        ui.end_row();

        ui.label("X");
        ui.label(x.to_string());
        ui.end_row();

        ui.label("Y");
        ui.label(y.to_string());
        ui.end_row();
    });
}

fn xe1ap_view(
    ui: &mut Ui,
    counter: u8,
    x: u8,
    y: u8,
    slider: u8,
    transfer_active: bool,
    port_label: &str,
) {
    Grid::new(format!("{port_label}_controller_grid")).num_columns(2).show(ui, |ui| {
        ui.label("Counter");
        ui.label(counter.to_string());
        ui.end_row();

        ui.label("Transfer Active");
        ui.label(transfer_active.to_string());
        ui.end_row();

        ui.label("Data");
        ui.label(match counter {
            0 => "E1, E2, Start, Select",
            1 => "A|A', B|B', C, D",
            2 => "X high",
            3 => "Y high",
            4 | 8 => "All 0s",
            5 => "Slider high",
            6 => "X low",
            7 => "Y low",
            9 => "Slider low",
            10 => "All 1s",
            11 => "A, B, A', B'",
            _ => "(invalid)",
        });
        ui.end_row();

        ui.label("Stick X");
        ui.label(x.to_string());
        ui.end_row();

        ui.label("Stick Y");
        ui.label(y.to_string());
        ui.end_row();

        ui.label("Slider");
        ui.label(slider.to_string());
        ui.end_row();
    });
}
