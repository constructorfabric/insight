use std::collections::HashMap;

use authenticator_sdk::Bearer;
use uuid::Uuid;

use crate::infra::identity::{IdentityClient, RosterPerson};

pub(crate) type Roster = HashMap<Uuid, RosterPerson>;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Naming {
    pub(crate) display_name: String,
    pub(crate) username: String,
    pub(crate) email: Option<String>,
}

impl Naming {
    pub(crate) fn of(
        person: Option<&RosterPerson>,
        journal_display_name: String,
        journal_username: String,
    ) -> Self {
        let Some(person) = person else {
            return Self {
                display_name: journal_display_name,
                username: journal_username,
                email: None,
            };
        };

        Self {
            display_name: person.display_name.clone().unwrap_or_default(),
            username: person.username.clone().unwrap_or_default(),
            email: person.email.clone(),
        }
    }
}

pub(crate) async fn roster(identity: &IdentityClient, ids: &[Uuid], bearer: &Bearer) -> Roster {
    match identity.tenant_people(ids, bearer).await {
        Ok(people) => people
            .into_iter()
            .map(|person| (person.person_id, person))
            .collect(),
        Err(error) => {
            tracing::warn!(error = %error, "naming people from the tenant roster failed");
            HashMap::new()
        }
    }
}

pub(crate) async fn matching(
    identity: &IdentityClient,
    needle: &str,
    bearer: &Bearer,
) -> Vec<Uuid> {
    match identity.tenant_people_matching(needle, bearer).await {
        Ok(ids) => ids,
        Err(error) => {
            tracing::warn!(error = %error, "searching the tenant roster failed");
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rostered(
        display_name: Option<&str>,
        username: Option<&str>,
        email: Option<&str>,
    ) -> RosterPerson {
        RosterPerson {
            person_id: Uuid::from_u128(1),
            display_name: display_name.map(str::to_owned),
            username: username.map(str::to_owned),
            email: email.map(str::to_owned),
        }
    }

    fn naming(display_name: &str, username: &str, email: Option<&str>) -> Naming {
        Naming {
            display_name: display_name.to_owned(),
            username: username.to_owned(),
            email: email.map(str::to_owned),
        }
    }

    #[test]
    fn the_roster_names_a_person_it_lists_and_the_journal_names_anyone_else() {
        let named = rostered(
            Some("Ada Example"),
            Some("aexample"),
            Some("ada@example.com"),
        );
        let nameless = rostered(None, None, Some("ada@example.com"));
        let cases = [
            (
                "on the roster",
                Some(&named),
                naming("Ada Example", "aexample", Some("ada@example.com")),
            ),
            (
                "on the roster with no name",
                Some(&nameless),
                naming("", "", Some("ada@example.com")),
            ),
            ("off the roster", None, naming("ada", "ada", None)),
        ];

        for (case, person, expected) in cases {
            assert_eq!(
                Naming::of(person, "ada".to_owned(), "ada".to_owned()),
                expected,
                "{case}"
            );
        }
    }

    const SHARED: Uuid = Uuid::from_u128(0x5);
    const NEIGHBOURS_OWN: Uuid = Uuid::from_u128(0x6);

    fn roster_entry(person_id: Uuid, display_name: &str) -> serde_json::Value {
        serde_json::json!({
            "person_id": person_id.to_string(),
            "display_name": display_name,
            "username": display_name.to_lowercase().replace(' ', "."),
            "email": null,
        })
    }

    /// An identity service that scopes `/v1/people` to the tenant of the
    /// caller's bearer, the way the real one does. Both tenants list `SHARED`
    /// under their own name; only the neighbour lists `NEIGHBOURS_OWN`.
    async fn spawn_two_tenant_identity() -> Result<IdentityClient, Box<dyn std::error::Error>> {
        use std::collections::HashMap;

        use axum::extract::Query;
        use axum::http::HeaderMap;

        let app = axum::Router::new().route(
            "/v1/people",
            axum::routing::get(
                |headers: HeaderMap, Query(params): Query<HashMap<String, String>>| async move {
                    let tenant_roster = match headers
                        .get(axum::http::header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                    {
                        Some("Bearer reader") => vec![roster_entry(SHARED, "Example Reader")],
                        Some("Bearer neighbour") => vec![
                            roster_entry(SHARED, "Example Other"),
                            roster_entry(NEIGHBOURS_OWN, "Example Neighbour"),
                        ],
                        _ => Vec::new(),
                    };
                    let ids = params.get("ids").cloned().unwrap_or_default();
                    let needle = params.get("q").cloned().unwrap_or_default();
                    let items: Vec<serde_json::Value> = tenant_roster
                        .into_iter()
                        .filter(|person| {
                            let id = person["person_id"].as_str().unwrap_or_default();
                            let name = person["display_name"].as_str().unwrap_or_default();
                            ids.split(',').any(|wanted| wanted == id)
                                || (!needle.is_empty() && name.contains(needle.as_str()))
                        })
                        .collect();
                    axum::Json(serde_json::json!({"items": items, "next_cursor": null}))
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(IdentityClient::new(&format!("http://{addr}"))?)
    }

    fn names(roster: &Roster) -> Vec<(Uuid, Option<String>)> {
        let mut names: Vec<_> = roster
            .values()
            .map(|person| (person.person_id, person.display_name.clone()))
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn each_caller_is_named_from_its_own_tenants_roster_alone()
    -> Result<(), Box<dyn std::error::Error>> {
        let identity = spawn_two_tenant_identity().await?;
        let asked = [SHARED, NEIGHBOURS_OWN];
        let neighbour = Bearer::synthetic("Bearer neighbour");
        let reader = Bearer::synthetic("Bearer reader");

        let theirs = roster(&identity, &asked, &neighbour).await;
        let ours = roster(&identity, &asked, &reader).await;

        assert_eq!(
            names(&ours),
            [(SHARED, Some("Example Reader".to_owned()))],
            "the reader names only its own person, under its own name"
        );
        assert_eq!(
            names(&theirs),
            [
                (SHARED, Some("Example Other".to_owned())),
                (NEIGHBOURS_OWN, Some("Example Neighbour".to_owned())),
            ],
            "the neighbour's roster stays its own after the reader's call"
        );
        assert_eq!(matching(&identity, "Example", &reader).await, [SHARED]);
        assert_eq!(
            matching(&identity, "Neighbour", &reader).await,
            Vec::<Uuid>::new(),
            "a search never finds a person of another tenant"
        );
        Ok(())
    }

    #[tokio::test]
    async fn an_unreachable_roster_names_nobody_rather_than_failing() {
        let Ok(identity) = IdentityClient::new("http://127.0.0.1:1") else {
            unreachable!("the static identity url builds a client")
        };

        let bearer = Bearer::synthetic("Bearer t");

        assert!(
            roster(&identity, &[Uuid::from_u128(1)], &bearer)
                .await
                .is_empty()
        );
        assert!(matching(&identity, "ada", &bearer).await.is_empty());
    }
}
