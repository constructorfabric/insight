use std::fmt::Write as _;

use base64::Engine as _;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use thiserror::Error;
use toolkit_security::crypto::hash::Sha256;

use crate::v3::domain::query::time_window::Window;

const VERSION: u8 = 2;

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Envelope {
    version: u8,
    pub(super) fingerprint: String,
    pub(super) snapshot: String,
    pub(super) window: Window,
    pub(super) key: CursorKey,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct CursorKey {
    pub(super) flag: bool,
    pub(super) value: KeyValue,
    pub(super) ties: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum KeyValue {
    Number(f64),
    Text(String),
}

#[derive(Debug, Error)]
pub(crate) enum CursorError {
    #[error("the cursor is malformed")]
    Malformed,
    #[error("the cursor was issued by a version of this service that ordered rows differently")]
    Version,
    #[error("the cursor was issued over another metric, window, order or set of columns")]
    Selection,
}

pub(crate) trait Sealed {
    fn version(&self) -> u8;
}

impl Sealed for Envelope {
    fn version(&self) -> u8 {
        self.version
    }
}

pub(crate) fn seal(cursor: &impl Serialize) -> String {
    let bytes = serde_json::to_vec(cursor).unwrap_or_default();

    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub(crate) fn open<T: DeserializeOwned + Sealed>(
    written: &str,
    version: u8,
) -> Result<T, CursorError> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(written)
        .map_err(|_| CursorError::Malformed)?;
    let cursor: T = serde_json::from_slice(&bytes).map_err(|_| CursorError::Malformed)?;
    if cursor.version() != version {
        return Err(CursorError::Version);
    }

    Ok(cursor)
}

pub(super) fn encode(fingerprint: &str, snapshot: &str, window: &Window, key: CursorKey) -> String {
    seal(&Envelope {
        version: VERSION,
        fingerprint: fingerprint.to_owned(),
        snapshot: snapshot.to_owned(),
        window: window.clone(),
        key,
    })
}

pub(super) fn decode(written: &str) -> Result<Envelope, CursorError> {
    open(written, VERSION)
}

pub(crate) fn fingerprint(selection: &impl Serialize) -> String {
    let bytes = serde_json::to_vec(selection).unwrap_or_default();

    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}
