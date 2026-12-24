use std::collections::{BTreeSet, HashMap};

use serde::Deserialize;
use uuid::Uuid;

use super::login_bootstrap::{self, Refusal, derived_person_id};
use super::resolution::{BindingRow, EXCLUDED_PERSON};
use super::seed::{KnownBinding, SourceAccountKey};

pub const TENANT_ADMIN_SEED_REASON: &str = "tenant-admin-seed";

/// Reason stamped on an observed account linked to the person of a seeded admin.
pub const TENANT_ADMIN_SEED_LINK_REASON: &str = "tenant-admin-seed-link";

// INVARIANT: no connector stamps this instance, so a seed binding never
// collides with an observed account and the derived person stays stable.
pub const TENANT_ADMIN_SEED_SOURCE_ID: Uuid =
    Uuid::from_u128(0x5eed_ad01_7e4a_4c1d_9a3b_0000_0000_0001);

/// The person of the seeded admin that has the source type and external ID of
/// an observed account. The IdP and the directory connector share both.
#[must_use]
pub(crate) fn seeded_admin_person(
    account: &SourceAccountKey,
    known: &HashMap<SourceAccountKey, KnownBinding>,
) -> Option<Uuid> {
    known
        .get(&seed_key(account)?)
        .map(|binding| binding.person_id)
        .filter(|person| *person != EXCLUDED_PERSON)
}

/// The accounts plus the seed key of each, so that one binding read also
/// finds the seeded admins that `seeded_admin_person` asks about.
#[must_use]
pub(crate) fn with_seed_keys(accounts: &[SourceAccountKey]) -> Vec<SourceAccountKey> {
    accounts
        .iter()
        .cloned()
        .chain(accounts.iter().filter_map(seed_key))
        .collect()
}

