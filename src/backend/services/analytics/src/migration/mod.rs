pub(crate) mod ai_assist_schema;
pub(crate) mod feedback_schema;
mod m20261014_000001_drop_unread_catalog_tables;
mod m20261030_000001_baseline;
mod m20261124_000001_drop_saved_queries;
mod m20261216_000001_insight_tenant_id;
mod m20261217_000001_ratio_missing_numerator;
mod m20261221_000001_drop_custom_metrics;

use insight_migration::squash;
use sea_orm_migration::prelude::*;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        let mut migrations: Vec<Box<dyn MigrationTrait>> =
            vec![Box::new(m20261030_000001_baseline::Migration)];
        migrations.extend(squash::squashed(m20261030_000001_baseline::SQUASHED));
        migrations.push(Box::new(
            m20261014_000001_drop_unread_catalog_tables::Migration,
        ));
        migrations.push(Box::new(m20261124_000001_drop_saved_queries::Migration));
        migrations.push(Box::new(m20261216_000001_insight_tenant_id::Migration));
        migrations.push(Box::new(
            m20261217_000001_ratio_missing_numerator::Migration,
        ));
        migrations.push(Box::new(m20261221_000001_drop_custom_metrics::Migration));
        migrations
    }
}

#[cfg(test)]
pub(crate) fn steps_before(name: &str) -> u32 {
    let position = Migrator::migrations()
        .iter()
        .position(|migration| migration.name() == name)
        .unwrap_or_else(|| panic!("no migration named {name}"));
    <u32 as std::convert::TryFrom<usize>>::try_from(position)
        .unwrap_or_else(|_| panic!("migration index overflows u32"))
}

pub const REQUIRED_CHECKS_BY_TABLE: &[(&str, &[&str])] = &[
    (
        "metric_sources",
        m20261030_000001_baseline::REQUIRED_SOURCE_CHECKS,
    ),
    (
        "metric_source_measures",
        m20261030_000001_baseline::REQUIRED_SOURCE_MEASURE_CHECKS,
    ),
    (
        "metric_source_dimensions",
        m20261030_000001_baseline::REQUIRED_SOURCE_DIMENSION_CHECKS,
    ),
    (
        "metric_definitions",
        m20261030_000001_baseline::REQUIRED_DEFINITION_CHECKS,
    ),
    (
        "metric_definition_dimensions",
        m20261030_000001_baseline::REQUIRED_DIMENSION_CHECKS,
    ),
    (
        "metric_definition_tags",
        m20261030_000001_baseline::REQUIRED_TAG_CHECKS,
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_baseline_runs_first_and_the_squashed_names_follow_in_order() {
        let migrations = Migrator::migrations();
        let names: Vec<&str> = migrations.iter().map(|m| m.name()).collect();
        let squashed = m20261030_000001_baseline::SQUASHED;

        assert_eq!(names.first(), Some(&"m20261030_000001_baseline"));
        assert_eq!(&names[1..=squashed.len()], squashed);
        assert_eq!(
            names.get(squashed.len() + 1),
            Some(&"m20261014_000001_drop_unread_catalog_tables")
        );
        assert_eq!(
            names.get(squashed.len() + 2),
            Some(&"m20261124_000001_drop_saved_queries")
        );
        assert_eq!(
            names.get(squashed.len() + 3),
            Some(&"m20261216_000001_insight_tenant_id")
        );
        assert_eq!(
            names.get(squashed.len() + 4),
            Some(&"m20261217_000001_ratio_missing_numerator")
        );
        assert_eq!(
            names.get(squashed.len() + 5),
            Some(&"m20261221_000001_drop_custom_metrics")
        );
        assert_eq!(names.len(), squashed.len() + 6);
    }

    #[test]
    fn required_checks_by_table_covers_every_catalog_table() {
        let expected: &[(&str, &[&str])] = &[
            (
                "metric_sources",
                m20261030_000001_baseline::REQUIRED_SOURCE_CHECKS,
            ),
            (
                "metric_source_measures",
                m20261030_000001_baseline::REQUIRED_SOURCE_MEASURE_CHECKS,
            ),
            (
                "metric_source_dimensions",
                m20261030_000001_baseline::REQUIRED_SOURCE_DIMENSION_CHECKS,
            ),
            (
                "metric_definitions",
                m20261030_000001_baseline::REQUIRED_DEFINITION_CHECKS,
            ),
            (
                "metric_definition_dimensions",
                m20261030_000001_baseline::REQUIRED_DIMENSION_CHECKS,
            ),
            (
                "metric_definition_tags",
                m20261030_000001_baseline::REQUIRED_TAG_CHECKS,
            ),
        ];

        for &(table, checks) in expected {
            let Some(&(_, registered)) =
                REQUIRED_CHECKS_BY_TABLE.iter().find(|&&(t, _)| t == table)
            else {
                panic!(
                    "catalog table `{table}` is not registered in \
                     REQUIRED_CHECKS_BY_TABLE — the startup probe will \
                     silently skip its CHECKs"
                );
            };
            assert_eq!(
                registered.as_ptr(),
                checks.as_ptr(),
                "REQUIRED_CHECKS_BY_TABLE entry for `{table}` points at a \
                 different REQUIRED_CHECKS slice than the migration module \
                 exports — keep them in sync"
            );
        }
    }
}
