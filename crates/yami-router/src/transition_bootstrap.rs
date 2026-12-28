//! Strict, transport-independent controller bootstrap configuration.
//!
//! This module only decodes and validates the launch document.  Process
//! supervision, filesystem access, listener binding, and credential handling
//! at the process boundary deliberately remain outside this API.

use std::{collections::BTreeMap, fmt, path::PathBuf};

use serde::Deserialize;

use crate::NextAccess;

const MAX_ID_LEN: usize = 128;
const MAX_TOKEN_LEN: usize = 128;
const MAX_MODULES: usize = 256;
const MAX_ARGS: usize = 256;
const MAX_ARG_LEN: usize = 32 * 1024;
const MAX_RETRIES: u32 = 32;
const MAX_RESOURCE: u32 = 64 * 1024 * 1024;

/// The only currently accepted launch schema.
pub const BOOTSTRAP_VERSION: u32 = 1;

#[derive(Clone)]
pub struct BootstrapConfig {
    pub version: u32,
    /// Absolute path selected by the controller.  The decoder does not check
    /// that it exists or that its parent is writable.
    pub session_db_path: PathBuf,
    pub journal_path: PathBuf,
    pub listener: ListenerSettings,
    pub controller: ControllerIdentity,
    pub modules: BTreeMap<String, ModuleConfig>,
    pub resources: ResourceSettings,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ListenerSettings {
    /// Required on Unix; omitted on Windows, where the router chooses an IPv4
    /// loopback port and reports it through the existing readiness line.
    #[serde(default)]
    pub socket: Option<PathBuf>,
}

#[derive(Clone)]
pub struct ControllerIdentity {
    pub id: String,
    credential: String,
}

impl ControllerIdentity {
    /// Return the credential only to the component that must authenticate the
    /// controller.  It is intentionally absent from `Debug` and error text.
    pub fn credential(&self) -> &str {
        &self.credential
    }
}

#[derive(Clone, Debug)]
pub struct ModuleConfig {
    pub command: Vec<String>,
    /// Development-only credential provisioned by the protected bootstrap.
    pub credential: String,
    pub retry_limit: u32,
    pub access: NextAccess,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ResourceSettings {
    #[serde(default = "default_queued")]
    pub max_queued_commands: u32,
    #[serde(default = "default_active")]
    pub max_active_commands: u32,
    #[serde(default = "default_bytes")]
    pub max_active_bytes: u32,
    #[serde(default = "default_reads")]
    pub max_active_reads: u32,
    #[serde(default = "default_frame")]
    pub max_frame_bytes: u32,
    #[serde(default = "default_retries")]
    pub max_retries: u32,
    #[serde(default = "default_timeout")]
    pub progress_timeout_ms: u32,
}

fn default_queued() -> u32 {
    8
}
fn default_active() -> u32 {
    4
}
fn default_bytes() -> u32 {
    64 * 1024 * 1024
}
fn default_reads() -> u32 {
    2
}
fn default_frame() -> u32 {
    8 * 1024 * 1024
}
fn default_retries() -> u32 {
    3
}
fn default_timeout() -> u32 {
    30_000
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootstrapError {
    InvalidDocument,
    UnsupportedVersion,
    MissingField,
    InvalidPath,
    InvalidEndpoint,
    InvalidParticipant,
    InvalidCredential,
    InvalidCommand,
    InvalidRetrySettings,
    InvalidResourceSettings,
    TooManyModules,
}

impl fmt::Display for BootstrapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Keep this list deliberately value-free: serde's nested errors can
        // otherwise echo a token, command argument, or the complete payload.
        f.write_str(match self {
            Self::InvalidDocument => "invalid bootstrap document",
            Self::UnsupportedVersion => "unsupported bootstrap version",
            Self::MissingField => "missing bootstrap field",
            Self::InvalidPath => "invalid bootstrap path",
            Self::InvalidEndpoint => "invalid local listener endpoint",
            Self::InvalidParticipant => "invalid participant identity",
            Self::InvalidCredential => "invalid bootstrap credential",
            Self::InvalidCommand => "invalid module command",
            Self::InvalidRetrySettings => "invalid retry settings",
            Self::InvalidResourceSettings => "invalid resource settings",
            Self::TooManyModules => "too many modules",
        })
    }
}

impl std::error::Error for BootstrapError {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBootstrap {
    version: u32,
    session_db_path: PathBuf,
    journal_path: PathBuf,
    listener: ListenerSettings,
    controller: RawController,
    modules: BTreeMap<String, RawModule>,
    resources: ResourceSettings,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawController {
    id: String,
    credential: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawModule {
    command: Vec<String>,
    credential: String,
    retry_limit: u32,
    access: NextAccess,
}

impl BootstrapConfig {
    /// Decode one complete JSON document.  No filesystem checks are made:
    /// existence, permissions, and socket availability belong to startup.
    pub fn from_json(input: &str) -> Result<Self, BootstrapError> {
        let raw: RawBootstrap =
            serde_json::from_str(input).map_err(|_| BootstrapError::InvalidDocument)?;
        Self::from_raw(raw)
    }

    fn from_raw(raw: RawBootstrap) -> Result<Self, BootstrapError> {
        if raw.version != BOOTSTRAP_VERSION {
            return Err(BootstrapError::UnsupportedVersion);
        }
        if raw.modules.len() > MAX_MODULES {
            return Err(BootstrapError::TooManyModules);
        }
        valid_path(&raw.session_db_path)?;
        valid_path(&raw.journal_path)?;
        validate_listener(&raw.listener)?;
        valid_id(&raw.controller.id)?;
        valid_credential(&raw.controller.credential)?;
        validate_resources(&raw.resources)?;

        let mut modules = BTreeMap::new();
        for (id, module) in raw.modules {
            valid_id(&id)?;
            if id == raw.controller.id {
                return Err(BootstrapError::InvalidParticipant);
            }
            if module.command.is_empty()
                || module.command.len() > MAX_ARGS
                || module
                    .command
                    .iter()
                    .any(|arg| arg.is_empty() || arg.len() > MAX_ARG_LEN)
            {
                return Err(BootstrapError::InvalidCommand);
            }
            valid_credential(&module.credential)?;
            if module.retry_limit > MAX_RETRIES {
                return Err(BootstrapError::InvalidRetrySettings);
            }
            modules.insert(
                id,
                ModuleConfig {
                    command: module.command,
                    credential: module.credential,
                    retry_limit: module.retry_limit,
                    access: module.access,
                },
            );
        }
        Ok(Self {
            version: raw.version,
            session_db_path: raw.session_db_path,
            journal_path: raw.journal_path,
            listener: raw.listener,
            controller: ControllerIdentity {
                id: raw.controller.id,
                credential: raw.controller.credential,
            },
            modules,
            resources: raw.resources,
        })
    }
}

impl fmt::Debug for BootstrapConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BootstrapConfig")
            .field("version", &self.version)
            .field("session_db_path", &self.session_db_path)
            .field("journal_path", &self.journal_path)
            .field("listener", &self.listener)
            .field("controller_id", &self.controller.id)
            .field("modules", &self.modules.keys().collect::<Vec<_>>())
            .field("resources", &self.resources)
            .finish()
    }
}

fn valid_path(path: &PathBuf) -> Result<(), BootstrapError> {
    if path.is_absolute() && !path.as_os_str().is_empty() {
        Ok(())
    } else {
        Err(BootstrapError::InvalidPath)
    }
}

fn validate_listener(listener: &ListenerSettings) -> Result<(), BootstrapError> {
    #[cfg(unix)]
    if listener.socket.as_ref().is_none_or(|path| {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().len() >= 108
    }) {
        return Err(BootstrapError::InvalidEndpoint);
    }
    #[cfg(windows)]
    if listener.socket.is_some() {
        return Err(BootstrapError::InvalidEndpoint);
    }
    Ok(())
}

fn valid_id(value: &str) -> Result<(), BootstrapError> {
    if !value.is_empty()
        && value.len() <= MAX_ID_LEN
        && value.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        })
    {
        Ok(())
    } else {
        Err(BootstrapError::InvalidParticipant)
    }
}

