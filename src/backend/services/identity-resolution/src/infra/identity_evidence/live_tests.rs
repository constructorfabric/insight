// INVARIANT: never `#[ignore]` these; CI runs `cargo test` without `--include-ignored`.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use insight_clickhouse::Config;

use super::*;
use crate::domain::job_context::job_ctx;
use crate::domain::seed::{build_profiles, casefold_email};
use crate::domain::seed_service::IdentityInputsReader;
use crate::infra::identity_inputs::ClickHouseIdentityInputsReader;

type R = anyhow::Result<()>;

const URL_VAR: &str = "INTEGRATION_TESTS_CLICKHOUSE_URL";
const SOURCE_TYPE: &str = "github";
const LATER_SYNC_MS: i64 = 60_000;

const CREATE_INPUTS: &str = "CREATE TABLE IF NOT EXISTS identity.identity_inputs \
     (unique_key String, insight_tenant_id UUID, insight_source_id UUID, \
      insight_source_type String, source_account_id Nullable(String), value_type String, \
      value Nullable(String), value_field_name String, operation_type String, \
      _synced_at DateTime64(3), _version Int64) \
     ENGINE = ReplacingMergeTree(_version) ORDER BY unique_key";

const INSERT_INPUTS: &str = "INSERT INTO identity.identity_inputs \
     (unique_key, insight_tenant_id, insight_source_id, insight_source_type, source_account_id, \
      value_type, value, value_field_name, operation_type, _synced_at, _version) VALUES ";

const INPUT_ROW: &str = "(?, toUUID(?), toUUID(?), ?, ?, ?, ?, ?, ?, \
     fromUnixTimestamp64Milli(toInt64(?)), ?)";

#[derive(Debug, Clone, Copy)]
enum Run {
    Earlier,
    Later,
}

#[derive(Debug, Clone, Copy)]
struct Observation {
    sync: Run,
    account: &'static str,
    value_type: &'static str,
    value: &'static str,
    operation: &'static str,
}

const fn upsert(
    sync: Run,
    account: &'static str,
    value_type: &'static str,
    value: &'static str,
) -> Observation {
    Observation {
        sync,
        account,
        value_type,
        value,
        operation: "UPSERT",
    }
}

const fn delete(sync: Run, account: &'static str, value_type: &'static str) -> Observation {
    Observation {
        sync,
        account,
        value_type,
        value: "",
        operation: "DELETE",
    }
}

const OBSERVATIONS: &[Observation] = &[
    upsert(Run::Earlier, "moved", "id", "moved"),
    upsert(Run::Earlier, "moved", "email", "ann.old@example.com"),
    upsert(Run::Later, "moved", "id", "moved"),
    upsert(Run::Later, "moved", "email", "ann@example.com"),
    upsert(Run::Later, "two-at-once", "id", "two-at-once"),
    upsert(Run::Later, "two-at-once", "email", "bob@example.com"),
    upsert(Run::Later, "two-at-once", "email", "bob.alias@example.com"),
    upsert(Run::Earlier, "closed", "id", "closed"),
    upsert(Run::Earlier, "closed", "email", "carl@example.com"),
    delete(Run::Later, "closed", "id"),
    delete(Run::Later, "closed", "email"),
    upsert(Run::Earlier, "upper", "id", "upper"),
    upsert(Run::Earlier, "upper", "email", "Dana@Example.com"),
    upsert(Run::Earlier, "lower", "id", "lower"),
    upsert(Run::Earlier, "lower", "email", "dana@example.com"),
    upsert(Run::Earlier, "silent", "id", "silent"),
    upsert(Run::Earlier, "silent", "username", "erin"),
    upsert(Run::Earlier, "bot", "id", "bot"),
    delete(Run::Earlier, "bot", "id"),
    upsert(Run::Later, "bot", "display_name", "Build Bot"),
];

const ADDRESSES: &[(&str, Option<&str>, &[&str], bool)] = &[
    ("bot", None, &[], true),
    (
        "closed",
        Some("carl@example.com"),
        &["carl@example.com"],
        true,
    ),
    (
        "lower",
        Some("dana@example.com"),
        &["dana@example.com"],
        false,
    ),
    (
        "moved",
        Some("ann@example.com"),
        &["ann.old@example.com", "ann@example.com"],
        false,
    ),
    ("silent", None, &[], false),
    (
        "two-at-once",
        Some("bob.alias@example.com"),
        &["bob.alias@example.com", "bob@example.com"],
        false,
    ),
    (
        "upper",
        Some("Dana@Example.com"),
        &["dana@example.com"],
        false,
    ),
];

const LISTED: &[(&str, Option<&str>, &str)] = &[
    ("moved", Some("ann@example.com"), "ann@example.com"),
    (
        "two-at-once",
        Some("bob.alias@example.com"),
        "bob.alias@example.com",
    ),
    ("lower", Some("dana@example.com"), "dana@example.com"),
    ("upper", Some("Dana@Example.com"), "dana@example.com"),
    ("silent", None, "erin"),
];

