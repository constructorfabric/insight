use std::collections::HashMap;

use serde::Deserialize;
use toolkit_security::SecurityContext;
use uuid::Uuid;

use insight_clickhouse::{Error, ScopedQuery};

pub(crate) fn named_persons() -> String {
    format!("({})", aggregate(""))
}

#[derive(Debug, Deserialize, clickhouse::Row)]
pub(crate) struct PersonName {
    #[serde(with = "clickhouse::serde::uuid")]
    person_id: Uuid,
    pub(crate) display_name: String,
    pub(crate) username: String,
}

pub(crate) async fn lookup_or_empty(
    ch: &insight_clickhouse::Client,
    ctx: &SecurityContext,
    ids: &[Uuid],
) -> HashMap<Uuid, PersonName> {
    lookup_bounded_or_empty(ch, ctx, ids, Ok).await
}

pub(crate) async fn lookup_bounded_or_empty(
    ch: &insight_clickhouse::Client,
    ctx: &SecurityContext,
    ids: &[Uuid],
    bound: impl FnOnce(ScopedQuery) -> Result<ScopedQuery, Error>,
) -> HashMap<Uuid, PersonName> {
    if ids.is_empty() {
        return HashMap::new();
    }

    let names = async {
        ch.scoped(ctx)?
            .query(&aggregate(" AND person_id IN ?"))
            .and_then(bound)?
            .bind(ctx.subject_tenant_id().to_string())
            .bind(ids)
            .fetch_all::<PersonName>()
            .await
            .map_err(Error::from)
    };
    match names.await {
        Ok(found) => by_person(found),
        Err(error) => {
            tracing::warn!(error = %error, "naming people from the identity rows failed");
            HashMap::new()
        }
    }
}

#[cfg(test)]
impl PersonName {
    pub(crate) fn named(display_name: &str, username: &str) -> Self {
        Self {
            person_id: Uuid::nil(),
            display_name: display_name.to_owned(),
            username: username.to_owned(),
        }
    }
}

fn by_person(found: Vec<PersonName>) -> HashMap<Uuid, PersonName> {
    found
        .into_iter()
        .map(|name| (name.person_id, name))
        .collect()
}

/// INVARIANT: every selected name coalesces to `''`. A `nullIf` left uncovered
/// makes the column `Nullable(String)`, which the row type refuses to decode —
/// and the refusal surfaces only against a real server.
fn aggregate(person: &str) -> String {
    format!(
        "SELECT person_id, \
         coalesce(\
           nullIf(argMaxIf(value_effective, (created_at, id), value_type = 'display_name'), ''), \
           nullIf(trimBoth(concat(\
             coalesce(argMaxIf(value_effective, (created_at, id), value_type = 'first_name'), ''), \
             ' ', \
             coalesce(argMaxIf(value_effective, (created_at, id), value_type = 'last_name'), '') \
           )), ''), \
           '' \
         ) AS display_name, \
         coalesce(nullIf(argMaxIf(value_effective, (created_at, id), value_type = 'username'), ''), '') AS username \
         FROM identity.identity_persons \
         WHERE value_type IN ('display_name', 'first_name', 'last_name', 'username') \
         AND insight_tenant_id = toUUID(?){person} \
         GROUP BY person_id"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offline_client() -> insight_clickhouse::Client {
        insight_clickhouse::Client::new(insight_clickhouse::Config {
            url: "http://127.0.0.1:1".to_owned(),
            database: "identity".to_owned(),
            user: None,
            password: None,
            query_timeout: None,
            query_max_threads: None,
            query_max_memory_bytes: None,
            topology: insight_clickhouse::Topology::Standalone,
        })
    }

    #[tokio::test]
    async fn nobody_to_name_asks_the_server_nothing() {
        let ctx = crate::domain::metric_results::test_ctx(Uuid::now_v7());
        let names = lookup_or_empty(&offline_client(), &ctx, &[]).await;

        assert!(names.is_empty());
    }

    #[test]
    fn a_name_is_keyed_by_the_person_it_belongs_to() {
        let alice = Uuid::now_v7();
        let bob = Uuid::now_v7();
        let mut found = vec![
            PersonName::named("Alice Example", "alice"),
            PersonName::named("Bob Park", "bob"),
        ];
        found[0].person_id = alice;
        found[1].person_id = bob;

        let names = by_person(found);

        assert_eq!(
            names.get(&alice).map(|n| n.username.as_str()),
            Some("alice")
        );
        assert_eq!(
            names.get(&bob).map(|n| n.display_name.as_str()),
            Some("Bob Park")
        );
    }

    #[test]
    fn the_relation_binds_the_tenant_and_nothing_else() {
        assert_eq!(named_persons().matches('?').count(), 1);
    }

    #[test]
    fn the_lookup_binds_the_tenant_and_the_person_set() {
        assert_eq!(aggregate(" AND person_id IN ?").matches('?').count(), 2);
    }

    #[test]
    fn every_name_the_aggregate_selects_is_never_null() {
        let sql: String = named_persons()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();

        assert!(sql.contains(",'')ASdisplay_name"), "{sql}");
        assert!(sql.contains(",'')ASusername"), "{sql}");
    }

    #[test]
    fn the_person_filter_sits_before_the_grouping() {
        let sql = aggregate(" AND person_id IN ?");

        assert!(
            sql.find("person_id IN ?") < sql.find("GROUP BY"),
            "filtering after the GROUP BY aggregates the whole tenant: {sql}"
        );
    }
}
