use sea_orm::{ConnectionTrait as _, Database, DatabaseConnection};
use uuid::Uuid;

const URL_VAR: &str = "INTEGRATION_TESTS_V3_MARIADB_URL";

#[derive(Debug)]
pub(super) struct Scratch {
    admin: DatabaseConnection,
    pub(super) db: DatabaseConnection,
    name: String,
}

impl Scratch {
    /// INVARIANT: CI grants the test user only `<database>_*`, so the scratch
    /// database takes the name of the configured one as its prefix.
    pub(super) async fn create(purpose: &str) -> Result<Option<Self>, Box<dyn std::error::Error>> {
        let url = std::env::var(URL_VAR).unwrap_or_default();
        if url.is_empty() {
            eprintln!("skipping: {URL_VAR} not set");
            return Ok(None);
        }
        let (server, database) = url.rsplit_once('/').ok_or("the database URL has no path")?;
        let name = format!(
            "{database}_{purpose}_{}",
            &Uuid::now_v7().simple().to_string()[24..]
        );

        let admin = Database::connect(&url).await?;
        admin
            .execute_unprepared(&format!("CREATE DATABASE {name}"))
            .await?;
        let db = Database::connect(&format!("{server}/{name}")).await?;

        Ok(Some(Self { admin, db, name }))
    }

    pub(super) async fn drop(self) -> Result<(), sea_orm::DbErr> {
        self.db.close().await?;
        self.admin
            .execute_unprepared(&format!("DROP DATABASE {}", self.name))
            .await?;

        Ok(())
    }
}
