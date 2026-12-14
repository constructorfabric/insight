use chrono::{DateTime, Duration, SubsecRound as _, Utc};
use sea_orm::{
    ColumnTrait as _, ConnectOptions, Database, DatabaseConnection, EntityTrait as _,
    QueryFilter as _,
};
use sea_orm_migration::MigratorTrait as _;
use uuid::Uuid;

use super::entity::api_tokens;
use super::scope::TokenScopes;
use super::store::{self, NewToken, Page, Revoked};
use super::{Owner, TokenLabel, mint};
use crate::migration::Migrator;

const ENV_VAR: &str = "INTEGRATION_TESTS_MARIADB_URL";

static MIGRATED: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();

type R = Result<(), Box<dyn std::error::Error>>;

pub(super) async fn connect_or_skip() -> Option<DatabaseConnection> {
    let Ok(url) = std::env::var(ENV_VAR) else {
        eprintln!("skipping: {ENV_VAR} not set");
        return None;
    };
    let mut opts = ConnectOptions::new(url);
    opts.max_connections(2)
        .acquire_timeout(std::time::Duration::from_secs(3))
        .sqlx_logging(false);
    let db = Database::connect(opts)
        .await
        .unwrap_or_else(|e| panic!("cannot connect to {ENV_VAR}: {e}"));
    MIGRATED
        .get_or_init(|| async {
            Migrator::up(&db, None)
                .await
                .unwrap_or_else(|e| panic!("cannot migrate {ENV_VAR}: {e}"));
        })
        .await;
    Some(db)
}

async fn stored(
    db: &DatabaseConnection,
    owner: Owner,
    label: &str,
    created_at: DateTime<Utc>,
    lifetime: Duration,
) -> Result<(Uuid, String), Box<dyn std::error::Error>> {
    let minted = mint()?;
    let label = TokenLabel::parse(label)?;
    store::insert(
        db,
        NewToken {
            token_id: minted.token_id,
            owner,
            label: &label,
            hint: &minted.hint,
            scopes: &TokenScopes::parse(&["v3:api", "v3:mcp"])?,
            hash: &minted.hash,
            created_at,
            expires_at: created_at + lifetime,
        },
    )
    .await?;
    Ok((
        minted.token_id,
        secrecy::ExposeSecret::expose_secret(&minted.token).to_owned(),
    ))
}

fn someone() -> Owner {
    Owner {
        tenant_id: Uuid::now_v7(),
        person_id: Uuid::now_v7(),
    }
}

fn page() -> Page {
    Page {
        after: None,
        limit: 1000,
    }
}

async fn stored_rows(
    db: &DatabaseConnection,
    owner: Owner,
) -> Result<Vec<Uuid>, Box<dyn std::error::Error>> {
    Ok(api_tokens::Entity::find()
        .filter(api_tokens::Column::InsightTenantId.eq(owner.tenant_id))
        .filter(api_tokens::Column::PersonId.eq(owner.person_id))
        .all(db)
        .await?
        .iter()
        .map(|row| row.id)
        .collect())
}

async fn ids(
    db: &DatabaseConnection,
    owner: Owner,
    page: Page,
) -> Result<Vec<Uuid>, Box<dyn std::error::Error>> {
    Ok(store::list(db, owner, page)
        .await?
        .0
        .iter()
        .map(|row| row.id)
        .collect())
}

