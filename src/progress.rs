//! Shared state between a running analysis and whoever is watching it.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, bail};

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub stage: String,
    /// 0 to 1 within the stage, or `None` if it can't be measured.
    pub fraction: Option<f32>,
}

#[derive(Default)]
pub struct Progress {
    status: Mutex<Status>,
    cancelled: AtomicBool,
}

impl Progress {
    pub fn stage(&self, stage: &str) {
        self.set(stage, None);
    }

    pub fn set(&self, stage: &str, fraction: Option<f32>) {
        let mut status = self.status.lock().unwrap();
        stage.clone_into(&mut status.stage);
        status.fraction = fraction;
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// Errors once the user has cancelled; long loops call this to stop early.
    pub fn check(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            bail!("Cancelled.");
        }
        Ok(())
    }
}
