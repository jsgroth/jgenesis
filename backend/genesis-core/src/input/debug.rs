use crate::input::{ControllerState, InputState, Pins};
use jgenesis_common::define_bit_enum;
use jgenesis_common::num::GetBit;

define_bit_enum!(PinDirection, [Input, Output]);

#[derive(Debug, Clone, Copy)]
pub struct PinDebugState {
    pub direction: PinDirection,
    pub value: bool,
}

#[derive(Debug, Clone)]
pub enum ControllerDebugState {
    ThreeButton,
    SixButton { counter: u8 },
    MegaMouse { counter: u8, latched_x: i16, latched_y: i16 },
    Xe1ap { counter: u8, latched_x: u8, latched_y: u8, latched_slider: u8, transfer_active: bool },
    None,
}

#[derive(Debug, Clone)]
pub struct PortDebugState {
    pub controller: ControllerDebugState,
    pub th: PinDebugState,
    pub tr: PinDebugState,
    pub tl: PinDebugState,
    pub d3: PinDebugState,
    pub d2: PinDebugState,
    pub d1: PinDebugState,
    pub d0: PinDebugState,
}

impl PortDebugState {
    fn new(pins: Pins, controller_state: &ControllerState) -> Self {
        let [th, tr, tl, d3, d2, d1, d0] = [6, 5, 4, 3, 2, 1, 0].map(|i| PinDebugState {
            direction: PinDirection::from_bit(pins.directions.bit(i)),
            value: pins.pins.bit(i),
        });

        let controller = match controller_state {
            ControllerState::ThreeButton(..) => ControllerDebugState::ThreeButton,
            ControllerState::SixButton(state) => {
                ControllerDebugState::SixButton { counter: state.counter() }
            }
            ControllerState::MegaMouse(state) => ControllerDebugState::MegaMouse {
                counter: state.counter(),
                latched_x: state.latched_x(),
                latched_y: state.latched_y(),
            },
            ControllerState::Xe1ap(state) => ControllerDebugState::Xe1ap {
                counter: state.counter(),
                latched_x: state.latched_analog_x(),
                latched_y: state.latched_analog_y(),
                latched_slider: state.latched_slider(),
                transfer_active: state.transfer_active(),
            },
            ControllerState::None => ControllerDebugState::None,
        };

        Self { controller, th, tr, tl, d3, d2, d1, d0 }
    }
}

#[derive(Debug, Clone)]
pub struct InputDebugState {
    pub p1: PortDebugState,
    pub p2: PortDebugState,
}

impl InputState {
    pub fn to_debug_state(&self) -> InputDebugState {
        InputDebugState {
            p1: PortDebugState::new(self.p1_pins, &self.p1_state),
            p2: PortDebugState::new(self.p2_pins, &self.p2_state),
        }
    }
}
