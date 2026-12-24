use uuid::Uuid;

use crate::v3::store::definitions::MariaDefinitions;
use crate::v3::store::definitions::migration::migrate;

const URL_VAR: &str = "INTEGRATION_TESTS_V3_MARIADB_URL";

pub(crate) const INSTALL_TENANT: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0001);

static MIGRATED: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();

pub(crate) static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn connect(url: &str) -> sea_orm::DatabaseConnection {
    sea_orm::Database::connect(url)
        .await
        .unwrap_or_else(|error| panic!("{URL_VAR} must reach MariaDB: {error}"))
}

pub(crate) async fn store_or_skip() -> Option<MariaDefinitions> {
    let url = std::env::var(URL_VAR).unwrap_or_default();
    if url.is_empty() {
        eprintln!("skipping: {URL_VAR} not set");
        return None;
    }

    // WORKAROUND: two migrators racing on a fresh ledger both insert its first
    // row, so the tests in this process migrate once between them.
    MIGRATED
        .get_or_init(|| async {
            let db = connect(&url).await;
            for _ in 0..2 {
                migrate(&db, Some(INSTALL_TENANT))
                    .await
                    .unwrap_or_else(|error| {
                        panic!("the migrations must apply twice over: {error}")
                    });
            }
            without_tenant_default(&db).await;
        })
        .await;

    Some(MariaDefinitions::new(
        connect(&url).await,
        crate::v3::domain::access::TenantId::TEST,
    ))
}

/// INVARIANT: the stores write `insight_tenant_id` on every insert. The
/// column keeps a default for old replicas during an upgrade; without it
/// here, an insert that leaves the tenant out fails every live test.
async fn without_tenant_default(db: &sea_orm::DatabaseConnection) {
    use sea_orm::{ConnectionTrait as _, Statement};

    let tables = db
        .query_all_raw(Statement::from_string(
            sea_orm::DbBackend::MySql,
            "SELECT table_name AS name FROM information_schema.columns
WHERE table_schema = DATABASE() AND column_name = 'insight_tenant_id'",
        ))
        .await
        .unwrap_or_else(|error| panic!("the tenant columns must be listed: {error}"));
    assert!(!tables.is_empty(), "every v3 table holds insight_tenant_id");

    for table in tables {
        let name: String = table
            .try_get("", "name")
            .unwrap_or_else(|error| panic!("a table name must read: {error}"));
        db.execute_unprepared(&format!(
            "ALTER TABLE `{name}` ALTER COLUMN insight_tenant_id DROP DEFAULT"
        ))
        .await
        .unwrap_or_else(|error| panic!("the default on {name} must drop: {error}"));
    }
}

pub(crate) async fn database_or_skip() -> Option<sea_orm::DatabaseConnection> {
    store_or_skip().await?;

    Some(connect(&std::env::var(URL_VAR).unwrap_or_default()).await)
}

pub(crate) fn unique(prefix: &str) -> String {
    format!("{prefix}_{}", Uuid::now_v7().simple())
}