#[tokio::test]
#[ignore = "requires live MariaDB 11+; set INTEGRATION_TESTS_MARIADB_URL to enable"]
async fn an_owner_lists_and_deletes_only_own_tokens_newest_first() -> R {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let owner = someone();
    let colleague = Owner {
        person_id: Uuid::now_v7(),
        ..owner
    };
    let other_tenant = Owner {
        tenant_id: Uuid::now_v7(),
        ..owner
    };
    let now = Utc::now().trunc_subsecs(0);
    let day = Duration::days(1);

    let older = stored(&db, owner, "ci", now - Duration::minutes(2), day)
        .await?
        .0;
    let newer = stored(&db, owner, "laptop", now - Duration::minutes(1), day)
        .await?
        .0;
    let colleagues = stored(&db, colleague, "ci", now, day).await?.0;
    let elsewhere = stored(&db, other_tenant, "ci", now, day).await?.0;

    assert_eq!(ids(&db, owner, page()).await?, vec![newer, older]);
    for (stranger, token_id) in [
        (colleague, older),
        (other_tenant, older),
        (owner, colleagues),
        (owner, elsewhere),
    ] {
        let revoked = store::revoke(&db, stranger, token_id).await?;
        assert_eq!(
            revoked,
            Revoked::NotFound,
            "{stranger:?} revoked {token_id}"
        );
        assert!(store::get(&db, stranger, token_id).await?.is_none());
    }

    assert_eq!(store::revoke(&db, owner, older).await?, Revoked::Deleted);
    assert_eq!(
        store::revoke(&db, owner, older).await?,
        Revoked::NotFound,
        "a second revoke finds nothing"
    );
    assert_eq!(ids(&db, owner, page()).await?, vec![newer]);
    assert_eq!(stored_rows(&db, owner).await?, vec![newer]);
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB 11+; set INTEGRATION_TESTS_MARIADB_URL to enable"]
async fn one_owner_may_give_two_tokens_the_same_label() -> R {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let owner = someone();
    let now = Utc::now().trunc_subsecs(0);

    let first = stored(
        &db,
        owner,
        "ci",
        now - Duration::minutes(1),
        Duration::days(1),
    )
    .await?
    .0;
    let second = stored(&db, owner, "ci", now, Duration::days(1)).await?.0;

    assert_eq!(ids(&db, owner, page()).await?, vec![second, first]);
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB 11+; set INTEGRATION_TESTS_MARIADB_URL to enable"]
async fn a_cursor_walks_every_token_once_across_pages() -> R {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let owner = someone();
    let now = Utc::now().trunc_subsecs(0);
    let mut expected = Vec::new();
    for index in 0..5 {
        let created_at = now - Duration::minutes(index / 2);
        expected.push((
            created_at,
            stored(
                &db,
                owner,
                &format!("t{index}"),
                created_at,
                Duration::days(1),
            )
            .await?
            .0,
        ));
    }
    expected.sort_by(|a, b| b.cmp(a));

    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let (rows, next) = store::list(&db, owner, Page { limit: 2, after }).await?;
        assert!(rows.len() <= 2);
        seen.extend(rows.iter().map(|row| row.id));
        let Some(next) = next else {
            break;
        };
        after = Some(next);
    }

    assert_eq!(
        seen,
        expected.into_iter().map(|(_, id)| id).collect::<Vec<_>>()
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB 11+; set INTEGRATION_TESTS_MARIADB_URL to enable"]
async fn an_expired_token_stays_listed_but_passes_no_exchange() -> R {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let owner = someone();
    let now = Utc::now().trunc_subsecs(0);

    let (active, active_token) = stored(&db, owner, "active", now, Duration::days(1)).await?;
    let (expired, expired_token) = stored(
        &db,
        owner,
        "expired",
        now - Duration::days(2),
        Duration::days(1),
    )
    .await?;

    let holder = super::holder_of(&db, &active_token, now).await?;
    assert_eq!(holder.map(|holder| holder.token_id), Some(active));
    assert!(super::holder_of(&db, &expired_token, now).await?.is_none());
    assert_eq!(ids(&db, owner, page()).await?, vec![active, expired]);
    assert!(store::get(&db, owner, expired).await?.is_some());

    assert_eq!(store::revoke(&db, owner, expired).await?, Revoked::Deleted);
    assert_eq!(stored_rows(&db, owner).await?, vec![active]);
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB 11+; set INTEGRATION_TESTS_MARIADB_URL to enable"]
async fn a_token_keeps_the_scopes_it_was_made_with() -> R {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let now = Utc::now().trunc_subsecs(0);

    let (_, token) = stored(&db, someone(), "scoped", now, Duration::days(1)).await?;

    let holder = super::holder_of(&db, &token, now)
        .await?
        .ok_or("the stored token has no holder")?;
    assert_eq!(holder.scopes.to_column(), "v3:api v3:mcp");
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB 11+; set INTEGRATION_TESTS_MARIADB_URL to enable"]
async fn a_row_written_without_scopes_reaches_only_the_sql_api() -> R {
    use sea_orm::ConnectionTrait as _;

    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let now = Utc::now().trunc_subsecs(0);
    let minted = mint()?;
    let owner = someone();
    let token = secrecy::ExposeSecret::expose_secret(&minted.token).to_owned();

    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DatabaseBackend::MySql,
        "INSERT INTO api_tokens \
         (id, insight_tenant_id, token_hash, person_id, label, hint, created_by, expires_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        [
            minted.token_id.into(),
            owner.tenant_id.into(),
            minted.hash.as_bytes().to_vec().into(),
            owner.person_id.into(),
            "made before scopes".into(),
            minted.hint.clone().into(),
            owner.person_id.into(),
            (now + Duration::days(1)).into(),
        ],
    ))
    .await?;

    let holder = super::holder_of(&db, &token, now)
        .await?
        .ok_or("the legacy row has no holder")?;
    assert_eq!(holder.scopes.to_column(), "sql:read");
    Ok(())
}
