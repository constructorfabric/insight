use serde_json::json;
use uuid::Uuid;

use crate::v3::domain::access::{Caller, Entry, Grantee, Level, Owner, PersonId, Role, TenantId};
use crate::v3::domain::dashboards::{DashboardCatalogue, DashboardQuery, Visibility};
use crate::v3::domain::definition::{
    Change, DefinitionId, DefinitionKind, DefinitionLabel, Definitions, Lookup, Page,
};
use crate::v3::domain::folders::{Folder, FolderError, FolderName, Folders};
use crate::v3::domain::personal::{
    Direction, MetricFormat, PersonalSettings, PersonalSettingsStore,
};
use crate::v3::domain::pins::Pins;
use crate::v3::domain::sharing::{Grants, Shared};
use crate::v3::domain::tags::{TagSet, Tags};
use crate::v3::live_mariadb::{database_or_skip, unique};
use crate::v3::store::definitions::MariaDefinitions;

const KINDS: [DefinitionKind; 3] = [
    DefinitionKind::Metric,
    DefinitionKind::Widget,
    DefinitionKind::Dashboard,
];

struct Pair {
    a: MariaDefinitions,
    b: MariaDefinitions,
    tenant_a: TenantId,
    tenant_b: TenantId,
}

fn a_tenant() -> TenantId {
    TenantId::new(Uuid::now_v7()).unwrap_or_else(|| panic!("a v7 id is not nil"))
}

async fn pair() -> Option<Pair> {
    let db = database_or_skip().await?;
    let (tenant_a, tenant_b) = (a_tenant(), a_tenant());

    Some(Pair {
        a: MariaDefinitions::new(db.clone(), tenant_a),
        b: MariaDefinitions::new(db, tenant_b),
        tenant_a,
        tenant_b,
    })
}

fn id(prefix: &str) -> DefinitionId {
    DefinitionId::parse(&unique(prefix)).unwrap_or_else(|error| panic!("{error}"))
}

fn admin(person: PersonId, tenant: TenantId) -> Caller {
    Caller::administrator(person, tenant)
}

fn a_person() -> PersonId {
    PersonId::new(Uuid::now_v7())
}

fn page() -> Page {
    Page::parse(Some(200), None).unwrap_or_else(|error| panic!("{error}"))
}

async fn owned_board(store: &MariaDefinitions, board: &DefinitionId, owner: PersonId, title: &str) {
    store
        .apply(&[
            Change::Create(
                DefinitionKind::Dashboard,
                board.clone(),
                DefinitionLabel::of_id(board),
                json!({ "title": title, "items": [] }),
            ),
            Change::Own {
                dashboard: board.clone(),
                owner,
            },
        ])
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}

