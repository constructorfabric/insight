use serde::Serialize;
use uuid::Uuid;

const DISPLAY_NAME_MAX_CHARS: usize = 100;
const SOURCE_ID_RANDOM_HEX_CHARS: usize = 12;

// INVARIANT: the id of a deleted instance is never given again, because its stored rows stay hidden.
pub(crate) fn generate_source_id(connector: &str) -> String {
    let random = Uuid::new_v4().simple().to_string();
    format!("{connector}-{}", &random[..SOURCE_ID_RANDOM_HEX_CHARS])
}

#[derive(Debug)]
pub(crate) struct DisplayName(String);

impl DisplayName {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let valid = !trimmed.is_empty()
            && trimmed.chars().count() <= DISPLAY_NAME_MAX_CHARS
            && !trimmed.chars().any(char::is_control);
        valid.then(|| Self(trimmed.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn is_same_name(&self, other: &str) -> bool {
        let fold = |name: &str| name.to_lowercase().replace('ς', "σ");
        fold(&self.0) == fold(other.trim())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Revision(String);

impl Revision {
    pub(crate) fn new(resource_version: String) -> Self {
        Self(resource_version)
    }

    pub(crate) fn from_if_match(raw: &str) -> Option<Self> {
        let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
        let valid = !inner.is_empty() && inner.chars().all(|c| c.is_ascii_graphic() && c != '"');
        valid.then(|| Self(inner.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn etag(&self) -> String {
        format!("\"{}\"", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub(crate) enum ManagedBy {
    #[serde(rename = "connectors-api")]
    ConnectorsApi,
    #[serde(rename = "operator")]
    Operator,
}

impl ManagedBy {
    pub(crate) const LABEL: &str = "insight.cyberfabric.com/managed-by";
    pub(crate) const API_LABEL: &str = "connectors-api";
}

#[cfg(test)]
mod tests;
