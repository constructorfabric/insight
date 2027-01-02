use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use serde::Serialize;
use toolkit_security::SecurityContext;
use uuid::Uuid;

use super::employee_id::RosterEmployeeIds;
use super::people::{self, PersonChange};
use super::resolution::EXCLUDED_PERSON;
use super::roster::RosterSource;
use super::seed::{
    IdentityInputRow, KnownBinding, PersonAssignment, ResolveOutcome, SeedObservationRow,
    SeedProfile, SourceAccountKey, address_claims, assignments_to_rows, build_profiles,
    group_by_email, journal_email_claims, merge_journal_claims, resolve_assignments,
};

#[async_trait]
pub trait IdentityInputsReader {
    async fn stream(&self, ctx: &SecurityContext) -> anyhow::Result<Vec<IdentityInputRow>>;
}

#[async_trait]
pub trait SeedStore {
    async fn known_account_bindings(
        &self,
        ctx: &SecurityContext,
    ) -> anyhow::Result<HashMap<SourceAccountKey, KnownBinding>>;

    /// The latest employee ID that the roster source states for each person,
    /// as `(employee_id, person_id)` pairs.
    async fn roster_employee_ids(
        &self,
        ctx: &SecurityContext,
        roster: &RosterSource,
    ) -> anyhow::Result<Vec<(String, Uuid)>>;

    async fn journal_emails(&self, ctx: &SecurityContext) -> anyhow::Result<Vec<(String, Uuid)>>;

    async fn apply(
        &self,
        ctx: &SecurityContext,
        author_person_id: Uuid,
        rows: &[SeedObservationRow],
        people: &[PersonChange],
        retained_people: Option<&HashSet<Uuid>>,
    ) -> anyhow::Result<ApplyCounts>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrgChartRefresh {
    Rebuilt {
        rows: u64,
    },
    /// No `persons` row of the tenant changed after the last rebuild.
    Skipped,
}

impl OrgChartRefresh {
    #[must_use]
    pub fn rows_rebuilt(self) -> u64 {
        match self {
            Self::Rebuilt { rows } => rows,
            Self::Skipped => 0,
        }
    }

