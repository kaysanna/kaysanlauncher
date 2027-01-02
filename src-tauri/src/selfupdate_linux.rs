//! Linux packages are updated by the package manager used to install them.

use serde::Serialize;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter};

#[derive(Serialize, Clone)]
pub struct UpdateStatus {
    pub phase: &'static str,
    pub text: String,
    pub version: Option<String>,
    pub progress: f32,
}

pub struct Updater {
    status: Mutex<UpdateStatus>,
}

pub const READY_TEXT: &str = "Linux updates are provided by your package manager";

impl Updater {
    pub fn new() -> Self {
        Self {
            status: Mutex::new(UpdateStatus {
                phase: "current",
                text: READY_TEXT.into(),
                version: None,
                progress: 0.0,
            }),
        }
    }

    pub fn status(&self) -> UpdateStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn check(&'static self, app: AppHandle) {
        let _ = app.emit("self-update", self.status());
    }

    pub fn restart_now(&self, _app: &AppHandle) -> Result<(), String> {
        Err("Update this Linux installation with its package manager.".into())
    }

    pub fn on_exit(&self) {}
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub fn log_error(_msg: &str) {}

pub fn cleanup_stages() {}

pub fn apply_from_args(_args: &[String]) -> bool {
    false
}