#[tokio::test]
async fn a_tenant_reads_and_writes_only_its_own_definitions_under_a_shared_id() {
    let Some(pair) = pair().await else {
        return;
    };

    for kind in KINDS {
        let shared = id("shared");
        let label = DefinitionLabel::of_id(&shared);
        pair.a
            .create(kind, &shared, &label, &json!({ "of": "a" }))
            .await
            .unwrap_or_else(|error| panic!("{error}"));

        assert_eq!(pair.b.get(kind, &shared).await.ok(), Some(None), "{kind:?}");
        assert!(matches!(pair.b.read(kind, &shared).await, Ok(None)));
        let listed = pair
            .b
            .list(kind)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        assert!(!listed.contains(&shared.as_str().to_owned()), "{kind:?}");
        if let Some(library) = kind.library() {
            let found = pair
                .b
                .page(library, shared.as_str(), page())
                .await
                .unwrap_or_else(|error| panic!("{error}"));
            assert_eq!(found.total, 0, "{kind:?}");
            let named = pair
                .b
                .names_of(library, &[shared.as_str()])
                .await
                .unwrap_or_else(|error| panic!("{error}"));
            assert!(named.is_empty(), "{kind:?}");
        }
        assert!(
            !pair
                .b
                .replace(kind, &shared, &label, &json!({ "of": "b" }))
                .await
                .unwrap_or_else(|error| panic!("{error}")),
            "{kind:?}: B replaced A's definition"
        );
        assert!(
            !Definitions::delete(&pair.b, kind, &shared)
                .await
                .unwrap_or_else(|error| panic!("{error}")),
            "{kind:?}: B deleted A's definition"
        );

        pair.b
            .create(kind, &shared, &label, &json!({ "of": "b" }))
            .await
            .unwrap_or_else(|error| panic!("{kind:?}: the id is free in B: {error}"));
        assert!(
            Definitions::delete(&pair.b, kind, &shared)
                .await
                .unwrap_or_else(|error| panic!("{error}"))
        );

        assert_eq!(
            pair.a.get(kind, &shared).await.ok().flatten(),
            Some(json!({ "of": "a" })),
            "{kind:?}: A's definition changed"
        );
        Definitions::delete(&pair.a, kind, &shared)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

#[tokio::test]
async fn personal_settings_stay_in_their_tenant() {
    let Some(pair) = pair().await else {
        return;
    };
    let metric = id("personal");
    let label = DefinitionLabel::of_id(&metric);
    for store in [&pair.a, &pair.b] {
        store
            .create(DefinitionKind::Metric, &metric, &label, &json!({}))
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }
    let settings = PersonalSettings {
        person_field: "person".to_owned(),
        value_field: "total".to_owned(),
        unit: None,
        format: MetricFormat::Number,
        direction: Direction::HigherIsBetter,
        description: "A total per person".to_owned(),
        record_columns: None,
    };

    assert!(
        pair.a
            .set_personal(&metric, Some(&settings))
            .await
            .unwrap_or_else(|error| panic!("{error}"))
    );

    assert!(matches!(pair.b.personal_of(&metric).await, Ok(None)));
    let theirs = pair
        .b
        .personal_metrics()
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(theirs.iter().all(|personal| personal.id != metric.as_str()));
    assert!(matches!(pair.a.personal_of(&metric).await, Ok(Some(_))));

    for store in [&pair.a, &pair.b] {
        Definitions::delete(store, DefinitionKind::Metric, &metric)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

struct Filed {
    owner: PersonId,
    viewer: PersonId,
    board: DefinitionId,
    folder: Folder,
}

/// Tenant A holds a board that sits in a folder, carries a tag and a pin
/// and is shared with a viewer. Tenant B holds a board under the same id.
async fn filed(pair: &Pair) -> Filed {
    let (owner, viewer) = (a_person(), a_person());
    let in_a = admin(owner, pair.tenant_a);
    let board = id("board");
    owned_board(&pair.a, &board, owner, "A").await;
    owned_board(&pair.b, &board, owner, "B").await;

    let label = unique("Folder");
    let name = FolderName::parse(&label).unwrap_or_else(|error| panic!("{error}"));
    let folder = pair
        .a
        .create_folder(owner, name)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    pair.a
        .add_entry(folder.id, &board, in_a, Entry::Carrying)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let tags = TagSet::parse(&["alpha".to_owned()]).unwrap_or_else(|error| panic!("{error}"));
    pair.a
        .set_tags(&board, Owner::Person(owner), &tags)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    pair.a
        .pin(in_a, &board)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let shared = Shared::Dashboard(&board);
    pair.a
        .grant(shared, Grantee::Person(viewer), Level::Viewer, owner)
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    Filed {
        owner,
        viewer,
        board,
        folder,
    }
}

async fn removed(pair: &Pair, filed: &Filed) {
    pair.a
        .delete_folder(filed.folder.id)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    for store in [&pair.a, &pair.b] {
        Definitions::delete(store, DefinitionKind::Dashboard, &filed.board)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

#[tokio::test]
async fn a_dashboard_listing_shows_only_the_tenant_s_own_board() {
    let Some(pair) = pair().await else {
        return;
    };
    let filed = filed(&pair).await;
    let in_b = admin(filed.owner, pair.tenant_b);

    let listed = pair
        .b
        .page_dashboards(in_b, &DashboardQuery::default(), page())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let seen = listed
        .items
        .iter()
        .find(|item| item.id == filed.board.as_str())
        .unwrap_or_else(|| panic!("B lists its own board"));
    assert_eq!(seen.title.as_deref(), Some("B"));
    assert!(seen.tags.is_empty(), "{:?}", seen.tags);
    let standing = pair
        .b
        .standing(&filed.board, in_b)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .unwrap_or_else(|| panic!("B's board stands"));
    assert!(standing.carried_by.is_empty(), "{standing:?}");
    assert_eq!(standing.granted, None);

    removed(&pair, &filed).await;
}

#[tokio::test]
async fn a_folder_is_seen_and_changed_only_in_its_tenant() {
    let Some(pair) = pair().await else {
        return;
    };
    let filed = filed(&pair).await;
    let (in_a, in_b) = (
        admin(filed.owner, pair.tenant_a),
        admin(filed.owner, pair.tenant_b),
    );
    let id = filed.folder.id;

    let folders = pair
        .b
        .list_folders(in_b)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(folders.folders.iter().all(|seen| seen.seen.folder.id != id));
    assert!(matches!(pair.b.held_folder(id, in_b).await, Ok(None)));
    assert!(matches!(
        pair.b.folders_holding(&filed.board, in_b).await,
        Ok(holding) if holding.is_empty()
    ));
    assert!(matches!(
        pair.b.rename_folder(id, &filed.folder.name).await,
        Ok(false)
    ));
    assert!(matches!(pair.b.delete_folder(id).await, Ok(false)));
    assert!(matches!(
        pair.b
            .add_entry(id, &filed.board, in_b, Entry::Carrying)
            .await,
        Err(FolderError::FolderNotFound(_))
    ));

    let held = pair
        .a
        .held_folder(id, in_a)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        held.map(|held| held.folder.name),
        Some(filed.folder.name.clone())
    );
    assert!(matches!(
        pair.a.folders_holding(&filed.board, in_a).await,
        Ok(holding) if holding.len() == 1
    ));

    removed(&pair, &filed).await;
}

#[tokio::test]
async fn tags_are_listed_and_changed_only_in_their_tenant() {
    let Some(pair) = pair().await else {
        return;
    };
    let filed = filed(&pair).await;
    let in_b = admin(filed.owner, pair.tenant_b);
    let no_tags = TagSet::parse(&[]).unwrap_or_else(|error| panic!("{error}"));

    assert!(matches!(pair.b.list_tags(in_b).await, Ok(tags) if tags.is_empty()));
    assert!(matches!(pair.b.tags_of(&filed.board).await, Ok(names) if names.is_empty()));
    pair.b
        .set_tags(&filed.board, Owner::Person(filed.owner), &no_tags)
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    assert!(matches!(pair.a.tags_of(&filed.board).await, Ok(names) if names.len() == 1));

    removed(&pair, &filed).await;
}

#[tokio::test]
async fn pins_are_read_and_removed_only_in_their_tenant() {
    let Some(pair) = pair().await else {
        return;
    };
    let filed = filed(&pair).await;
    let (in_a, in_b) = (
        admin(filed.owner, pair.tenant_a),
        admin(filed.owner, pair.tenant_b),
    );

    assert!(matches!(pair.b.pins_of(in_b).await, Ok(pins) if pins.is_empty()));
    assert!(matches!(pair.b.unpin(in_b, &filed.board).await, Ok(false)));

    assert!(matches!(pair.a.pins_of(in_a).await, Ok(pins) if pins.len() == 1));

    removed(&pair, &filed).await;
}

#[tokio::test]
async fn a_dashboard_grant_is_read_and_withdrawn_only_in_its_tenant() {
    let Some(pair) = pair().await else {
        return;
    };
    let filed = filed(&pair).await;
    let shared = Shared::Dashboard(&filed.board);

    assert!(matches!(pair.b.grants_of(shared).await, Ok(grants) if grants.is_empty()));
    assert!(matches!(
        pair.b.visibility(&filed.board).await,
        Ok(Some(Visibility::Private))
    ));
    pair.b
        .withdraw(shared, Grantee::Person(filed.viewer), filed.owner)
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    assert!(matches!(pair.a.grants_of(shared).await, Ok(grants) if grants.len() == 1));

    removed(&pair, &filed).await;
}

#[tokio::test]
async fn a_metric_grant_and_its_withdrawal_stay_in_their_tenant() {
    let Some(pair) = pair().await else {
        return;
    };
    let (owner, viewer) = (a_person(), a_person());
    let metric = id("granted");
    let label = DefinitionLabel::of_id(&metric);
    for store in [&pair.a, &pair.b] {
        store
            .create(DefinitionKind::Metric, &metric, &label, &json!({}))
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }
    pair.a
        .grant(
            Shared::Metric(&metric),
            Grantee::Person(viewer),
            Level::Viewer,
            owner,
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    assert!(matches!(
        pair.b.grants_of(Shared::Metric(&metric)).await,
        Ok(grants) if grants.is_empty()
    ));
    pair.b
        .withdraw(Shared::Metric(&metric), Grantee::Person(viewer), owner)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(matches!(
        pair.a.grants_of(Shared::Metric(&metric)).await,
        Ok(grants) if grants.len() == 1
    ));

    for store in [&pair.a, &pair.b] {
        Definitions::delete(store, DefinitionKind::Metric, &metric)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

#[tokio::test]
async fn a_member_s_grants_in_one_tenant_show_nothing_in_another() {
    let Some(pair) = pair().await else {
        return;
    };
    let filed = filed(&pair).await;
    let member = |tenant| Caller {
        person: filed.viewer,
        role: Role::Member,
        tenant,
    };
    pair.a
        .grant(
            Shared::Folder(filed.folder.id),
            Grantee::Person(filed.viewer),
            Level::Viewer,
            filed.owner,
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    let seen_in_a = pair
        .a
        .page_dashboards(member(pair.tenant_a), &DashboardQuery::default(), page())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(
        seen_in_a
            .items
            .iter()
            .any(|item| item.id == filed.board.as_str())
    );

    let in_b = member(pair.tenant_b);
    let seen_in_b = pair
        .b
        .page_dashboards(in_b, &DashboardQuery::default(), page())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(
        seen_in_b.items.is_empty() && seen_in_b.total == 0,
        "B's board is not shared with the member in B: {seen_in_b:?}"
    );
    let standing = pair
        .b
        .standing(&filed.board, in_b)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .unwrap_or_else(|| panic!("B's board stands"));
    assert_eq!(standing.granted, None);
    assert!(standing.carried_by.is_empty(), "{standing:?}");
    assert!(matches!(pair.b.list_folders(in_b).await, Ok(list) if list.folders.is_empty()));

    removed(&pair, &filed).await;
}