#[derive(Debug, PartialEq, Eq)]
struct Reading {
    email: Option<String>,
    emails: Vec<String>,
    closed: bool,
}

impl Reading {
    fn of(email: Option<String>, emails: &[NormalizedEmail], closed: bool) -> Self {
        let mut emails: Vec<String> = emails.iter().map(|e| e.as_str().to_owned()).collect();
        emails.sort();
        Self {
            email,
            emails,
            closed,
        }
    }
}

fn expected_readings() -> BTreeMap<String, Reading> {
    ADDRESSES
        .iter()
        .map(|(account, email, emails, closed)| {
            let emails: Vec<NormalizedEmail> = emails.iter().map(|e| casefold_email(e)).collect();
            (
                (*account).to_owned(),
                Reading::of(email.map(str::to_owned), &emails, *closed),
            )
        })
        .collect()
}

#[derive(Debug)]
struct Tenant {
    id: Uuid,
    source_id: Uuid,
}

fn connect() -> Option<Client> {
    let url = std::env::var(URL_VAR).unwrap_or_default();
    if url.is_empty() {
        eprintln!("skip: set {URL_VAR} to run");
        return None;
    }
    let user = std::env::var("INTEGRATION_TESTS_CLICKHOUSE_USER").unwrap_or_default();
    let password = std::env::var("INTEGRATION_TESTS_CLICKHOUSE_PASSWORD").unwrap_or_default();
    let mut config = Config::new(url, "identity");
    if !user.is_empty() {
        config = config.with_auth(user, password);
    }
    Some(Client::new(config))
}

async fn seed_tenant(client: &Client, at: DateTime<Utc>) -> anyhow::Result<Tenant> {
    client.system_query(CREATE_INPUTS).execute().await?;
    let tenant = Tenant {
        id: Uuid::now_v7(),
        source_id: Uuid::now_v7(),
    };

    let rows = vec![INPUT_ROW; OBSERVATIONS.len()].join(", ");
    let mut insert = client.system_query(&format!("{INSERT_INPUTS}{rows}"));
    for observation in OBSERVATIONS {
        let synced_ms = match observation.sync {
            Run::Earlier => at.timestamp_millis(),
            Run::Later => at.timestamp_millis() + LATER_SYNC_MS,
        };
        let Observation {
            account,
            value_type,
            value,
            operation,
            ..
        } = *observation;
        insert = insert
            .bind(format!(
                "{}-{}-{SOURCE_TYPE}-{account}-{value_type}-{value}-{operation}-{synced_ms}",
                tenant.id, tenant.source_id
            ))
            .bind(tenant.id.to_string())
            .bind(tenant.source_id.to_string())
            .bind(SOURCE_TYPE)
            .bind(account)
            .bind(value_type)
            .bind(value)
            .bind(format!("bronze_{SOURCE_TYPE}.users.{value_type}"))
            .bind(operation)
            .bind(synced_ms)
            .bind(synced_ms);
    }
    insert.execute().await?;
    Ok(tenant)
}

#[tokio::test]
async fn the_fold_and_the_seed_pick_the_same_current_and_carried_addresses() -> R {
    let Some(client) = connect() else {
        return Ok(());
    };
    let tenant = seed_tenant(&client, Utc::now()).await?;
    let ctx = job_ctx(tenant.id)?;

    let folded: BTreeMap<String, Reading> = ClickHouseEvidenceReader::new(client.clone(), &ctx)
        .accounts()
        .await?
        .accounts
        .into_iter()
        .map(|e| {
            let reading = Reading::of(e.email, &e.emails, e.is_closed);
            (e.account.account_id, reading)
        })
        .collect();
    let streamed = ClickHouseIdentityInputsReader::new(client)
        .stream(&ctx)
        .await?;
    let seeded: BTreeMap<String, Reading> = build_profiles(streamed)
        .into_iter()
        .map(|p| {
            let reading = Reading::of(p.latest_email, &p.emails, p.is_closed);
            (p.account.account_id, reading)
        })
        .collect();

    assert_eq!(folded, expected_readings(), "the fold reads the fixture");
    assert_eq!(seeded, folded, "the seed reads the same rows as the fold");
    Ok(())
}

#[tokio::test]
async fn every_account_that_carries_an_address_is_its_carrier_in_any_case() -> R {
    let Some(client) = connect() else {
        return Ok(());
    };
    let tenant = seed_tenant(&client, Utc::now()).await?;
    let reader = ClickHouseEvidenceReader::new(client, &job_ctx(tenant.id)?);

    for (case, addresses, carriers) in [
        (
            "an address the account no longer shows",
            &["ann.old@example.com"][..],
            &["moved"][..],
        ),
        (
            "the second address of one sync",
            &["bob@example.com"],
            &["two-at-once"],
        ),
        (
            "one address in two letter cases",
            &["dana@example.com"],
            &["lower", "upper"],
        ),
        (
            "the address of a closed account",
            &["carl@example.com"],
            &["closed"],
        ),
        (
            "two addresses at once",
            &["ann@example.com", "carl@example.com"],
            &["closed", "moved"],
        ),
        ("an address nobody carries", &["nobody@example.com"], &[]),
    ] {
        let wanted: Vec<NormalizedEmail> = addresses.iter().map(|a| casefold_email(a)).collect();

        let CarrierRead::Complete(read) = reader.address_carriers(&wanted).await? else {
            anyhow::bail!("the read withheld the carriers: {case}");
        };
        let mut found: Vec<String> = read
            .into_iter()
            .map(|carrier| carrier.account.account_id)
            .collect();
        found.sort();

        assert_eq!(found, carriers, "should find the carriers of: {case}");
    }
    Ok(())
}

