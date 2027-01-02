use crate::domain::connector_schedules::is_slug;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConnectorName(String);

impl ConnectorName {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        is_slug(raw).then(|| Self(raw.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn into_string(self) -> String {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SourceId(String);

impl SourceId {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        is_slug(raw).then(|| Self(raw.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn into_string(self) -> String {
        self.0
    }
}
