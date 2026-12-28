use std::{
    collections::{BTreeMap, BTreeSet},
    fs::OpenOptions,
    io::{self, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::json;

#[cfg(all(test, any(unix, windows)))]
mod listener;
mod next_access;
mod next_connect;
mod next_routing;
mod shared_state;
mod state_codec;
pub mod transition_bootstrap;
pub mod transition_service;
pub mod transition_supervision;
pub mod transition_transfer;
mod upload_staging;

pub use next_access::Access as NextAccess;
pub use next_connect::NextRouter;
pub use transition_bootstrap::{
    BootstrapConfig, BootstrapError, ControllerIdentity, ListenerSettings, ModuleConfig,
    ResourceSettings,
};

#[derive(Clone)]
pub struct Journal(Arc<Mutex<dyn Write + Send>>);

impl Journal {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        Ok(Self(Arc::new(Mutex::new(options.open(path)?))))
    }

    pub fn record(&self, outcome: &str, action: &str, details: serde_json::Value) {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let entry = json!({"time_unix_ms": timestamp, "outcome": outcome,
            "action": action, "details": details});
        let mut line = entry.to_string();
        line.push('\n');
        if let Err(error) = self.0.lock().unwrap().write_all(line.as_bytes()) {
            eprintln!("Yami journal write failed: {error}");
        }
    }
}

fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        })
}

fn valid_credentials(tokens: &BTreeMap<String, String>) -> bool {
    tokens.len() <= 64
        && tokens
            .iter()
            .all(|(id, token)| valid_name(id) && (32..=128).contains(&token.len()))
        && tokens.values().collect::<BTreeSet<_>>().len() == tokens.len()
}
