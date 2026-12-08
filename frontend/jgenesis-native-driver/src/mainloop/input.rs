//! [`InputPoller`] implementation that receives inputs updates from another thread.

use jgenesis_common::frontend::InputPoller;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug)]
pub struct ThreadedInputPoller<Inputs> {
    cached: Inputs,
    locked: Arc<Mutex<Inputs>>,
    updated: Arc<AtomicBool>,
    rumble: Arc<AtomicU16>,
}

#[derive(Debug)]
pub struct ThreadedInputPollerHandle<Inputs> {
    cached: Inputs,
    locked: Arc<Mutex<Inputs>>,
    updated: Arc<AtomicBool>,
    rumble: Arc<AtomicU16>,
}

impl<Inputs: Clone + Eq> ThreadedInputPoller<Inputs> {
    pub fn new(initial_inputs: Inputs) -> Self {
        Self {
            cached: initial_inputs.clone(),
            locked: Arc::new(Mutex::new(initial_inputs)),
            updated: Arc::new(AtomicBool::new(false)),
            rumble: Arc::new(AtomicU16::new(0)),
        }
    }

    pub fn handle(&self) -> ThreadedInputPollerHandle<Inputs> {
        ThreadedInputPollerHandle {
            cached: self.cached.clone(),
            locked: Arc::clone(&self.locked),
            updated: Arc::clone(&self.updated),
            rumble: Arc::clone(&self.rumble),
        }
    }
}

impl<Inputs: Clone + Eq> ThreadedInputPollerHandle<Inputs> {
    pub fn update_inputs(&mut self, inputs: &Inputs) {
        if inputs == &self.cached {
            return;
        }

        self.cached = inputs.clone();
        *self.locked.lock().unwrap() = inputs.clone();
        self.updated.store(true, Ordering::Release);
    }

    pub fn take_rumble_intensity(&self) -> u16 {
        self.rumble.swap(0, Ordering::AcqRel)
    }
}

impl<Inputs: Clone + Eq> InputPoller<Inputs> for ThreadedInputPoller<Inputs> {
    fn poll(&mut self) -> &Inputs {
        if self.updated.load(Ordering::Relaxed)
            && self.updated.compare_exchange(true, false, Ordering::AcqRel, Ordering::Relaxed)
                == Ok(true)
        {
            self.cached = self.locked.lock().unwrap().clone();
        }

        &self.cached
    }

    fn set_rumble(&mut self, intensity: u16) {
        self.rumble.store(intensity, Ordering::Release);
    }
}
