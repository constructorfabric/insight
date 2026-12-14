pub(crate) mod api_token_schema;
mod m20261122_000001_api_tokens;
mod m20261210_000001_api_token_scopes;

use sea_orm_migration::prelude::*;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20261122_000001_api_tokens::Migration),
            Box::new(m20261210_000001_api_token_scopes::Migration),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_migrations_run_in_order() {
        let migrations = Migrator::migrations();
        let names: Vec<&str> = migrations.iter().map(|m| m.name()).collect();

        assert_eq!(
            names,
            [
                "m20261122_000001_api_tokens",
                "m20261210_000001_api_token_scopes"
            ]
        );
    }
}