fn valid_credential(value: &str) -> Result<(), BootstrapError> {
    if (32..=MAX_TOKEN_LEN).contains(&value.len())
        && value
            .bytes()
            .all(|c| c.is_ascii_graphic() && !b"\"\\".contains(&c))
    {
        Ok(())
    } else {
        Err(BootstrapError::InvalidCredential)
    }
}

fn validate_resources(resources: &ResourceSettings) -> Result<(), BootstrapError> {
    if (1..=MAX_RESOURCE).contains(&resources.max_queued_commands)
        && (1..=MAX_RESOURCE).contains(&resources.max_active_commands)
        && (1..=MAX_RESOURCE).contains(&resources.max_active_bytes)
        && (1..=MAX_RESOURCE).contains(&resources.max_active_reads)
        && (1..=MAX_RESOURCE).contains(&resources.max_frame_bytes)
        && resources.max_retries <= MAX_RETRIES
        && (1..=MAX_RESOURCE).contains(&resources.progress_timeout_ms)
    {
        Ok(())
    } else {
        Err(BootstrapError::InvalidResourceSettings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn document() -> serde_json::Value {
        #[cfg(unix)]
        let listener = json!({"socket":"/run/yami/router.sock"});
        #[cfg(windows)]
        let listener = json!({});
        let session_db = if cfg!(windows) {
            "C:/var/lib/yami/session.db"
        } else {
            "/var/lib/yami/session.db"
        };
        let journal = if cfg!(windows) {
            "C:/var/log/yami.jsonl"
        } else {
            "/var/log/yami.jsonl"
        };
        json!({"version":1,"session_db_path":session_db,"journal_path":journal,"listener":listener,"controller":{"id":"host","credential":"abcdefghijklmnopqrstuvwxyz012345"},"modules":{"worker":{"command":["worker","--mode","safe"],"credential":"12345678901234567890123456789012","retry_limit":2,"access":{}}},"resources":{"max_queued_commands":8,"max_active_commands":4,"max_active_bytes":999999}})
    }

    #[test]
    fn decodes_valid_payload() {
        let config = BootstrapConfig::from_json(&document().to_string()).unwrap();
        assert_eq!(
            config.controller.credential(),
            "abcdefghijklmnopqrstuvwxyz012345"
        );
        assert_eq!(config.modules["worker"].command[0], "worker");
    }

    #[test]
    fn rejects_unknown_and_unbounded_fields_without_echoing_input() {
        let mut value = document();
        value["unexpected"] = json!("secret command token");
        let error = BootstrapConfig::from_json(&value.to_string()).unwrap_err();
        assert_eq!(error, BootstrapError::InvalidDocument);
        assert!(!error.to_string().contains("secret"));
    }

    #[test]
    fn rejects_relative_paths_and_duplicate_owner() {
        let mut value = document();
        value["session_db_path"] = json!("session.db");
        assert!(matches!(
            BootstrapConfig::from_json(&value.to_string()),
            Err(BootstrapError::InvalidPath)
        ));
        let mut value = document();
        value["modules"]["host"] = json!({"command":["worker"],"credential":"12345678901234567890123456789012","retry_limit":1,"access":{}});
        assert_eq!(
            BootstrapConfig::from_json(&value.to_string()).unwrap_err(),
            BootstrapError::InvalidParticipant
        );
    }
}
