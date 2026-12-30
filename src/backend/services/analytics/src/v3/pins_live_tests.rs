use std::sync::Arc;

use serde_json::json;
use uuid::Uuid;

use crate::v3::domain::access::{Caller, PersonId};
use crate::v3::domain::definition::{DefinitionId, DefinitionKind, DefinitionLabel, Definitions};
use crate::v3::domain::pins::{self, MAX_PINS, PinError, Pins};
use crate::v3::live_mariadb::{store_or_skip, unique};
use crate::v3::store::definitions::MariaDefinitions;

fn a_person() -> Caller {
    Caller::admin(PersonId::new(Uuid::now_v7()))
}

fn dashboard(name: &str) -> DefinitionId {
    DefinitionId::parse(name).unwrap_or_else(|error| panic!("{error}"))
}

fn boards(prefix: &str, count: usize) -> Vec<DefinitionId> {
    (0..count)
        .map(|index| dashboard(&unique(&format!("{prefix}{index}"))))
        .collect()
}

async fn stored(store: &MariaDefinitions, names: &[DefinitionId]) {
    for name in names {
        store
            .create(
                DefinitionKind::Dashboard,
                name,
                &DefinitionLabel::of_id(name),
                &json!({ "title": "Board", "items": [] }),
            )
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

async fn removed(store: &MariaDefinitions, names: &[DefinitionId]) {
    for name in names {
        Definitions::delete(store, DefinitionKind::Dashboard, name)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

async fn pin(store: &MariaDefinitions, person: Caller, name: &DefinitionId) {
    store
        .pin(person, name)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}

async fn pinned(store: &MariaDefinitions, person: Caller) -> Vec<String> {
    store
        .pins_of(person)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .into_iter()
        .map(|listed| listed.id)
        .collect()
}

fn spelled(names: &[DefinitionId]) -> Vec<String> {
    names.iter().map(|name| name.as_str().to_owned()).collect()
}

#[tokio::test]
async fn each_person_sees_their_own_pins_oldest_first() {
    let Some(store) = store_or_skip().await else {
        return;
    };
    let (anna, boris) = (a_person(), a_person());
    let named = boards("own", 3);
    stored(&store, &named).await;

    for name in [&named[2], &named[0], &named[1]] {
        pin(&store, anna, name).await;
    }
    pin(&store, boris, &named[1]).await;
    let annas = pinned(&store, anna).await;
    let boriss = pinned(&store, boris).await;

    removed(&store, &named).await;
    assert_eq!(
        annas,
        spelled(&[named[2].clone(), named[0].clone(), named[1].clone()])
    );
    assert_eq!(boriss, spelled(&named[1..2]));
}

#[tokio::test]
async fn a_repin_keeps_its_place_and_an_unpin_takes_only_that_one_off() {
    let Some(store) = store_or_skip().await else {
        return;
    };
    let (anna, boris) = (a_person(), a_person());
    let named = boards("repin", 3);
    stored(&store, &named).await;
    for person in [anna, boris] {
        for name in &named {
            pin(&store, person, name).await;
        }
    }

    pin(&store, anna, &named[0]).await;
    store
        .unpin(anna, &named[1])
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let unpinned_twice = store.unpin(anna, &named[1]).await;
    let annas = pinned(&store, anna).await;
    let boriss = pinned(&store, boris).await;

    removed(&store, &named).await;
    assert!(unpinned_twice.is_ok(), "{unpinned_twice:?}");
    assert_eq!(annas, spelled(&[named[0].clone(), named[2].clone()]));
    assert_eq!(boriss, spelled(&named));
}

#[tokio::test]
async fn a_person_pins_twenty_dashboards_and_no_more() {
    let Some(store) = store_or_skip().await else {
        return;
    };
    let (anna, boris) = (a_person(), a_person());
    let named = boards("cap", MAX_PINS + 1);
    stored(&store, &named).await;
    for name in &named[..MAX_PINS] {
        pin(&store, anna, name).await;
    }

    let refused = store.pin(anna, &named[MAX_PINS]).await;
    let repinned = store.pin(anna, &named[0]).await;
    let someone_else = store.pin(boris, &named[MAX_PINS]).await;
    let annas = pinned(&store, anna).await;

    removed(&store, &named).await;
    assert!(matches!(refused, Err(PinError::TooMany)), "{refused:?}");
    assert!(repinned.is_ok(), "{repinned:?}");
    assert!(someone_else.is_ok(), "{someone_else:?}");
    assert_eq!(annas, spelled(&named[..MAX_PINS]));
}

#[tokio::test]
async fn pinning_or_unpinning_a_dashboard_that_is_not_there_is_refused() {
    let Some(store) = store_or_skip().await else {
        return;
    };
    let nowhere = dashboard(&unique("nowhere"));

    let pinned_nothing = store.pin(a_person(), &nowhere).await;
    let unpinned_nothing = pins::unpin(&store, a_person(), &nowhere).await;

    for refused in [pinned_nothing, unpinned_nothing] {
        assert!(
            matches!(&refused, Err(PinError::DashboardNotFound(named)) if named == nowhere.as_str()),
            "{refused:?}"
        );
    }
}

#[tokio::test]
async fn a_pin_answers_the_name_and_a_delete_drops_it() {
    let Some(store) = store_or_skip().await else {
        return;
    };
    let anna = a_person();
    let named = boards("listed", 2);
    stored(&store, &named).await;
    for name in &named {
        pin(&store, anna, name).await;
    }

    let listed = store
        .pins_of(anna)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    removed(&store, &named[..1]).await;
    let left = pinned(&store, anna).await;

    removed(&store, &named[1..]).await;
    let answered: Vec<(&str, &str)> = listed
        .iter()
        .map(|one| (one.id.as_str(), one.name.as_str()))
        .collect();
    assert_eq!(
        answered,
        [
            (named[0].as_str(), named[0].as_str()),
            (named[1].as_str(), named[1].as_str())
        ]
    );
    assert_eq!(left, spelled(&named[1..]));
}

#[tokio::test]
async fn pins_racing_for_the_last_places_never_pass_the_cap() {
    let Some(store) = store_or_skip().await else {
        return;
    };
    let store = Arc::new(store);
    let anna = a_person();
    let held = boards("held", MAX_PINS - 3);
    let racing = boards("racing", 8);
    stored(&store, &held).await;
    stored(&store, &racing).await;
    for name in &held {
        pin(&store, anna, name).await;
    }

    let writers: Vec<_> = racing
        .iter()
        .map(|name| {
            let store = Arc::clone(&store);
            let name = name.clone();
            tokio::spawn(async move { store.pin(anna, &name).await })
        })
        .collect();
    let mut landed = 0;
    let mut refused = 0;
    let mut failures = Vec::new();
    for writer in writers {
        match writer.await.unwrap_or_else(|error| panic!("{error}")) {
            Ok(()) => landed += 1,
            Err(PinError::TooMany) => refused += 1,
            Err(other) => failures.push(format!("{other:?}")),
        }
    }
    let total = pinned(&store, anna).await.len();

    removed(&store, &held).await;
    removed(&store, &racing).await;
    assert!(failures.is_empty(), "{failures:#?}");
    assert_eq!((landed, refused), (3, 5));
    assert_eq!(total, MAX_PINS);
}

#[tokio::test]
async fn a_pin_lands_only_while_the_grant_it_relies_on_stands() {
    use crate::v3::domain::access::{Grantee, Level, Owner};
    use crate::v3::domain::definition::Change;
    use crate::v3::domain::sharing::{Grants as _, Shared};

    let Some(store) = store_or_skip().await else {
        return;
    };
    let owner = a_person();
    let member = Caller::member(PersonId::new(Uuid::now_v7()));
    let board = dashboard(&unique("granted"));
    store
        .apply(&[
            Change::Create(
                DefinitionKind::Dashboard,
                board.clone(),
                DefinitionLabel::of_id(&board),
                json!({ "title": "Board", "items": [] }),
            ),
            Change::Own {
                dashboard: board.clone(),
                owner: owner.person,
            },
        ])
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let shared = Shared::Dashboard(&board);
    store
        .grant(
            shared,
            Grantee::Person(member.person),
            Level::Viewer,
            owner.person,
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let while_granted = store.pin(member, &board).await;
    store
        .withdraw(shared, Grantee::Person(member.person), owner.person)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let unpinned = store.unpin(member, &board).await;
    let after = store.pin(member, &board).await;

    removed(&store, std::slice::from_ref(&board)).await;
    assert!(while_granted.is_ok(), "{while_granted:?}");
    assert!(
        matches!(unpinned, Ok(true)),
        "the pin stayed through the withdrawal"
    );
    assert!(
        matches!(after, Err(PinError::DashboardNotFound(_))),
        "{after:?}"
    );
    let _ = Owner::Unowned;
}