#[tokio::test]
async fn the_listing_decodes_every_open_account_in_label_order() -> R {
    let Some(client) = connect() else {
        return Ok(());
    };
    let tenant = seed_tenant(&client, Utc::now()).await?;
    let reader = ClickHouseEvidenceReader::new(client, &job_ctx(tenant.id)?);
    let source_id = tenant.source_id.to_string();
    let after_two_at_once = AfterAccount {
        order_label: "bob.alias@example.com",
        source_type: SOURCE_TYPE,
        source_id: &source_id,
        account_id: "two-at-once",
    };

    let browsed = reader.list(None, &[], None, 100).await?;
    let decoded: Vec<(&str, Option<&str>, &str)> = browsed
        .accounts
        .iter()
        .map(|listed| {
            (
                listed.evidence.account.account_id.as_str(),
                listed.evidence.email.as_deref(),
                listed.order_label.as_str(),
            )
        })
        .collect();
    assert_eq!(decoded, LISTED, "the listing shows every open account");
    let read: BTreeMap<String, Reading> = browsed
        .accounts
        .iter()
        .map(|listed| {
            let e = &listed.evidence;
            let reading = Reading::of(e.email.clone(), &e.emails, e.is_closed);
            (e.account.account_id.clone(), reading)
        })
        .collect();
    let open: BTreeMap<String, Reading> = expected_readings()
        .into_iter()
        .filter(|(_, reading)| !reading.closed)
        .collect();
    assert_eq!(
        read, open,
        "the listing reads the addresses that the queue reads, and no closed account"
    );

    let all = ["moved", "two-at-once", "lower", "upper", "silent"];
    for (case, needle, sources, after, page_size, accounts, more) in [
        ("one page", None, &[][..], None, 2, &all[..2], true),
        (
            "a search in another case",
            Some("DANA"),
            &[],
            None,
            100,
            &["lower", "upper"][..],
            false,
        ),
        (
            "its own source",
            None,
            &[SOURCE_TYPE],
            None,
            100,
            &all,
            false,
        ),
        ("another source", None, &["slack"], None, 100, &[], false),
        (
            "a resumed page",
            None,
            &[],
            Some(after_two_at_once),
            100,
            &all[2..],
            false,
        ),
    ] {
        let sources: Vec<String> = sources.iter().map(|s| (*s).to_owned()).collect();

        let page = reader.list(needle, &sources, after, page_size).await?;

        let listed: Vec<&str> = page
            .accounts
            .iter()
            .map(|listed| listed.evidence.account.account_id.as_str())
            .collect();
        assert_eq!(listed, accounts, "should list: {case}");
        assert_eq!(page.more, more, "should tell whether more follow: {case}");
    }
    Ok(())
}

#[tokio::test]
async fn a_tenant_reads_no_account_of_another_tenant() -> R {
    let Some(client) = connect() else {
        return Ok(());
    };
    let at = Utc::now();
    let ours = seed_tenant(&client, at).await?;
    let _theirs = seed_tenant(&client, at).await?;
    let ctx = job_ctx(ours.id)?;
    let reader = ClickHouseEvidenceReader::new(client.clone(), &ctx);

    let folded: Vec<Uuid> = reader
        .accounts()
        .await?
        .accounts
        .into_iter()
        .map(|e| e.account.source_id)
        .collect();
    let CarrierRead::Complete(carriers) = reader
        .address_carriers(&[casefold_email("dana@example.com")])
        .await?
    else {
        anyhow::bail!("the read withheld the carriers");
    };
    let carried: Vec<Uuid> = carriers
        .into_iter()
        .map(|carrier| carrier.account.source_id)
        .collect();
    let listed: Vec<Uuid> = reader
        .list(None, &[], None, 100)
        .await?
        .accounts
        .into_iter()
        .map(|listed| listed.evidence.account.source_id)
        .collect();
    let streamed: Vec<Uuid> = ClickHouseIdentityInputsReader::new(client)
        .stream(&ctx)
        .await?
        .into_iter()
        .map(|row| row.source_id)
        .collect();

    for (read, sources) in [
        ("the fold", folded),
        ("the carriers", carried),
        ("the listing", listed),
        ("the seed stream", streamed),
    ] {
        assert!(!sources.is_empty(), "should read its own rows: {read}");
        assert!(
            sources.iter().all(|source| *source == ours.source_id),
            "should read only its own tenant: {read}"
        );
    }
    Ok(())
}