fn seed_key(account: &SourceAccountKey) -> Option<SourceAccountKey> {
    if account.source_id == TENANT_ADMIN_SEED_SOURCE_ID {
        return None;
    }

    Some(SourceAccountKey {
        source_type: account.source_type.clone(),
        source_id: TENANT_ADMIN_SEED_SOURCE_ID,
        account_id: account.account_id.clone(),
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SeedFile {
    tenants: Vec<SeedTenant>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SeedTenant {
    tenant_id: Uuid,
    #[serde(default)]
    admins: Vec<SeedAdminEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SeedAdminEntry {
    source_type: String,
    external_id: String,
    #[serde(default)]
    owner: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TenantAdmin {
    pub tenant: Uuid,
    pub source_type: String,
    pub external_id: String,
    pub owner: bool,
}

impl TenantAdmin {
    #[must_use]
    pub fn account(&self) -> SourceAccountKey {
        SourceAccountKey {
            source_type: self.source_type.clone(),
            source_id: TENANT_ADMIN_SEED_SOURCE_ID,
            account_id: self.external_id.clone(),
        }
    }

    #[must_use]
    pub fn binding(&self, now: sea_orm::prelude::DateTime) -> BindingRow {
        let account = self.account();
        BindingRow {
            person_id: derived_person_id(self.tenant, &account),
            account,
            author_person_id: Uuid::nil(),
            reason: TENANT_ADMIN_SEED_REASON.to_owned(),
            created_at: now,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("the tenant admin file is not valid: {0}")]
    Shape(#[from] serde_json::Error),
    #[error("tenant {tenant}, admin {index}: {field}: {message}")]
    Admin {
        tenant: Uuid,
        index: usize,
        field: &'static str,
        message: String,
    },
    #[error("tenant {tenant}, admin {index}: the tenant id must not be nil")]
    NilTenant { tenant: Uuid, index: usize },
}

pub fn parse(json: &str) -> Result<Vec<TenantAdmin>, ParseError> {
    let file: SeedFile = serde_json::from_str(json)?;

    let mut admins = BTreeSet::new();
    for tenant in file.tenants {
        for (index, entry) in tenant.admins.iter().enumerate() {
            admins.insert(parse_admin(tenant.tenant_id, index, entry)?);
        }
    }
    Ok(admins.into_iter().collect())
}

fn parse_admin(
    tenant: Uuid,
    index: usize,
    entry: &SeedAdminEntry,
) -> Result<TenantAdmin, ParseError> {
    let principal = login_bootstrap::parse_principal(
        &entry.source_type,
        &entry.external_id,
        tenant,
    )
    .map_err(|refusal| match refusal {
        Refusal::Invalid {
            field: "tenant_id", ..
        } => ParseError::NilTenant { tenant, index },
        Refusal::Invalid { field, message } => ParseError::Admin {
            tenant,
            index,
            field,
            message,
        },
        Refusal::TenantMismatch | Refusal::Closed | Refusal::Addressed => ParseError::Admin {
            tenant,
            index,
            field: "admin",
            message: format!("unexpected refusal: {refusal:?}"),
        },
    })?;

    Ok(TenantAdmin {
        tenant,
        source_type: principal.source_type.to_owned(),
        external_id: principal.external_id.to_owned(),
        owner: entry.owner,
    })
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    type R = Result<(), Box<dyn Error>>;

    const TENANT_A: &str = "0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f";
    const TENANT_B: &str = "1a2b3c4d-0000-4000-8000-000000000002";

    fn now() -> sea_orm::prelude::DateTime {
        chrono::DateTime::UNIX_EPOCH.naive_utc()
    }

    #[test]
    fn every_admin_of_every_tenant_is_read_trimmed_and_once() -> R {
        let json = format!(
            r#"{{"tenants": [
                {{"tenantId": "{TENANT_A}", "admins": [
                    {{"sourceType": " ms-entra ", "externalId": " oid-1 "}},
                    {{"sourceType": "ms-entra", "externalId": "oid-1"}}
                ]}},
                {{"tenantId": "{TENANT_B}", "admins": [
                    {{"sourceType": "ms-entra", "externalId": "oid-1"}}
                ]}},
                {{"tenantId": "{TENANT_B}"}}
            ]}}"#
        );

        let admins = parse(&json)?;

        let tenant_a = Uuid::parse_str(TENANT_A)?;
        let tenant_b = Uuid::parse_str(TENANT_B)?;
        let read: Vec<_> = admins
            .iter()
            .map(|a| (a.tenant, a.source_type.as_str(), a.external_id.as_str()))
            .collect();
        assert_eq!(
            read,
            vec![
                (tenant_a, "ms-entra", "oid-1"),
                (tenant_b, "ms-entra", "oid-1")
            ]
        );
        Ok(())
    }

    #[test]
    fn an_admin_is_an_owner_only_when_the_entry_says_so() -> R {
        for (case, flag, expected) in [
            ("no flag", "", false),
            ("owner: false", r#", "owner": false"#, false),
            ("owner: true", r#", "owner": true"#, true),
        ] {
            let json = format!(
                r#"{{"tenants": [{{"tenantId": "{TENANT_A}", "admins": [
                    {{"sourceType": "ms-entra", "externalId": "oid-1"{flag}}}
                ]}}]}}"#
            );

            let owners: Vec<bool> = parse(&json)?.iter().map(|admin| admin.owner).collect();

            assert_eq!(owners, vec![expected], "{case}");
        }
        Ok(())
    }

    #[test]
    fn an_admin_the_login_cannot_find_is_refused() {
        let long_id = "x".repeat(super::super::seed::MAX_VALUE_ID_CHARS + 1);
        for (case, tenant, source_type, external_id) in [
            ("empty source type", TENANT_A, " ", "oid-1"),
            ("empty external id", TENANT_A, "ms-entra", " "),
            (
                "over-long external id",
                TENANT_A,
                "ms-entra",
                long_id.as_str(),
            ),
            (
                "nil tenant",
                "00000000-0000-0000-0000-000000000000",
                "ms-entra",
                "oid-1",
            ),
        ] {
            let json = format!(
                r#"{{"tenants": [{{"tenantId": "{tenant}", "admins": [
                    {{"sourceType": "{source_type}", "externalId": "{external_id}"}}
                ]}}]}}"#
            );
            assert!(parse(&json).is_err(), "should refuse: {case}");
        }
    }

    #[test]
    fn a_file_of_another_shape_is_refused() {
        for (case, json) in [
            ("not json", "tenants: []"),
            ("no tenants", "{}"),
            (
                "a tenant id that is not a uuid",
                r#"{"tenants": [{"tenantId": "acme"}]}"#,
            ),
            (
                "an admin that names the alias, not the source type",
                r#"{"tenants": [{"tenantId": "0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f",
                    "admins": [{"idp": "entra", "externalId": "oid-1"}]}]}"#,
            ),
        ] {
            assert!(parse(json).is_err(), "should refuse: {case}");
        }
    }

    #[test]
    fn an_empty_list_seeds_nothing() -> R {
        assert!(parse(r#"{"tenants": []}"#)?.is_empty());
        Ok(())
    }

    #[test]
    fn the_seed_binding_names_its_own_instance_and_reason() -> R {
        let admin = TenantAdmin {
            tenant: Uuid::parse_str(TENANT_A)?,
            source_type: "ms-entra".to_owned(),
            external_id: "oid-1".to_owned(),
            owner: false,
        };

        let row = admin.binding(now());

        assert_eq!(row.account.source_id, TENANT_ADMIN_SEED_SOURCE_ID);
        assert_eq!(row.account.account_id, "oid-1");
        assert_eq!(row.reason, TENANT_ADMIN_SEED_REASON);
        assert!(row.author_person_id.is_nil());
        assert_eq!(row.person_id, admin.binding(now()).person_id);
        Ok(())
    }

    #[test]
    fn one_external_id_in_two_tenants_is_two_people() -> R {
        let in_tenant = |tenant: &str| -> Result<Uuid, Box<dyn Error>> {
            Ok(TenantAdmin {
                tenant: Uuid::parse_str(tenant)?,
                source_type: "ms-entra".to_owned(),
                external_id: "oid-1".to_owned(),
                owner: false,
            }
            .binding(now())
            .person_id)
        };

        assert_ne!(in_tenant(TENANT_A)?, in_tenant(TENANT_B)?);
        Ok(())
    }

    #[test]
    fn a_binding_read_for_accounts_also_asks_for_their_seeded_admins() -> R {
        let observed = SourceAccountKey {
            source_type: "ms-entra".to_owned(),
            source_id: Uuid::from_u128(1),
            account_id: "oid-1".to_owned(),
        };
        let admin = TenantAdmin {
            tenant: Uuid::parse_str(TENANT_A)?,
            source_type: "ms-entra".to_owned(),
            external_id: "oid-1".to_owned(),
            owner: false,
        };

        let keys = with_seed_keys(&[observed.clone(), admin.account()]);

        assert_eq!(keys, vec![observed, admin.account(), admin.account()]);
        Ok(())
    }
}
