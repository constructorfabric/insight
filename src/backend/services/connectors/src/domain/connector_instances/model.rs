use serde::Serialize;

const SOURCE_ID_MAX_CHARS: usize = 63;
const DISPLAY_NAME_MAX_CHARS: usize = 100;
const HIDDEN: &str = "[hidden]";

/// The `source_id` of a new instance: a DNS-1123 label, because labels carry it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SourceId(String);

impl SourceId {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let valid = (1..=SOURCE_ID_MAX_CHARS).contains(&raw.len())
            && !raw.starts_with('-')
            && !raw.ends_with('-')
            && raw
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-');
        valid.then(|| Self(raw.to_owned()))
    }

    /// `<connector>-<slug of the display name>`, or the connector alone when the
    /// name has no ASCII letter or digit.
    pub(crate) fn derive(connector: &str, display_name: &DisplayName) -> Option<Self> {
        let slug = display_name
            .as_str()
            .to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        let joined = if slug.is_empty() {
            connector.to_owned()
        } else {
            format!("{connector}-{slug}")
        };
        let cut: String = joined.chars().take(SOURCE_ID_MAX_CHARS).collect();
        Self::parse(cut.trim_end_matches('-'))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
}

/// The `resourceVersion` of the instance's Secret, served as a strong `ETag`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Revision(String);

impl Revision {
    pub(crate) fn new(resource_version: String) -> Self {
        Self(resource_version)
    }

    pub(crate) fn from_if_match(raw: &str) -> Option<Self> {
        let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
        let valid = !inner.is_empty()
            && inner
                .chars()
                .all(|c| c.is_ascii_graphic() && c != '"');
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
    pub(crate) const API_LABEL: &str = "connectors-api";
}

/// A reason with every secret value of the instance replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reason(String);

impl Reason {
    pub(crate) fn scrubbed(text: &str, secrets: &[&str]) -> Self {
        let mut longest_first: Vec<&str> = secrets.iter().copied().filter(|s| !s.is_empty()).collect();
        longest_first.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
        let scrubbed = longest_first
            .into_iter()
            .fold(text.to_owned(), |text, secret| text.replace(secret, HIDDEN));
        Self(scrubbed)
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum State {
    Pending,
    Configured,
    Failing(Reason),
}

#[cfg(test)]
mod tests;