    #[must_use]
    pub fn skipped(self) -> bool {
        matches!(self, Self::Skipped)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApplyCounts {
    pub observations_inserted: u64,
    pub org_chart: OrgChartRefresh,
    pub people_opened: u64,
    pub people_closed: u64,
    pub people_unchanged: u64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SeedSummary {
    pub people_opened: u64,
    pub people_closed: u64,
    pub people_unchanged: u64,
    pub accounts_read: usize,
    #[serde(rename = "accounts_reused_known")]
    pub reused_known: usize,
    #[serde(rename = "accounts_linked_by_email")]
    pub linked_by_email: usize,
    #[serde(rename = "accounts_linked_by_employee_id")]
    pub linked_by_employee_id: usize,
    #[serde(rename = "accounts_linked_to_seeded_admin")]
    pub linked_to_seeded_admin: usize,
    #[serde(rename = "accounts_minted_new")]
    pub minted: usize,
    #[serde(rename = "accounts_skipped_closed")]
    pub skipped_closed: usize,
    #[serde(rename = "accounts_skipped_no_email")]
    pub skipped_no_email: usize,
    #[serde(rename = "accounts_skipped_no_source_id")]
    pub skipped_no_source_id: usize,
    pub observations_inserted: u64,
    pub org_chart_rows_rebuilt: u64,
    pub org_chart_skipped: bool,
    pub known_binding_conflicts: usize,
    pub operator_settled_groups: usize,
    pub skipped_contested_email: usize,
    pub skipped_excluded: usize,
    #[serde(rename = "accounts_minted_from_roster")]
    pub minted_from_roster: usize,
}

pub async fn seed_from_rows<S>(
    rows: Vec<IdentityInputRow>,
    store: &S,
    ctx: &SecurityContext,
    author_person_id: Uuid,
    roster: Option<&RosterSource>,
    mint: impl FnMut() -> Uuid,
) -> anyhow::Result<SeedSummary>
where
    S: SeedStore + ?Sized,
{
    let profiles = build_profiles(rows);
    let accounts_read = profiles.len();
    warn_if_roster_spans_instances(&profiles, roster);

    let known = store.known_account_bindings(ctx).await?;
    let claims = merge_journal_claims(
        address_claims(
            profiles.iter().map(|p| (&p.account, p.emails.as_slice())),
            &known,
        ),
        journal_email_claims(store.journal_emails(ctx).await?),
    );
    let groups = group_by_email(profiles);
    let employee_ids = match roster {
        Some(roster) => {
            RosterEmployeeIds::from_pairs(store.roster_employee_ids(ctx, roster).await?)
        }
        None => RosterEmployeeIds::default(),
    };
    let outcome = resolve_assignments(groups, &known, &claims, employee_ids, roster, mint);
    tracing::info!(
        accounts = accounts_read,
        minted = outcome.minted,
        minted_from_roster = outcome.minted_from_roster,
        reused = outcome.reused_known,
        linked = outcome.linked_by_email,
        linked_by_employee_id = outcome.linked_by_employee_id,
        linked_to_seeded_admin = outcome.linked_to_seeded_admin,
        skipped_contested_email = outcome.skipped_contested_email,
        roster = roster.map(RosterSource::name),
        "persons-seed: resolved"
    );
    warn_if_roster_matched_nothing(&outcome, roster);

    let observation_rows = assignments_to_rows(&outcome.assignments, author_person_id, &known);
    let people_changes = people::changes(&outcome.assignments, roster);
    let retained_people = retained_roster_people(&known, &outcome.assignments, roster);
    tracing::info!(
        observation_rows = observation_rows.len(),
        "persons-seed: applying"
    );
    let counts = store
        .apply(
            ctx,
            author_person_id,
            &observation_rows,
            &people_changes,
            retained_people.as_ref(),
        )
        .await?;
    tracing::info!(
        observations_inserted = counts.observations_inserted,
        org_chart_rows_rebuilt = counts.org_chart.rows_rebuilt(),
        org_chart_skipped = counts.org_chart.skipped(),
        "persons-seed: applied"
    );

    Ok(SeedSummary {
        people_opened: counts.people_opened,
        people_closed: counts.people_closed,
        people_unchanged: counts.people_unchanged,
        accounts_read,
        reused_known: outcome.reused_known,
        linked_by_email: outcome.linked_by_email,
        linked_by_employee_id: outcome.linked_by_employee_id,
        linked_to_seeded_admin: outcome.linked_to_seeded_admin,
        minted: outcome.minted,
        skipped_closed: outcome.skipped_closed,
        skipped_no_email: outcome.skipped_no_email,
        skipped_no_source_id: outcome.skipped_no_source_id,
        observations_inserted: counts.observations_inserted,
        org_chart_rows_rebuilt: counts.org_chart.rows_rebuilt(),
        org_chart_skipped: counts.org_chart.skipped(),
        known_binding_conflicts: outcome.known_binding_conflicts,
        operator_settled_groups: outcome.operator_settled_groups,
        skipped_contested_email: outcome.skipped_contested_email,
        skipped_excluded: outcome.skipped_excluded,
        minted_from_roster: outcome.minted_from_roster,
    })
}

fn retained_roster_people(
    known: &HashMap<SourceAccountKey, KnownBinding>,
    assignments: &[PersonAssignment],
    roster: Option<&RosterSource>,
) -> Option<HashSet<Uuid>> {
    let roster = roster?;
    let mut holders = known
        .iter()
        .filter(|(account, binding)| {
            roster.speaks_for(&account.source_type) && binding.person_id != EXCLUDED_PERSON
        })
        .map(|(account, binding)| (account.clone(), binding.person_id))
        .collect::<HashMap<_, _>>();

    for assignment in assignments {
        for profile in &assignment.profiles {
            if !roster.speaks_for(&profile.account.source_type) {
                continue;
            }
            match profile.roster_membership {
                Some(membership) if membership.active => {
                    holders.insert(profile.account.clone(), assignment.person_id);
                }
                Some(_) => {
                    holders.remove(&profile.account);
                }
                None => {}
            }
        }
    }

    Some(holders.into_values().collect())
}

fn warn_if_roster_matched_nothing(outcome: &ResolveOutcome, roster: Option<&RosterSource>) {
    let Some(roster) = roster else {
        return;
    };
    if outcome.minted_from_roster > 0 || outcome.skipped_no_email == 0 {
        return;
    }

    tracing::warn!(
        roster = roster.name(),
        addressless_accounts = outcome.skipped_no_email,
        "persons-seed: the configured roster minted nothing while addressless \
         accounts were skipped; check the name against the source_type the \
         connector emits"
    );
}

fn warn_if_roster_spans_instances(profiles: &[SeedProfile], roster: Option<&RosterSource>) {
    let Some(roster) = roster else {
        return;
    };

    let instances: HashSet<Uuid> = profiles
        .iter()
        .filter(|p| roster.speaks_for(&p.account.source_type))
        .map(|p| p.account.source_id)
        .collect();
    if instances.len() < 2 {
        return;
    }

    tracing::warn!(
        roster = roster.name(),
        instances = instances.len(),
        "persons-seed: the configured roster covers several connector instances; \
         an addressless person listed by more than one of them will be minted \
         once per instance, and no automation can join those persons"
    );
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use sea_orm::prelude::DateTime;

    use super::*;
    use crate::domain::employee_id::EMPLOYEE_ID_VALUE_TYPE;
    use crate::domain::job_context::job_ctx;
    use crate::domain::provenance::Provenance;
    use crate::domain::resolution::BINDING_VALUE_TYPE;
    use crate::domain::seed::Author;

    type RowKey = (Uuid, String, Uuid, String, DateTime);

    #[derive(Default)]
    struct FakeStore {
        known: HashMap<SourceAccountKey, KnownBinding>,
        employee_ids: Vec<(String, Uuid)>,
        journal: Vec<(String, Uuid)>,
        applied: Mutex<Vec<SeedObservationRow>>,
    }

    impl FakeStore {
        fn person_of(&self, account_id: &str) -> anyhow::Result<Option<Uuid>> {
            Ok(self
                .bindings_applied_over_known()?
                .into_iter()
                .find(|(account, _)| account.account_id == account_id)
                .map(|(_, binding)| binding.person_id))
        }

        fn applied_rows(&self) -> anyhow::Result<Vec<SeedObservationRow>> {
            Ok(self
                .applied
                .lock()
                .map_err(|_| anyhow::anyhow!("applied rows poisoned"))?
                .clone())
        }

        fn bindings_applied_over_known(
            &self,
        ) -> anyhow::Result<HashMap<SourceAccountKey, KnownBinding>> {
            let applied = self
                .applied_rows()?
                .into_iter()
                .filter(|row| row.value_type == BINDING_VALUE_TYPE)
                .filter_map(|row| {
                    let account = SourceAccountKey {
                        source_type: row.source_type,
                        source_id: row.source_id,
                        account_id: row.value_id?,
                    };
                    let binding = KnownBinding {
                        person_id: row.person_id,
                        author: Author::from_wire(row.author_person_id),
                        provenance: Provenance::of_reason(row.reason.as_deref()),
                    };
                    Some((account, binding))
                });
            Ok(self.known.clone().into_iter().chain(applied).collect())
        }

        fn row_keys(&self) -> anyhow::Result<HashSet<RowKey>> {
            Ok(self
                .applied_rows()?
                .into_iter()
                .map(|row| {
                    (
                        row.person_id,
                        row.source_type,
                        row.source_id,
                        row.value_type,
                        row.created_at,
                    )
                })
                .collect())
        }
    }
    #[async_trait]
    impl SeedStore for FakeStore {
        async fn known_account_bindings(
            &self,
            _ctx: &SecurityContext,
        ) -> anyhow::Result<HashMap<SourceAccountKey, KnownBinding>> {
            Ok(self.known.clone())
        }
        async fn roster_employee_ids(
            &self,
            _ctx: &SecurityContext,
            _roster: &RosterSource,
        ) -> anyhow::Result<Vec<(String, Uuid)>> {
            Ok(self.employee_ids.clone())
        }
        async fn journal_emails(
            &self,
            _ctx: &SecurityContext,
        ) -> anyhow::Result<Vec<(String, Uuid)>> {
            Ok(self.journal.clone())
        }
        async fn apply(
            &self,
            _ctx: &SecurityContext,
            _author: Uuid,
            rows: &[SeedObservationRow],
            people: &[PersonChange],
            _retained_people: Option<&HashSet<Uuid>>,
        ) -> anyhow::Result<ApplyCounts> {
            self.applied
                .lock()
                .map_err(|_| anyhow::anyhow!("applied rows poisoned"))?
                .extend_from_slice(rows);
            Ok(ApplyCounts {
                observations_inserted: rows.len() as u64,
                org_chart: OrgChartRefresh::Rebuilt { rows: 0 },
                people_opened: people
                    .iter()
                    .filter(|change| matches!(change, PersonChange::Upsert(_)))
                    .count() as u64,
                people_closed: people
                    .iter()
                    .filter(|change| matches!(change, PersonChange::Close { .. }))
                    .count() as u64,
                people_unchanged: 0,
            })
        }
    }

    fn input(src: &str, acct: &str, vt: &str, val: &str, t: DateTime) -> IdentityInputRow {
        IdentityInputRow {
            source_type: src.to_owned(),
            source_id: Uuid::from_u128(1),
            source_account_id: acct.to_owned(),
            value_type: vt.to_owned(),
            value: val.to_owned(),
            synced_at: t,
            is_delete: false,
        }
    }

    fn counter() -> impl FnMut() -> Uuid {
        let mut n = 0u128;
        move || {
            n += 1;
            Uuid::from_u128(n)
        }
    }

    #[tokio::test]
    async fn seed_from_rows_wires_pipeline_end_to_end() -> anyhow::Result<()> {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let rows = vec![
            input("bamboohr", "5001", "id", "5001", t),
            input("bamboohr", "5001", "email", "anna@corp.com", t),
            input("bamboohr", "5001", "display_name", "Anna P", t),
            input("slack", "U777", "id", "U777", t),
            input("slack", "U777", "email", "anna@corp.com", t),
            input("bamboohr", "5000", "id", "5000", t),
            input("bamboohr", "5000", "email", "boris@corp.com", t),
        ];
        let store = FakeStore::default();

        let summary = seed_from_rows(
            rows,
            &store,
            &job_ctx(Uuid::from_u128(9))?,
            Uuid::from_u128(99),
            None,
            counter(),
        )
        .await?;

        assert_eq!(summary.accounts_read, 3, "5001 + U777 + 5000");
        assert_eq!(
            summary.minted, 3,
            "counts profiles across the minted groups"
        );
        assert_eq!(summary.reused_known, 0);
        assert_eq!(summary.linked_by_email, 0);
        assert_eq!(summary.observations_inserted, 7);
        Ok(())
    }

    #[tokio::test]
    async fn a_new_account_links_to_the_person_the_journal_already_gave_that_email()
    -> anyhow::Result<()> {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let held = Uuid::from_u128(70);
        let rows = vec![
            input("github", "gh-1", "id", "gh-1", t),
            input("github", "gh-1", "email", "Ada@Example.com", t),
        ];
        let store = FakeStore {
            journal: vec![("ada@example.com".to_owned(), held)],
            ..FakeStore::default()
        };

        let summary = seed_from_rows(
            rows,
            &store,
            &job_ctx(Uuid::from_u128(9))?,
            Uuid::from_u128(99),
            None,
            counter(),
        )
        .await?;

        assert_eq!(summary.linked_by_email, 1);
        assert_eq!(summary.minted, 0);
        assert_eq!(store.person_of("gh-1")?, Some(held));
        Ok(())
    }

    #[tokio::test]
    async fn seed_from_rows_reuses_known_binding() -> anyhow::Result<()> {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let rows = vec![input("bamboohr", "5000", "email", "boris@corp.com", t)];
        let mut known = HashMap::new();
        known.insert(
            SourceAccountKey {
                source_type: "bamboohr".to_owned(),
                source_id: Uuid::from_u128(1),
                account_id: "5000".to_owned(),
            },
            KnownBinding {
                person_id: Uuid::from_u128(7),
                author: Author::System,
                provenance: Provenance::Resolved,
            },
        );
        let store = FakeStore {
            known,
            ..FakeStore::default()
        };

        let summary = seed_from_rows(
            rows,
            &store,
            &job_ctx(Uuid::from_u128(9))?,
            Uuid::from_u128(99),
            None,
            counter(),
        )
        .await?;
        assert_eq!(summary.reused_known, 1);
        assert_eq!(summary.minted, 0);
        assert_eq!(summary.observations_inserted, 1);
        Ok(())
    }

    #[tokio::test]
    async fn the_roster_this_service_is_handed_is_the_one_that_mints() -> anyhow::Result<()> {
        let at: DateTime = "2026-01-01T00:00:00".parse()?;
        let rows = vec![
            input("bamboohr", "e-1", "id", "e-1", at),
            input("bamboohr", "e-1", "roster_membership", "active", at),
        ];
        let store = FakeStore::default();
        let Some(roster) = RosterSource::parse("bamboohr") else {
            panic!("a named source must parse");
        };

        let summary = seed_from_rows(
            rows,
            &store,
            &job_ctx(Uuid::from_u128(9))?,
            Uuid::from_u128(99),
            Some(&roster),
            counter(),
        )
        .await?;

        assert_eq!(summary.minted_from_roster, 1, "the roster reached the mint");
        assert_eq!(summary.skipped_no_email, 0);
        assert_eq!(
            summary.minted, 0,
            "counted apart from an address-matched mint"
        );
        Ok(())
    }

    #[tokio::test]
    async fn without_a_roster_the_same_input_resolves_to_nothing() -> anyhow::Result<()> {
        let at: DateTime = "2026-01-01T00:00:00".parse()?;
        let rows = vec![input("bamboohr", "e-1", "id", "e-1", at)];
        let store = FakeStore::default();

        let summary = seed_from_rows(
            rows,
            &store,
            &job_ctx(Uuid::from_u128(9))?,
            Uuid::from_u128(99),
            None,
            counter(),
        )
        .await?;

        assert_eq!(summary.minted_from_roster, 0);
        assert_eq!(summary.skipped_no_email, 1);
        assert_eq!(summary.observations_inserted, 0, "nothing to write");
        Ok(())
    }

    const ANN: Uuid = Uuid::from_u128(0xA11);
    const BOB: Uuid = Uuid::from_u128(0xB0B);
    const SAM: Uuid = Uuid::from_u128(0x5A);
    const ROSTER_MINTED: Uuid = Uuid::from_u128(0x5A_11);

    fn key(src: &str, acct: &str) -> SourceAccountKey {
        SourceAccountKey {
            source_type: src.to_owned(),
            source_id: Uuid::from_u128(1),
            account_id: acct.to_owned(),
        }
    }

    fn bound(person: Uuid, provenance: Provenance) -> KnownBinding {
        KnownBinding {
            person_id: person,
            author: Author::System,
            provenance,
        }
    }

    fn carrying(src: &str, acct: &str, emails: &[&str], t: DateTime) -> Vec<IdentityInputRow> {
        let mut rows: Vec<IdentityInputRow> = emails
            .iter()
            .map(|email| input(src, acct, "email", email, t))
            .collect();
        rows.push(input(src, acct, BINDING_VALUE_TYPE, acct, t));
        rows
    }

    async fn seed(
        rows: Vec<IdentityInputRow>,
        store: &FakeStore,
        roster: Option<&RosterSource>,
    ) -> anyhow::Result<SeedSummary> {
        seed_from_rows(
            rows,
            store,
            &job_ctx(Uuid::from_u128(9))?,
            Uuid::from_u128(99),
            roster,
            counter(),
        )
        .await
    }

    #[tokio::test]
    async fn an_address_names_the_person_whose_account_carries_it() -> anyhow::Result<()> {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let rows = [
            carrying(
                "directory",
                "U1",
                &["ann.guest@example.com", "ann@example.com"],
                t,
            ),
            carrying("github", "G1", &["ann@example.com"], t),
        ]
        .concat();
        let store = FakeStore {
            known: HashMap::from([(key("directory", "U1"), bound(ANN, Provenance::Resolved))]),
            ..FakeStore::default()
        };

        seed(rows, &store, None).await?;

        assert_eq!(store.person_of("G1")?, Some(ANN));
        Ok(())
    }

    #[tokio::test]
    async fn an_address_carried_by_accounts_of_two_persons_links_and_mints_nobody()
    -> anyhow::Result<()> {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let rows = [
            carrying(
                "directory",
                "U1",
                &["ann@example.com", "team@example.com"],
                t,
            ),
            carrying(
                "directory",
                "U2",
                &["bob@example.com", "team@example.com"],
                t,
            ),
            carrying("github", "G1", &["team@example.com"], t),
        ]
        .concat();
        let store = FakeStore {
            known: HashMap::from([
                (key("directory", "U1"), bound(ANN, Provenance::Resolved)),
                (key("directory", "U2"), bound(BOB, Provenance::Resolved)),
            ]),
            ..FakeStore::default()
        };

        let summary = seed(rows, &store, None).await?;

        assert_eq!(
            (
                summary.linked_by_email,
                summary.minted,
                summary.skipped_contested_email
            ),
            (0, 0, 1),
            "(linked by email, minted, skipped as contested)"
        );
        assert_eq!(store.person_of("G1")?, None);
        Ok(())
    }

    fn contested_beside_a_bound_account(
        earlier: DateTime,
        later: DateTime,
    ) -> Vec<IdentityInputRow> {
        let mut rows = carrying("directory", "U1", &["ann@example.com"], later);
        rows.push(input(
            "directory",
            "U1",
            "email",
            "alerts@example.com",
            earlier,
        ));
        rows.extend(carrying(
            "directory",
            "U2",
            &["alerts@example.com", "bob@example.com"],
            later,
        ));
        rows.extend(carrying("github", "G1", &["alerts@example.com"], later));
        rows
    }

    #[tokio::test]
    async fn a_newcomer_on_a_contested_address_joins_no_person_even_beside_a_bound_account()
    -> anyhow::Result<()> {
        let earlier: DateTime = "2026-01-01T00:00:00".parse()?;
        let later: DateTime = "2026-02-01T00:00:00".parse()?;
        let store = FakeStore {
            known: HashMap::from([
                (key("directory", "U1"), bound(ANN, Provenance::Resolved)),
                (key("directory", "U2"), bound(BOB, Provenance::Resolved)),
            ]),
            ..FakeStore::default()
        };

        let summary = seed(
            contested_beside_a_bound_account(earlier, later),
            &store,
            None,
        )
        .await?;

        assert_eq!(store.person_of("G1")?, None, "the newcomer joined a person");
        assert_eq!(store.person_of("U2")?, Some(BOB), "the bound account moved");
        assert_eq!(summary.skipped_contested_email, 1);
        Ok(())
    }

    #[tokio::test]
    async fn a_second_run_over_the_first_runs_bindings_writes_nothing_new_and_moves_nobody()
    -> anyhow::Result<()> {
        let earlier: DateTime = "2026-01-01T00:00:00".parse()?;
        let later: DateTime = "2026-02-01T00:00:00".parse()?;
        let rows = [
            contested_beside_a_bound_account(earlier, later),
            carrying("jira", "J1", &["ann@example.com"], later),
            carrying("zoom", "Z1", &["carol@example.com"], later),
        ]
        .concat();
        let first = FakeStore {
            known: HashMap::from([
                (key("directory", "U1"), bound(ANN, Provenance::Resolved)),
                (key("directory", "U2"), bound(BOB, Provenance::Resolved)),
            ]),
            ..FakeStore::default()
        };
        let ctx = job_ctx(Uuid::from_u128(9))?;
        let system = Author::System.wire_id();

        seed_from_rows(rows.clone(), &first, &ctx, system, None, counter()).await?;
        let second = FakeStore {
            known: first.bindings_applied_over_known()?,
            ..FakeStore::default()
        };
        let mut unseen = 0xFFFF_0000_u128;
        seed_from_rows(rows, &second, &ctx, system, None, move || {
            unseen += 1;
            Uuid::from_u128(unseen)
        })
        .await?;

        let new_keys: Vec<_> = second
            .row_keys()?
            .difference(&first.row_keys()?)
            .cloned()
            .collect();
        assert_eq!(new_keys, Vec::new(), "the second run wrote new rows");
        let rewritten_ids: Vec<String> = second
            .applied_rows()?
            .into_iter()
            .filter(|row| row.value_type == BINDING_VALUE_TYPE)
            .filter_map(|row| row.value_id)
            .collect();
        assert_eq!(
            rewritten_ids,
            Vec::<String>::new(),
            "the second run wrote an id row for an account that kept its person"
        );
        assert_eq!(
            second.bindings_applied_over_known()?,
            first.bindings_applied_over_known()?,
            "an account moved"
        );
        Ok(())
    }

    #[tokio::test]
    async fn an_admin_stays_the_author_of_a_binding_after_the_source_changes_the_account()
    -> anyhow::Result<()> {
        let changed: DateTime = "2026-02-01T00:00:00".parse()?;
        let mut rows = carrying("directory", "U1", &["ann@example.com"], changed);
        rows.push(input("directory", "U1", "display_name", "Ann", changed));
        let decision = KnownBinding {
            person_id: ANN,
            author: Author::Operator(Uuid::from_u128(0xAD)),
            provenance: Provenance::Resolved,
        };
        let store = FakeStore {
            known: HashMap::from([(key("directory", "U1"), decision)]),
            ..FakeStore::default()
        };
        let ctx = job_ctx(Uuid::from_u128(9))?;

        seed_from_rows(
            rows,
            &store,
            &ctx,
            Author::System.wire_id(),
            None,
            counter(),
        )
        .await?;

        assert_eq!(
            store
                .bindings_applied_over_known()?
                .get(&key("directory", "U1")),
            Some(&decision)
        );
        Ok(())
    }

    fn stating(
        src: &str,
        acct: &str,
        email: &str,
        employee_id: Option<&str>,
        t: DateTime,
    ) -> Vec<IdentityInputRow> {
        let mut rows = carrying(src, acct, &[email], t);
        rows.extend(employee_id.map(|id| input(src, acct, EMPLOYEE_ID_VALUE_TYPE, id, t)));
        rows
    }

    #[tokio::test]
    async fn on_a_contested_address_each_unbound_account_links_only_by_its_own_employee_id()
    -> anyhow::Result<()> {
        type Outcome = (Vec<(&'static str, Option<Uuid>)>, usize);

        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let claimants = [
            carrying(
                "directory",
                "U1",
                &["ann@example.com", "team@example.com"],
                t,
            ),
            carrying(
                "directory",
                "U2",
                &["bob@example.com", "team@example.com"],
                t,
            ),
        ]
        .concat();
        let roster = RosterSource::parse("bamboohr");
        let cases: [(&str, Vec<IdentityInputRow>, Outcome); 4] = [
            (
                "no ID, beside a bound account whose ID names a claimant",
                [
                    stating("chat", "C1", "team@example.com", Some("E-1"), t),
                    stating("github", "G1", "team@example.com", None, t),
                ]
                .concat(),
                (vec![("G1", None)], 1),
            ),
            (
                "its own ID names the other claimant",
                [
                    stating("chat", "C1", "team@example.com", Some("E-1"), t),
                    stating("github", "G1", "team@example.com", Some("E-2"), t),
                ]
                .concat(),
                (vec![("G1", Some(BOB))], 0),
            ),
            (
                "no ID, beside an unbound account whose ID names a claimant",
                [
                    stating("github", "G1", "team@example.com", None, t),
                    stating("jira", "J1", "team@example.com", Some("E-1"), t),
                ]
                .concat(),
                (vec![("G1", None), ("J1", Some(ANN))], 1),
            ),
            (
                "an uncontested address still shares the ID of its group",
                [
                    stating("github", "G1", "new@example.com", None, t),
                    stating("jira", "J1", "new@example.com", Some("E-1"), t),
                ]
                .concat(),
                (vec![("G1", Some(ANN)), ("J1", Some(ANN))], 0),
            ),
        ];

        let mut got: Vec<(&str, Outcome)> = Vec::new();
        let mut want: Vec<(&str, Outcome)> = Vec::new();
        for (case, newcomers, expected) in cases {
            let store = FakeStore {
                known: HashMap::from([
                    (key("directory", "U1"), bound(ANN, Provenance::Resolved)),
                    (key("directory", "U2"), bound(BOB, Provenance::Resolved)),
                    (key("chat", "C1"), bound(ANN, Provenance::Resolved)),
                ]),
                employee_ids: vec![("E-1".to_owned(), ANN), ("E-2".to_owned(), BOB)],
                ..FakeStore::default()
            };

            let summary = seed(
                [claimants.clone(), newcomers].concat(),
                &store,
                roster.as_ref(),
            )
            .await?;

            let mut persons = Vec::new();
            for (account, _) in &expected.0 {
                persons.push((*account, store.person_of(account)?));
            }
            got.push((case, (persons, summary.skipped_contested_email)));
            want.push((case, expected));
        }
        assert_eq!(
            got, want,
            "(accounts and their persons, skipped as contested)"
        );
        Ok(())
    }

    #[tokio::test]
    async fn an_address_an_account_carried_earlier_still_claims_it() -> anyhow::Result<()> {
        let earlier: DateTime = "2026-01-01T00:00:00".parse()?;
        let later: DateTime = "2026-02-01T00:00:00".parse()?;
        let mut rows = carrying("directory", "U1", &["ann.new@example.com"], later);
        rows.push(input(
            "directory",
            "U1",
            "email",
            "ann@example.com",
            earlier,
        ));
        rows.extend(carrying("github", "G1", &["ann@example.com"], later));
        let store = FakeStore {
            known: HashMap::from([(key("directory", "U1"), bound(ANN, Provenance::Resolved))]),
            ..FakeStore::default()
        };

        seed(rows, &store, None).await?;

        assert_eq!(store.person_of("G1")?, Some(ANN));
        Ok(())
    }

    #[tokio::test]
    async fn a_roster_mint_keeps_its_person_beside_an_automatic_binding_on_its_address()
    -> anyhow::Result<()> {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let rows = [
            carrying("bamboohr", "e-1", &["sam@example.com"], t),
            carrying(
                "directory",
                "U1",
                &["sam.chat@example.com", "sam@example.com"],
                t,
            ),
        ]
        .concat();
        let store = FakeStore {
            known: HashMap::from([
                (
                    key("bamboohr", "e-1"),
                    bound(ROSTER_MINTED, Provenance::RosterMint),
                ),
                (key("directory", "U1"), bound(SAM, Provenance::Resolved)),
            ]),
            ..FakeStore::default()
        };
        let roster = RosterSource::parse("bamboohr");

        seed(rows, &store, roster.as_ref()).await?;

        assert_eq!(
            (store.person_of("e-1")?, store.person_of("U1")?),
            (Some(ROSTER_MINTED), Some(SAM))
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_new_account_joins_no_person_beside_an_operator_decision_for_another_person()
    -> anyhow::Result<()> {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let rows = [
            carrying(
                "directory",
                "U1",
                &["ann@example.com", "shared@example.com"],
                t,
            ),
            carrying("chat", "C1", &["bob@example.com", "shared@example.com"], t),
            carrying("github", "G1", &["shared@example.com"], t),
        ]
        .concat();
        let decision = KnownBinding {
            person_id: BOB,
            author: Author::Operator(Uuid::from_u128(0xAD)),
            provenance: Provenance::Resolved,
        };
        let store = FakeStore {
            known: HashMap::from([
                (key("directory", "U1"), bound(ANN, Provenance::Resolved)),
                (key("chat", "C1"), decision),
            ]),
            ..FakeStore::default()
        };

        let summary = seed(rows, &store, None).await?;

        assert_eq!(
            (
                store.person_of("G1")?,
                store.person_of("U1")?,
                store.person_of("C1")?,
                summary.skipped_contested_email
            ),
            (None, Some(ANN), Some(BOB), 1),
            "(the new account, the automatic carrier, the operator's carrier, skipped as contested)"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_github_organisation_roster_keeps_each_person_across_runs() -> anyhow::Result<()> {
        let joined: DateTime = "2026-01-01T00:00:00".parse()?;
        let stated = joined + chrono::TimeDelta::days(1);
        let run_1 = vec![
            input("github", "M", BINDING_VALUE_TYPE, "M", joined),
            input("github", "M", "roster_membership", "active", joined),
            input("github", "X", "email", "x@example.com", stated),
            input("github", "X", "email", "m@example.com", joined),
            input("github", "X", BINDING_VALUE_TYPE, "X", joined),
        ];
        let mut run_2 = vec![input("github", "M", "email", "m@example.com", stated)];
        run_2.extend(run_1.clone());
        let roster = RosterSource::parse("github");
        let ctx = job_ctx(Uuid::from_u128(9))?;
        let system = Author::System.wire_id();
        let unseen = || {
            let mut n = 0xFFFF_0000_u128;
            move || {
                n += 1;
                Uuid::from_u128(n)
            }
        };

        let first = FakeStore::default();
        seed_from_rows(run_1, &first, &ctx, system, roster.as_ref(), counter()).await?;
        let member = first.person_of("M")?;
        let other = first.person_of("X")?;
        assert!(
            member.is_some() && other.is_some() && member != other,
            "run 1 gives each account its own person: {member:?}, {other:?}"
        );

        let second = FakeStore {
            known: first.bindings_applied_over_known()?,
            ..FakeStore::default()
        };
        seed_from_rows(
            run_2.clone(),
            &second,
            &ctx,
            system,
            roster.as_ref(),
            unseen(),
        )
        .await?;
        assert_eq!(
            (second.person_of("M")?, second.person_of("X")?),
            (member, other),
            "a stated address moved a bound account"
        );

        let third = FakeStore {
            known: second.bindings_applied_over_known()?,
            ..FakeStore::default()
        };
        seed_from_rows(run_2, &third, &ctx, system, roster.as_ref(), unseen()).await?;
        let new_keys: Vec<_> = third
            .row_keys()?
            .difference(&second.row_keys()?)
            .cloned()
            .collect();
        assert_eq!(
            third.bindings_applied_over_known()?,
            second.bindings_applied_over_known()?,
            "an account moved"
        );
        assert_eq!(new_keys, Vec::new(), "the third run wrote new rows");
        Ok(())
    }

    #[tokio::test]
    async fn a_roster_only_person_still_claims_its_address_for_a_new_account() -> anyhow::Result<()>
    {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let rows = [
            carrying(
                "bamboohr",
                "e-1",
                &["sam.home@example.com", "sam@example.com"],
                t,
            ),
            carrying("github", "G1", &["sam@example.com"], t),
        ]
        .concat();
        let store = FakeStore {
            known: HashMap::from([(
                key("bamboohr", "e-1"),
                bound(ROSTER_MINTED, Provenance::RosterMint),
            )]),
            ..FakeStore::default()
        };
        let roster = RosterSource::parse("bamboohr");

        seed(rows, &store, roster.as_ref()).await?;

        assert_eq!(store.person_of("G1")?, Some(ROSTER_MINTED));
        Ok(())
    }

    #[tokio::test]
    async fn an_excluded_account_claims_no_address() -> anyhow::Result<()> {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let rows = [
            carrying("github", "gh-bot", &["ops@example.com"], t),
            carrying(
                "directory",
                "U1",
                &["ann@example.com", "ops@example.com"],
                t,
            ),
            carrying("jira", "J1", &["ops@example.com"], t),
        ]
        .concat();
        let excluded = KnownBinding {
            person_id: EXCLUDED_PERSON,
            author: Author::Operator(Uuid::from_u128(0xAD)),
            provenance: Provenance::Resolved,
        };
        let store = FakeStore {
            known: HashMap::from([
                (key("github", "gh-bot"), excluded),
                (key("directory", "U1"), bound(ANN, Provenance::Resolved)),
            ]),
            ..FakeStore::default()
        };

        let summary = seed(rows, &store, None).await?;

        assert_eq!(
            store.person_of("J1")?,
            Some(ANN),
            "the excluded account must not contest the address"
        );
        assert_eq!(summary.skipped_excluded, 1);
        Ok(())
    }

    #[test]
    fn a_roster_account_retains_its_person_only_while_its_membership_is_active()
    -> anyhow::Result<()> {
        let at: DateTime = "2026-01-01T00:00:00".parse()?;
        let known = HashMap::from([(key("bamboohr", "e-1"), bound(SAM, Provenance::Resolved))]);
        let profiles = build_profiles(vec![
            input("bamboohr", "e-1", "id", "e-1", at),
            input("bamboohr", "e-1", "roster_membership", "inactive", at),
            input("bamboohr", "e-2", "id", "e-2", at),
            input("bamboohr", "e-2", "roster_membership", "active", at),
        ]);
        let roster = RosterSource::parse("bamboohr");
        let outcome = resolve_assignments(
            group_by_email(profiles),
            &known,
            &HashMap::new(),
            RosterEmployeeIds::default(),
            roster.as_ref(),
            counter(),
        );

        assert_eq!(
            retained_roster_people(&known, &outcome.assignments, roster.as_ref()),
            Some(HashSet::from([Uuid::from_u128(1)])),
            "a member who left releases its person and a new member holds its minted one"
        );
        Ok(())
    }

    #[test]
    fn an_unobserved_roster_binding_is_retained_conservatively() {
        let account = SourceAccountKey {
            source_type: "bamboohr".to_owned(),
            source_id: Uuid::from_u128(1),
            account_id: "e-1".to_owned(),
        };
        let known = HashMap::from([(
            account,
            KnownBinding {
                person_id: Uuid::from_u128(1),
                author: Author::System,
                provenance: crate::domain::provenance::Provenance::Resolved,
            },
        )]);
        let Some(roster) = RosterSource::parse("bamboohr") else {
            panic!("bamboohr is a roster source");
        };

        assert_eq!(
            retained_roster_people(&known, &[], Some(&roster)),
            Some(HashSet::from([Uuid::from_u128(1)]))
        );
    }

    #[test]
    fn no_configured_roster_disables_binding_based_closure() {
        assert_eq!(retained_roster_people(&HashMap::new(), &[], None), None);
    }
}
