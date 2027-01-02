use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{Error, validation::Violation};

// WORKAROUND: Argo refuses a CronWorkflow name longer than 52 characters only
// after the apply, and the object then never schedules.
const WORKFLOW_NAME_MAX_CHARS: usize = 52;
const INSTANCE_KEY_HEX_CHARS: usize = 20;
const UUID_TEXT_CHARS: usize = 32;
// INVARIANT: a source id is a Kubernetes label value on the sync CronWorkflow, which allows 63 characters.
pub(crate) const SLUG_MAX_CHARS: usize = 63;
pub(crate) const SLUG_PATTERN: &str = "^[a-z0-9]([a-z0-9-]*[a-z0-9])?$";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Tenant(Uuid);

impl Tenant {
    pub(crate) const fn parse(id: Uuid) -> Option<Self> {
        if id.is_nil() { None } else { Some(Self(id)) }
    }

    // INVARIANT: reconcile reads a label with Python `uuid.UUID` (`tenant_id.canonical`): hyphens
    // anywhere, then 32 characters of `int(text, 16)`. Both read `testdata/tenant-labels.json`.
    pub(crate) fn parse_label(raw: &str) -> Option<Self> {
        let text: String = raw.chars().filter(|c| *c != '-').collect();
        if text.len() != UUID_TEXT_CHARS {
            return None;
        }

        let digits = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
            Some(rest) => rest.strip_prefix('_').unwrap_or(rest),
            None => &text,
        };
        let grouped = digits
            .split('_')
            .all(|group| !group.is_empty() && group.bytes().all(|c| c.is_ascii_hexdigit()));
        if !grouped {
            return None;
        }

        let value = u128::from_str_radix(&digits.replace('_', ""), 16).ok()?;
        Self::parse(Uuid::from_u128(value))
    }

    pub(crate) fn id(self) -> Uuid {
        self.0
    }
}

impl std::fmt::Display for Tenant {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, formatter)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Instance {
    pub(super) connector: Slug,
    pub(super) source_id: Slug,
}

#[derive(Debug, Clone)]
pub(super) struct Slug(String);

// INVARIANT: reconcile applies the same rule (`extract_secret_loop.is_slug`).
// Both copies read the vectors in `reconcile-connectors/testdata/source-ids.json`.
pub(crate) fn is_slug(raw: &str) -> bool {
    (1..=SLUG_MAX_CHARS).contains(&raw.len())
        && !raw.starts_with('-')
        && !raw.ends_with('-')
        && raw
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

impl Slug {
    fn parse(raw: &str) -> Option<Self> {
        is_slug(raw).then(|| Self(raw.to_owned()))
    }

    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

impl Instance {
    pub(crate) fn parse(connector: &str, source_id: &str) -> Result<Self, Violation> {
        Ok(Self {
            connector: Slug::parse(connector)
                .ok_or_else(|| Violation::new("connector", "invalid connector name"))?,
            source_id: Slug::parse(source_id)
                .ok_or_else(|| Violation::new("source_id", "invalid source_id"))?,
        })
    }

    pub(crate) fn connector(&self) -> &str {
        self.connector.as_str()
    }

    pub(crate) fn source_id(&self) -> &str {
        self.source_id.as_str()
    }

    pub(crate) fn matches(&self, connector: &str, source: &str) -> bool {
        self.connector() == connector && self.source_id() == source
    }

    // INVARIANT: reconcile computes the same key (`lib/argo.sh`). Both copies
    // read the vectors in `reconcile-connectors/testdata/object-names.json`.
    pub(crate) fn key(&self, tenant: Tenant) -> String {
        let digest = Sha256::digest(format!(
            "{tenant}/{}/{}",
            self.connector.as_str(),
            self.source_id.as_str()
        ));
        let mut key = hex::encode(digest);
        key.truncate(INSTANCE_KEY_HEX_CHARS);
        key
    }

    pub(crate) fn workflow_name(&self, tenant: Tenant) -> Result<String, Error> {
        let name = format!("{}-{}-sync", self.connector.as_str(), self.key(tenant));
        if name.len() > WORKFLOW_NAME_MAX_CHARS {
            return Err(Error::WorkflowName);
        }
        Ok(name)
    }
}
