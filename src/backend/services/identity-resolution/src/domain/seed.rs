use std::collections::{BTreeSet, HashMap, HashSet};

use sea_orm::prelude::DateTime;
use uuid::Uuid;

use super::employee_id::RosterEmployeeIds;
use super::observation_slot::SlotAllocator;
use super::provenance::{Provenance, ROSTER_MINT_REASON};
use super::resolution::{BINDING_VALUE_TYPE, EXCLUDED_PERSON};
use super::roster::RosterSource;
use super::tenant_admin_seed::{TENANT_ADMIN_SEED_LINK_REASON, seeded_admin_person};

pub const MAX_VALUE_ID_CHARS: usize = 320;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SourceAccountKey {
    pub source_type: String,
    pub source_id: Uuid,
    pub account_id: String,
}

#[derive(Debug, Clone)]
pub struct IdentityInputRow {
    pub source_type: String,
    pub source_id: Uuid,
    pub source_account_id: String,
    pub value_type: String,
    pub value: String,
    pub synced_at: DateTime,
    pub is_delete: bool,
}

#[derive(Debug, Clone)]
pub struct SeedProfile {
    pub account: SourceAccountKey,
    pub latest_email: Option<String>,
    pub emails: Vec<NormalizedEmail>,
    pub is_closed: bool,
    pub roster_membership: Option<RosterMembership>,
    pub observations: Vec<IdentityInputRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RosterMembership {
    pub active: bool,
    pub observed_at: DateTime,
}

#[derive(Debug, Clone)]
pub struct SeedObservationRow {
    pub value_type: String,
    pub source_type: String,
    pub source_id: Uuid,
    pub value_id: Option<String>,
    pub value_full_text: Option<String>,
    pub value: Option<String>,
    pub person_id: Uuid,
    pub author_person_id: Uuid,
    pub reason: Option<String>,
    pub created_at: DateTime,
}

#[derive(Debug, Clone)]
pub struct ProfileGroup {
    pub profiles: Vec<SeedProfile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Author {
    System,
    Operator(Uuid),
}

impl Author {
    #[must_use]
    pub fn from_wire(author_person_id: Uuid) -> Self {
        if author_person_id.is_nil() {
            Self::System
        } else {
            Self::Operator(author_person_id)
        }
    }

    #[must_use]
    pub const fn wire_id(self) -> Uuid {
        match self {
            Self::System => Uuid::nil(),
            Self::Operator(person_id) => person_id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownBinding {
    pub person_id: Uuid,
    pub author: Author,
    pub provenance: Provenance,
}

impl KnownBinding {
    #[must_use]
    pub const fn is_operator_authored(&self) -> bool {
        matches!(self.author, Author::Operator(_))
    }

    #[must_use]
    fn is_unconfirmed_mint(&self) -> bool {
        !self.is_operator_authored() && self.provenance != Provenance::Resolved
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignmentKind {
    ReusedKnown,
    LinkedByEmail,
    /// The group has no address match, and its employee ID names one roster person.
    LinkedByEmployeeId,
    /// The account has the source type and external ID of a seeded admin.
    LinkedToSeededAdmin,
    Minted,
    MintedFromRoster,
}

#[derive(Debug, Clone)]
pub struct PersonAssignment {
    pub person_id: Uuid,
    pub kind: AssignmentKind,
    pub profiles: Vec<SeedProfile>,
}

#[derive(Debug, Default)]
pub struct ResolveOutcome {
    pub assignments: Vec<PersonAssignment>,
    pub reused_known: usize,
    pub linked_by_email: usize,
    pub linked_by_employee_id: usize,
    pub linked_to_seeded_admin: usize,
    pub minted: usize,
    pub skipped_closed: usize,
    pub skipped_no_email: usize,
    pub skipped_no_source_id: usize,
    pub known_binding_conflicts: usize,
    pub operator_settled_groups: usize,
    pub skipped_contested_email: usize,
    pub skipped_excluded: usize,
    pub minted_from_roster: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NormalizedEmail(String);

impl NormalizedEmail {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[must_use]
pub fn casefold_email(email: &str) -> NormalizedEmail {
    NormalizedEmail(email.to_lowercase())
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AddressClaim {
    Person(Uuid),
    Contested(Vec<Uuid>),
}

impl AddressClaim {
    fn of(persons: BTreeSet<Uuid>) -> Option<Self> {
        let persons: Vec<Uuid> = persons.into_iter().collect();
        match persons.as_slice() {
            [] => None,
            [person] => Some(Self::Person(*person)),
            _ => Some(Self::Contested(persons)),
        }
    }

    fn persons(&self) -> &[Uuid] {
        match self {
            Self::Person(person) => std::slice::from_ref(person),
            Self::Contested(persons) => persons,
        }
    }
}

#[must_use]
pub(crate) fn carried_claim<'a>(
    addresses: impl IntoIterator<Item = &'a NormalizedEmail>,
    claims: &HashMap<NormalizedEmail, AddressClaim>,
) -> Option<AddressClaim> {
    let persons = addresses
        .into_iter()
        .filter_map(|address| claims.get(address))
        .flat_map(AddressClaim::persons)
        .copied()
        .collect();
    AddressClaim::of(persons)
}

#[must_use]
pub(crate) fn group_claim<'a>(
    members: impl IntoIterator<Item = &'a [NormalizedEmail]>,
    claims: &HashMap<NormalizedEmail, AddressClaim>,
) -> Option<AddressClaim> {
    let mut persons = BTreeSet::new();
    let mut a_member_names_nobody = false;
    for addresses in members {
        match carried_claim(addresses, claims) {
            Some(claim) => persons.extend(claim.persons()),
            None if addresses.is_empty() => {}
            None => a_member_names_nobody = true,
        }
    }

    if a_member_names_nobody && !persons.is_empty() {
        return Some(AddressClaim::Contested(persons.into_iter().collect()));
    }
    AddressClaim::of(persons)
}

/// An unbound account of a seeded admin carries its addresses for the person
/// that the persons seed links it to.
#[must_use]
pub(crate) fn address_claims<'a>(
    accounts: impl IntoIterator<Item = (&'a SourceAccountKey, &'a [NormalizedEmail])>,
    known: &HashMap<SourceAccountKey, KnownBinding>,
) -> HashMap<NormalizedEmail, AddressClaim> {
    let mut carriers: HashMap<&NormalizedEmail, BTreeSet<Uuid>> = HashMap::new();
    for (account, emails) in accounts {
        let person = match known.get(account) {
            Some(binding) => Some(binding.person_id),
            None => seeded_admin_person(account, known),
        };
        let Some(person) = person.filter(|person| *person != EXCLUDED_PERSON) else {
            continue;
        };
        for email in emails {
            carriers.entry(email).or_default().insert(person);
        }
    }

    carriers
        .into_iter()
        .filter_map(|(email, persons)| Some((email.clone(), AddressClaim::of(persons)?)))
        .collect()
}

pub(crate) fn journal_email_claims(
    rows: impl IntoIterator<Item = (String, Uuid)>,
) -> HashMap<NormalizedEmail, AddressClaim> {
    let mut carriers: HashMap<NormalizedEmail, BTreeSet<Uuid>> = HashMap::new();
    for (email, person) in rows {
        if person == EXCLUDED_PERSON {
            continue;
        }
        let email = casefold_email(email.trim());
        if email.as_str().is_empty() {
            continue;
        }
        carriers.entry(email).or_default().insert(person);
    }
    carriers
        .into_iter()
        .map(|(email, persons)| {
            let persons: Vec<Uuid> = persons.into_iter().collect();
            let claim = match persons.as_slice() {
                [person] => AddressClaim::Person(*person),
                _ => AddressClaim::Contested(persons),
            };
            (email, claim)
        })
        .collect()
}

pub(crate) fn merge_journal_claims(
    mut claims: HashMap<NormalizedEmail, AddressClaim>,
    journal: HashMap<NormalizedEmail, AddressClaim>,
) -> HashMap<NormalizedEmail, AddressClaim> {
    for (email, claim) in journal {
        claims.entry(email).or_insert(claim);
    }
    claims
}

#[must_use]
pub(crate) fn group_key(current: Option<&str>) -> Option<NormalizedEmail> {
    current
        .map(casefold_email)
        .filter(|e| !e.as_str().trim().is_empty())
}

#[must_use]
pub fn group_by_email(profiles: Vec<SeedProfile>) -> Vec<ProfileGroup> {
    let mut by_email: HashMap<NormalizedEmail, Vec<SeedProfile>> = HashMap::new();
    let mut singletons: Vec<ProfileGroup> = Vec::new();

    for profile in profiles {
        match group_key(profile.latest_email.as_deref()) {
            Some(email) => by_email.entry(email).or_default().push(profile),
            None => singletons.push(ProfileGroup {
                profiles: vec![profile],
            }),
        }
    }

    let mut groups: Vec<ProfileGroup> = by_email
        .into_values()
        .map(|profiles| ProfileGroup { profiles })
        .collect();
    groups.extend(singletons);
    groups
}

#[must_use]
pub fn resolve_assignments(
    groups: Vec<ProfileGroup>,
    known: &HashMap<SourceAccountKey, KnownBinding>,
    claims: &HashMap<NormalizedEmail, AddressClaim>,
    mut employee_ids: RosterEmployeeIds,
    roster: Option<&RosterSource>,
    mut mint: impl FnMut() -> Uuid,
) -> ResolveOutcome {
    let mut out = ResolveOutcome::default();

    for group in roster_groups_first(groups, roster) {
        let assigned_before = out.assignments.len();
        resolve_group(
            group,
            known,
            claims,
            &employee_ids,
            roster,
            &mut mint,
            &mut out,
        );
        if let Some(roster) = roster {
            employee_ids.learn(&out.assignments[assigned_before..], roster);
        }
    }

    out
}

/// The evidence that names an existing person for an unbound group.
#[derive(Debug, Clone, Copy)]
enum Claim {
    Address(Uuid),
    EmployeeId(Uuid),
}

impl Claim {
    fn person(self) -> Uuid {
        match self {
            Self::Address(person) | Self::EmployeeId(person) => person,
        }
    }
}

fn roster_groups_first(
    groups: Vec<ProfileGroup>,
    roster: Option<&RosterSource>,
) -> Vec<ProfileGroup> {
    let Some(roster) = roster else {
        return groups;
    };

    let (mut first, rest): (Vec<_>, Vec<_>) = groups
        .into_iter()
        .partition(|group| holds_a_roster_account(&group.profiles, roster));
    first.extend(rest);
    first
}

fn holds_a_roster_account(profiles: &[SeedProfile], roster: &RosterSource) -> bool {
    profiles
        .iter()
        .any(|profile| roster.speaks_for(&profile.account.source_type))
}

/// The person that the group's roster employee ID names. A roster group states
/// its own IDs, so it claims nothing through them.
fn employee_id_claim(
    profiles: &[SeedProfile],
    employee_ids: &RosterEmployeeIds,
    roster: Option<&RosterSource>,
) -> Option<Uuid> {
    let roster = roster?;
    if holds_a_roster_account(profiles, roster) {
        return None;
    }
    employee_ids.claim(profiles)
}

fn link_by_own_employee_ids(
    profiles: Vec<SeedProfile>,
    employee_ids: &RosterEmployeeIds,
    roster: Option<&RosterSource>,
    out: &mut ResolveOutcome,
) -> Vec<SeedProfile> {
    let mut rest = Vec::new();
    for profile in profiles {
        let own = employee_id_claim(std::slice::from_ref(&profile), employee_ids, roster);
        let Some(person_id) = own else {
            rest.push(profile);
            continue;
        };

        out.linked_by_employee_id += 1;
        out.assignments.push(PersonAssignment {
            person_id,
            kind: AssignmentKind::LinkedByEmployeeId,
            profiles: vec![profile],
        });
    }
    rest
}

fn link_to_seeded_admins(
    unbound: Vec<SeedProfile>,
    known: &HashMap<SourceAccountKey, KnownBinding>,
    out: &mut ResolveOutcome,
) -> Vec<SeedProfile> {
    let mut rest = Vec::new();
    for profile in unbound {
        let Some(person_id) = seeded_admin_person(&profile.account, known) else {
            rest.push(profile);
            continue;
        };

        out.linked_to_seeded_admin += 1;
        out.assignments.push(PersonAssignment {
            person_id,
            kind: AssignmentKind::LinkedToSeededAdmin,
            profiles: vec![profile],
        });
    }
    rest
}

fn resolve_group(
    group: ProfileGroup,
    known: &HashMap<SourceAccountKey, KnownBinding>,
    claims: &HashMap<NormalizedEmail, AddressClaim>,
    employee_ids: &RosterEmployeeIds,
    roster: Option<&RosterSource>,
    mint: &mut impl FnMut() -> Uuid,
    out: &mut ResolveOutcome,
) {
    let (excluded, remaining): (Vec<_>, Vec<_>) = group.profiles.into_iter().partition(|p| {
        known
            .get(&p.account)
            .is_some_and(|b| b.person_id == EXCLUDED_PERSON)
    });
    out.skipped_excluded += excluded.len();

    let (bound, unbound): (Vec<_>, Vec<_>) = remaining
        .into_iter()
        .partition(|p| known.contains_key(&p.account));
    keep_own_persons(bound, known, out);
    let unbound = link_to_seeded_admins(unbound, known, out);
    if unbound.is_empty() {
        return;
    }

    let claim = match group_claim(unbound.iter().map(|p| p.emails.as_slice()), claims) {
        Some(AddressClaim::Contested(_)) => {
            resolve_contested(unbound, employee_ids, roster, out);
            return;
        }
        Some(AddressClaim::Person(person)) => Some(Claim::Address(person)),
        None => employee_id_claim(&unbound, employee_ids, roster).map(Claim::EmployeeId),
    };
    let group = ProfileGroup { profiles: unbound };

    if let Some(claim) = claim {
        let kind = match claim {
            Claim::Address(_) => {
                out.linked_by_email += group.profiles.len();
                AssignmentKind::LinkedByEmail
            }

            Claim::EmployeeId(_) => {
                out.linked_by_employee_id += group.profiles.len();
                AssignmentKind::LinkedByEmployeeId
            }
        };
        out.assignments.push(PersonAssignment {
            person_id: claim.person(),
            kind,
            profiles: group.profiles,
        });
        return;
    }

    if group.profiles.iter().all(|p| p.emails.is_empty()) {
        record_addressless_group(group, roster, mint, out);
        return;
    }

    if !group.profiles.iter().any(|p| !p.is_closed) {
        out.skipped_closed += group.profiles.len();
        return;
    }

    if !group.profiles.iter().any(states_a_bindable_id) {
        out.skipped_no_source_id += group.profiles.len();
        return;
    }

    out.minted += group.profiles.len();
    let person_id = mint();
    out.assignments.push(PersonAssignment {
        person_id,
        kind: AssignmentKind::Minted,
        profiles: group.profiles,
    });
}

fn resolve_contested(
    unbound: Vec<SeedProfile>,
    employee_ids: &RosterEmployeeIds,
    roster: Option<&RosterSource>,
    out: &mut ResolveOutcome,
) {
    let rest = link_by_own_employee_ids(unbound, employee_ids, roster, out);
    if rest.iter().all(|p| p.is_closed) {
        out.skipped_closed += rest.len();
    } else {
        out.skipped_contested_email += rest.len();
    }
}

pub const AUTO_SEED_LINK_REASON: &str = "auto-seed-link";

/// Reason stamped on observations linked by a roster employee ID.
pub const EMPLOYEE_ID_LINK_REASON: &str = "auto-seed-employee-id-link";

fn reason_for(assignment: &PersonAssignment, kept: Option<&KnownBinding>) -> &'static str {
    let carried = kept
        .filter(|binding| binding.is_unconfirmed_mint())
        .and_then(|binding| binding.provenance.reason_code());
    if let Some(reason) = carried {
        return reason;
    }

    match assignment.kind {
        AssignmentKind::LinkedByEmail => AUTO_SEED_LINK_REASON,
        AssignmentKind::LinkedByEmployeeId => EMPLOYEE_ID_LINK_REASON,
        AssignmentKind::LinkedToSeededAdmin => TENANT_ADMIN_SEED_LINK_REASON,
        AssignmentKind::MintedFromRoster => ROSTER_MINT_REASON,
        AssignmentKind::ReusedKnown | AssignmentKind::Minted => "",
    }
}

fn keep_own_persons(
    bound: Vec<SeedProfile>,
    known: &HashMap<SourceAccountKey, KnownBinding>,
    out: &mut ResolveOutcome,
) {
    let accounts = bound.len();
    let mut operator_authored = false;
    let mut by_person: HashMap<Uuid, Vec<SeedProfile>> = HashMap::new();
    for profile in bound {
        let binding = known[&profile.account];
        operator_authored |= binding.is_operator_authored();
        by_person
            .entry(binding.person_id)
            .or_default()
            .push(profile);
    }

    if by_person.len() > 1 {
        if operator_authored {
            out.operator_settled_groups += 1;
        } else {
            out.known_binding_conflicts += 1;
            tracing::warn!(
                accounts,
                "persons-seed: group accounts bound to multiple persons with no \
                 operator decision; keeping each binding, surfacing for review"
            );
        }
    }

    for (person_id, profiles) in by_person {
        out.reused_known += profiles.len();
        out.assignments.push(PersonAssignment {
            person_id,
            kind: AssignmentKind::ReusedKnown,
            profiles,
        });
    }
}

fn record_addressless_group(
    group: ProfileGroup,
    roster: Option<&RosterSource>,
    mint: &mut impl FnMut() -> Uuid,
    out: &mut ResolveOutcome,
) {
    let vouched_for = group.profiles.iter().all(|profile| {
        states_a_bindable_id(profile)
            && profile.roster_membership.is_some()
            && roster.is_some_and(|roster| roster.speaks_for(&profile.account.source_type))
    });
    if !vouched_for {
        out.skipped_no_email += group.profiles.len();
        return;
    }

    if !group.profiles.iter().any(|profile| {
        !profile.is_closed
            && profile
                .roster_membership
                .is_some_and(|membership| membership.active)
    }) {
        out.skipped_closed += group.profiles.len();
        return;
    }

    out.minted_from_roster += group.profiles.len();
    out.assignments.push(PersonAssignment {
        person_id: mint(),
        kind: AssignmentKind::MintedFromRoster,
        profiles: group.profiles,
    });
}

fn states_a_bindable_id(profile: &SeedProfile) -> bool {
    profile.observations.iter().any(|o| {
        o.value_type == BINDING_VALUE_TYPE && route_value(BINDING_VALUE_TYPE, &o.value).0.is_some()
    })
}

#[must_use]
pub fn route_value(
    value_type: &str,
    value: &str,
) -> (Option<String>, Option<String>, Option<String>) {
    const MAX_VALUE_FULL_TEXT_LEN: usize = 512;
    const VALUE_ID_TYPES: [&str; 7] = [
        "id",
        "email",
        "username",
        "employee_id",
        "parent_email",
        "parent_id",
        "parent_person_id",
    ];
    const VALUE_FULL_TEXT_TYPES: [&str; 7] = [
        "display_name",
        "first_name",
        "last_name",
        "department",
        "division",
        "job_title",
        "status",
    ];

    let classified_type = value_type.strip_prefix("person_").unwrap_or(value_type);
    let len = value.chars().count();
    if VALUE_ID_TYPES.contains(&classified_type) {
        if len > MAX_VALUE_ID_CHARS {
            return (None, None, None);
        }
        return (Some(value.to_owned()), None, None);
    }
    if VALUE_FULL_TEXT_TYPES.contains(&classified_type) {
        if len > MAX_VALUE_FULL_TEXT_LEN {
            return (None, None, None);
        }
        return (None, Some(value.to_owned()), None);
    }
    (None, None, Some(value.to_owned()))
}

#[must_use]
pub fn build_profiles(rows: Vec<IdentityInputRow>) -> Vec<SeedProfile> {
    struct Acc {
        latest_email: Option<String>,
        deleted_email: Option<String>,
        emails: Vec<NormalizedEmail>,
        latest_event_is_delete: bool,
        id_is_closed: Option<bool>,
        roster_membership: Option<RosterMembership>,
        saw_any: bool,
        seen_value_types: HashSet<String>,
        upserts: Vec<IdentityInputRow>,
    }

    let mut by_account: HashMap<SourceAccountKey, Acc> = HashMap::new();
    for row in rows {
        let key = SourceAccountKey {
            source_type: row.source_type.clone(),
            source_id: row.source_id,
            account_id: row.source_account_id.clone(),
        };
        let acc = by_account.entry(key).or_insert_with(|| Acc {
            latest_email: None,
            deleted_email: None,
            emails: Vec::new(),
            latest_event_is_delete: false,
            id_is_closed: None,
            roster_membership: None,
            saw_any: false,
            seen_value_types: HashSet::new(),
            upserts: Vec::new(),
        });
        if !acc.saw_any {
            acc.latest_event_is_delete = row.is_delete;
            acc.saw_any = true;
        }
        if let Some(email) = carried_email(&row)
            && !acc.emails.contains(&email)
        {
            acc.emails.push(email);
        }
        if row.value_type == "email" {
            let slot = if row.is_delete {
                &mut acc.deleted_email
            } else {
                &mut acc.latest_email
            };
            slot.get_or_insert_with(|| row.value.clone());
        }
        if !acc.seen_value_types.insert(row.value_type.clone()) {
            continue;
        }
        if row.value_type == BINDING_VALUE_TYPE {
            acc.id_is_closed = Some(row.is_delete);
        }
        if row.value_type == "roster_membership" && acc.roster_membership.is_none() {
            acc.roster_membership = Some(RosterMembership {
                active: !row.is_delete && row.value == "active",
                observed_at: row.synced_at,
            });
        }
        if !row.is_delete {
            acc.upserts.push(row);
        }
    }

    by_account
        .into_iter()
        .map(|(account, acc)| {
            let is_closed = acc.id_is_closed.unwrap_or(acc.latest_event_is_delete);
            // INVARIANT: an open account's address is the one the review queue's fold reads.
            // Only a closed account, which the queue never shows, keeps a deleted address.
            let current = if is_closed {
                acc.latest_email.or(acc.deleted_email)
            } else {
                acc.latest_email
            };
            SeedProfile {
                account,
                latest_email: current.filter(|value| !value.trim().is_empty()),
                emails: acc.emails,
                is_closed,
                roster_membership: acc.roster_membership,
                observations: acc.upserts,
            }
        })
        .collect()
}

fn carried_email(row: &IdentityInputRow) -> Option<NormalizedEmail> {
    if row.value_type != "email" || row.is_delete {
        return None;
    }
    carried_address(&row.value)
}

#[must_use]
pub(crate) fn carried_address(value: &str) -> Option<NormalizedEmail> {
    (!value.trim().is_empty()).then(|| casefold_email(value))
}

#[must_use]
pub fn assignments_to_rows(
    assignments: &[PersonAssignment],
    author_person_id: Uuid,
    known: &HashMap<SourceAccountKey, KnownBinding>,
) -> Vec<SeedObservationRow> {
    let mut rows = Vec::new();
    let mut slots = SlotAllocator::new();

    for assignment in assignments {
        for profile in &assignment.profiles {
            let kept = known
                .get(&profile.account)
                .filter(|binding| binding.person_id == assignment.person_id);
            let reason = reason_for(assignment, kept);
            for obs in &profile.observations {
                let (value_id, value_full_text, value) = route_value(&obs.value_type, &obs.value);
                if value_id.is_none() && value_full_text.is_none() && value.is_none() {
                    continue;
                }

                let created_at = slots.claim(
                    assignment.person_id,
                    &obs.source_type,
                    obs.source_id,
                    &obs.value_type,
                    obs.synced_at,
                );
                if kept.is_some() && obs.value_type == BINDING_VALUE_TYPE {
                    continue;
                }

                rows.push(SeedObservationRow {
                    value_type: obs.value_type.clone(),
                    source_type: obs.source_type.clone(),
                    source_id: obs.source_id,
                    value_id,
                    value_full_text,
                    value,
                    person_id: assignment.person_id,
                    author_person_id,
                    reason: Some(reason.to_owned()),
                    created_at,
                });
            }
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;
    use crate::domain::employee_id::EMPLOYEE_ID_VALUE_TYPE;

    fn resolve_without_roster(
        groups: Vec<ProfileGroup>,
        known: &HashMap<SourceAccountKey, KnownBinding>,
        claims: &HashMap<NormalizedEmail, AddressClaim>,
        mint: impl FnMut() -> Uuid,
    ) -> ResolveOutcome {
        resolve_assignments(
            groups,
            known,
            claims,
            RosterEmployeeIds::default(),
            None,
            mint,
        )
    }

    #[test]
    fn a_journal_email_claims_the_person_who_already_holds_it() {
        let person = Uuid::from_u128(7);
        let claims = journal_email_claims([("Ada@Example.com".to_owned(), person)]);
        assert_eq!(
            claims.get(&casefold_email("ada@example.com")),
            Some(&AddressClaim::Person(person))
        );
    }

    #[test]
    fn two_journal_people_on_one_email_are_contested() {
        let claims = journal_email_claims([
            ("ada@example.com".to_owned(), Uuid::from_u128(1)),
            ("Ada@Example.com".to_owned(), Uuid::from_u128(2)),
        ]);
        let Some(AddressClaim::Contested(people)) = claims.get(&casefold_email("ada@example.com"))
        else {
            panic!("two people contest the email");
        };
        assert_eq!(people.len(), 2);
    }

    #[test]
    fn an_excluded_journal_person_claims_nothing() {
        let claims = journal_email_claims([("ada@example.com".to_owned(), EXCLUDED_PERSON)]);
        assert!(claims.is_empty());
    }

    #[test]
    fn a_journal_claim_fills_only_an_email_the_batch_does_not_claim() {
        let held = Uuid::from_u128(4);
        let batch_person = Uuid::from_u128(9);
        let mut batch = HashMap::new();
        batch.insert(
            casefold_email("batch@example.com"),
            AddressClaim::Person(batch_person),
        );
        let journal = journal_email_claims([
            ("batch@example.com".to_owned(), held),
            ("journal@example.com".to_owned(), held),
        ]);
        let merged = merge_journal_claims(batch, journal);
        assert_eq!(
            merged.get(&casefold_email("batch@example.com")),
            Some(&AddressClaim::Person(batch_person))
        );
        assert_eq!(
            merged.get(&casefold_email("journal@example.com")),
            Some(&AddressClaim::Person(held))
        );
    }

    fn claims_of(
        profiles: &[SeedProfile],
        known: &HashMap<SourceAccountKey, KnownBinding>,
    ) -> HashMap<NormalizedEmail, AddressClaim> {
        address_claims(
            profiles.iter().map(|p| (&p.account, p.emails.as_slice())),
            known,
        )
    }

    fn prof(source_type: &str, account_id: &str, email: Option<&str>, closed: bool) -> SeedProfile {
        SeedProfile {
            account: SourceAccountKey {
                source_type: source_type.to_owned(),
                source_id: Uuid::from_u128(1),
                account_id: account_id.to_owned(),
            },
            latest_email: email.map(str::to_owned),
            emails: email.map(casefold_email).into_iter().collect(),
            is_closed: closed,
            roster_membership: None,
            observations: vec![input(
                source_type,
                account_id,
                BINDING_VALUE_TYPE,
                account_id,
                false,
                epoch(),
            )],
        }
    }

    fn claim_only(source_type: &str, account_id: &str, email: &str) -> SeedProfile {
        let mut profile = prof(source_type, account_id, Some(email), false);
        profile.observations = vec![input(
            source_type,
            account_id,
            "email",
            email,
            false,
            epoch(),
        )];
        profile
    }

    fn seed_bound(person: u128) -> KnownBinding {
        KnownBinding {
            person_id: Uuid::from_u128(person),
            author: Author::System,
            provenance: Provenance::Resolved,
        }
    }

    fn operator_bound(person: u128) -> KnownBinding {
        KnownBinding {
            person_id: Uuid::from_u128(person),
            author: Author::Operator(Uuid::from_u128(0xAD_1119)),
            provenance: Provenance::Resolved,
        }
    }

    fn counter() -> impl FnMut() -> Uuid {
        let mut n = 0u128;
        move || {
            n += 1;
            Uuid::from_u128(n)
        }
    }

    #[test]
    fn groups_by_email_case_insensitively_singletons_for_no_email() {
        let groups = group_by_email(vec![
            prof("bamboohr", "1", Some("anna@corp.com"), false),
            prof("slack", "U1", Some("ANNA@corp.com"), false),
            prof("bamboohr", "2", Some("boris@corp.com"), false),
            prof("zoom", "Z1", None, false),
        ]);
        assert_eq!(
            groups.len(),
            3,
            "anna(x2 merged) + boris + no-email singleton"
        );
        let anna = groups
            .iter()
            .find(|g| g.profiles.iter().any(|p| p.account.account_id == "U1"));
        assert!(
            anna.is_some_and(|g| g.profiles.len() == 2),
            "case variants merge into one group"
        );
    }

    #[test]
    fn emails_are_case_folded_but_not_trimmed() {
        let groups = group_by_email(vec![
            prof("bamboohr", "1", Some("anna@corp.com"), false),
            prof("slack", "U1", Some("ANNA@corp.com"), false),
            prof("zoom", "Z1", Some("anna@corp.com "), false),
        ]);
        assert_eq!(
            groups.len(),
            2,
            "case merges into one group; trailing-space stays separate"
        );
    }

    #[test]
    fn mints_new_person_for_active_unknown_group() {
        let groups = group_by_email(vec![prof("bamboohr", "1", Some("anna@corp.com"), false)]);
        let out = resolve_without_roster(groups, &HashMap::new(), &HashMap::new(), counter());
        assert_eq!(out.minted, 1);
        assert_eq!(out.assignments.len(), 1);
        assert_eq!(out.assignments[0].kind, AssignmentKind::Minted);
        assert_eq!(out.assignments[0].person_id, Uuid::from_u128(1));
    }

    #[test]
    fn skips_wholly_closed_and_no_email_groups() {
        let closed = group_by_email(vec![prof("bamboohr", "1", Some("gone@corp.com"), true)]);
        let out = resolve_without_roster(closed, &HashMap::new(), &HashMap::new(), counter());
        assert_eq!(out.skipped_closed, 1);
        assert!(out.assignments.is_empty(), "closed accounts never mint");

        let no_email = group_by_email(vec![prof("zoom", "Z1", None, false)]);
        let out2 = resolve_without_roster(no_email, &HashMap::new(), &HashMap::new(), counter());
        assert_eq!(out2.skipped_no_email, 1);
        assert!(out2.assignments.is_empty());
    }

    #[test]
    fn links_new_account_to_existing_person_by_email() {
        let groups = group_by_email(vec![prof("github", "gh1", Some("Anna@corp.com"), false)]);
        let mut email_map = HashMap::new();
        email_map.insert(
            casefold_email("anna@corp.com"),
            AddressClaim::Person(Uuid::from_u128(7)),
        );
        let out = resolve_without_roster(groups, &HashMap::new(), &email_map, counter());
        assert_eq!(out.linked_by_email, 1);
        assert_eq!(out.assignments[0].kind, AssignmentKind::LinkedByEmail);
        assert_eq!(out.assignments[0].person_id, Uuid::from_u128(7));
    }

    #[test]
    fn divergent_group_keeps_each_accounts_own_binding() {
        let acc_a = prof("slack", "U1", Some("anna@corp.com"), false);
        let acc_b = prof("github", "gh1", Some("anna@corp.com"), false);
        let mut known = HashMap::new();
        known.insert(acc_a.account.clone(), seed_bound(5));
        known.insert(acc_b.account.clone(), seed_bound(6));
        let profiles = vec![acc_a, acc_b];
        let claims = claims_of(&profiles, &known);

        let out = resolve_without_roster(group_by_email(profiles), &known, &claims, counter());

        assert_eq!(out.assignments.len(), 2, "one assignment per binding");
        let mut persons: Vec<Uuid> = out.assignments.iter().map(|a| a.person_id).collect();
        persons.sort();
        assert_eq!(persons, vec![Uuid::from_u128(5), Uuid::from_u128(6)]);
        assert_eq!(out.reused_known, 2);
        assert_eq!(
            out.known_binding_conflicts, 1,
            "all-seed divergence surfaces"
        );
        assert_eq!(out.operator_settled_groups, 0);
    }

    #[test]
    fn operator_authored_divergence_is_settled_not_a_conflict() {
        let acc_a = prof("slack", "U1", Some("team@corp.com"), false);
        let acc_b = prof("github", "gh1", Some("team@corp.com"), false);
        let mut known = HashMap::new();
        known.insert(acc_a.account.clone(), seed_bound(5));
        known.insert(acc_b.account.clone(), operator_bound(6));
        let profiles = vec![acc_a, acc_b];
        let claims = claims_of(&profiles, &known);

        let out = resolve_without_roster(group_by_email(profiles), &known, &claims, counter());

        assert_eq!(out.assignments.len(), 2);
        assert_eq!(
            out.known_binding_conflicts, 0,
            "operator decision settles it"
        );
        assert_eq!(out.operator_settled_groups, 1);
    }

    fn persons_by_account(out: &ResolveOutcome) -> Vec<(&str, Uuid, AssignmentKind)> {
        let mut persons: Vec<(&str, Uuid, AssignmentKind)> = out
            .assignments
            .iter()
            .flat_map(|a| {
                a.profiles
                    .iter()
                    .map(move |p| (p.account.account_id.as_str(), a.person_id, a.kind))
            })
            .collect();
        persons.sort_unstable_by_key(|(account, ..)| *account);
        persons
    }

    #[test]
    fn a_detached_account_leaves_its_address_contested_for_a_new_account() {
        const P: u128 = 0x50;
        const N: u128 = 0x4E;
        let p = Uuid::from_u128(P);
        let n = Uuid::from_u128(N);
        let acc_a = prof("slack", "A", Some("team@example.com"), false);
        let acc_b = prof("github", "B", Some("team@example.com"), false);
        let acc_c = prof("zoom", "C", Some("team@example.com"), false);
        let kept = AssignmentKind::ReusedKnown;
        let linked = AssignmentKind::LinkedByEmail;

        for (case, binding_of_b, expected) in [
            (
                "before the detach",
                seed_bound(P),
                (
                    vec![("A", p, kept), ("B", p, kept), ("C", p, linked)],
                    (2, 1, 0, 0),
                ),
            ),
            (
                "after the detach",
                operator_bound(N),
                (vec![("A", p, kept), ("B", n, kept)], (2, 0, 1, 0)),
            ),
        ] {
            let known = HashMap::from([
                (acc_a.account.clone(), seed_bound(P)),
                (acc_b.account.clone(), binding_of_b),
            ]);
            let profiles = vec![acc_a.clone(), acc_b.clone(), acc_c.clone()];
            let claims = claims_of(&profiles, &known);

            let out = resolve_without_roster(group_by_email(profiles), &known, &claims, counter());

            let counts = (
                out.reused_known,
                out.linked_by_email,
                out.skipped_contested_email,
                out.known_binding_conflicts,
            );
            assert_eq!(
                (persons_by_account(&out), counts),
                expected,
                "(persons, (reused, linked by email, skipped as contested, conflicts)) {case}"
            );
        }
    }

    #[test]
    fn a_closed_newcomer_beside_divergent_bindings_counts_as_closed() {
        let acc_a = prof("slack", "U1", Some("team@example.com"), false);
        let acc_b = prof("github", "gh1", Some("team@example.com"), false);
        let gone = prof("zoom", "Z9", Some("team@example.com"), true);
        let mut known = HashMap::new();
        known.insert(acc_a.account.clone(), seed_bound(5));
        known.insert(acc_b.account.clone(), seed_bound(6));
        let profiles = vec![acc_a, acc_b, gone];
        let claims = claims_of(&profiles, &known);

        let out = resolve_without_roster(group_by_email(profiles), &known, &claims, counter());

        assert_eq!(
            (out.skipped_closed, out.skipped_contested_email),
            (1, 0),
            "a closed account never reaches the review queue, so it is not contested work"
        );
        assert_eq!(out.reused_known, 2, "bound accounts keep their persons");
    }

    fn excluded_bound() -> KnownBinding {
        KnownBinding {
            person_id: EXCLUDED_PERSON,
            author: Author::Operator(Uuid::from_u128(0xAD_1119)),
            provenance: Provenance::Resolved,
        }
    }

    #[test]
    fn excluded_accounts_are_skipped_and_their_email_links_nobody() {
        let bot = prof("github", "gh-bot", Some("ci@corp.com"), false);
        let newcomer = prof("jira", "jr-1", Some("ci@corp.com"), false);
        let mut known = HashMap::new();
        known.insert(bot.account.clone(), excluded_bound());

        let out = resolve_without_roster(
            group_by_email(vec![bot, newcomer]),
            &known,
            &HashMap::new(),
            counter(),
        );

        assert_eq!(out.skipped_excluded, 1, "the bot contributes nothing");
        assert_eq!(out.minted, 1, "the newcomer is a fresh person");
        assert_eq!(out.assignments.len(), 1);
        assert_ne!(out.assignments[0].person_id, EXCLUDED_PERSON);
        assert_eq!(out.assignments[0].profiles[0].account.account_id, "jr-1");
    }

    #[test]
    fn an_exclusion_does_not_settle_someone_elses_divergence() {
        let acc_a = prof("slack", "U1", Some("team@corp.com"), false);
        let acc_b = prof("github", "gh1", Some("team@corp.com"), false);
        let bot = prof("zoom", "Z9", Some("team@corp.com"), false);
        let mut known = HashMap::new();
        known.insert(acc_a.account.clone(), seed_bound(5));
        known.insert(acc_b.account.clone(), seed_bound(6));
        known.insert(bot.account.clone(), excluded_bound());
        let profiles = vec![acc_a, acc_b, bot];
        let claims = claims_of(&profiles, &known);

        let out = resolve_without_roster(group_by_email(profiles), &known, &claims, counter());

        assert_eq!(out.known_binding_conflicts, 1, "the split still surfaces");
        assert_eq!(out.operator_settled_groups, 0);
        assert_eq!(out.skipped_excluded, 1);
    }

    #[test]
    fn an_excluded_account_carrying_an_address_links_nobody_to_it() {
        let bot = prof("github", "gh-bot", Some("ci@corp.com"), false);
        let newcomer = prof("jira", "jr-1", Some("ci@corp.com"), false);
        let mut known = HashMap::new();
        known.insert(bot.account.clone(), excluded_bound());
        let claims = address_claims([(&bot.account, bot.emails.as_slice())], &known);

        let out =
            resolve_without_roster(group_by_email(vec![newcomer]), &known, &claims, counter());

        assert_eq!(out.linked_by_email, 0, "the sentinel links nobody");
        assert_eq!(out.minted, 1);
        assert_ne!(out.assignments[0].person_id, EXCLUDED_PERSON);
    }

    #[test]
    fn an_address_names_a_person_only_when_its_bound_carriers_share_one_person()
    -> anyhow::Result<()> {
        const ADDRESS: &str = "sam@example.com";
        const SHOUTED: &str = "SAM@Example.COM";
        let older: DateTime = "2026-01-01T00:00:00".parse()?;
        let newer: DateTime = "2026-02-01T00:00:00".parse()?;
        let person = |id: u128| Some(AddressClaim::Person(Uuid::from_u128(id)));
        let contested = |ids: &[u128]| {
            Some(AddressClaim::Contested(
                ids.iter().copied().map(Uuid::from_u128).collect(),
            ))
        };

        let open = |binding| (ADDRESS, false, Some(binding));
        let cases = [
            (
                "one automatic binding",
                vec![open(seed_bound(5))],
                person(5),
            ),
            (
                "one person on accounts of every author and provenance",
                vec![
                    open(seed_bound(5)),
                    open(operator_bound(5)),
                    open(roster_bound(5)),
                    open(login_bound(5)),
                ],
                person(5),
            ),
            (
                "an operator decision beside an automatic binding of another person",
                vec![open(seed_bound(5)), open(operator_bound(6))],
                contested(&[5, 6]),
            ),
            (
                "a roster mint beside an automatic binding of another person",
                vec![open(roster_bound(6)), open(seed_bound(5))],
                contested(&[5, 6]),
            ),
            (
                "two operator decisions on different persons",
                vec![open(operator_bound(5)), open(operator_bound(6))],
                contested(&[5, 6]),
            ),
            (
                "an address differing only in case",
                vec![(SHOUTED, false, Some(seed_bound(5))), open(seed_bound(6))],
                contested(&[5, 6]),
            ),
            (
                "an exclusion beside an automatic binding",
                vec![open(excluded_bound()), open(seed_bound(5))],
                person(5),
            ),
            ("an excluded account", vec![open(excluded_bound())], None),
            ("an unbound account", vec![(ADDRESS, false, None)], None),
            (
                "a closed account",
                vec![(ADDRESS, true, Some(seed_bound(5)))],
                person(5),
            ),
            (
                "contested persons in sorted order",
                vec![
                    open(seed_bound(9)),
                    open(seed_bound(3)),
                    open(seed_bound(6)),
                ],
                contested(&[3, 6, 9]),
            ),
        ];

        for (case, accounts, expected) in cases {
            let mut known = HashMap::new();
            let mut profiles = Vec::new();
            for (n, (address, is_closed, binding)) in accounts.into_iter().enumerate() {
                let id = format!("U{n}");
                let mut rows = Vec::new();
                if is_closed {
                    rows.push(input("slack", &id, BINDING_VALUE_TYPE, &id, true, newer));
                }
                rows.push(input("slack", &id, "email", address, false, older));
                let profile = build_profiles(rows).remove(0);
                assert_eq!(profile.is_closed, is_closed, "closure is off for: {case}");

                if let Some(binding) = binding {
                    known.insert(profile.account.clone(), binding);
                }
                profiles.push(profile);
            }

            let claims = claims_of(&profiles, &known);

            assert_eq!(
                claims.get(&casefold_email(ADDRESS)),
                expected.as_ref(),
                "wrong claim for: {case}"
            );
        }
        Ok(())
    }

    fn input(
        source_type: &str,
        account_id: &str,
        value_type: &str,
        value: &str,
        is_delete: bool,
        synced_at: DateTime,
    ) -> IdentityInputRow {
        IdentityInputRow {
            source_type: source_type.to_owned(),
            source_id: Uuid::from_u128(1),
            source_account_id: account_id.to_owned(),
            value_type: value_type.to_owned(),
            value: value.to_owned(),
            synced_at,
            is_delete,
        }
    }

    #[test]
    fn same_source_accounts_on_one_person_get_distinct_timestamps() -> anyhow::Result<()> {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let mut a = prof("bamboohr", "1", Some("anna@corp.com"), false);
        let mut b = prof("bamboohr", "2", Some("anna@corp.com"), false);
        a.observations = vec![input("bamboohr", "1", "id", "1", false, t)];
        b.observations = vec![input("bamboohr", "2", "id", "2", false, t)];

        let rows = assignments_to_rows(
            &[PersonAssignment {
                person_id: Uuid::from_u128(7),
                kind: AssignmentKind::Minted,
                profiles: vec![a, b],
            }],
            Uuid::nil(),
            &HashMap::new(),
        );

        assert_eq!(rows.len(), 2);
        assert_ne!(
            rows[0].created_at, rows[1].created_at,
            "colliding natural keys must be nudged apart"
        );
        assert_eq!(rows[0].created_at, t, "the first row keeps its own instant");
        assert_eq!(rows[1].created_at, t + TimeDelta::microseconds(1));
        Ok(())
    }

    #[test]
    fn a_kept_account_still_reserves_the_instant_it_observes_in_this_run() -> anyhow::Result<()> {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let mut kept = prof("bamboohr", "1", Some("anna@example.com"), false);
        let mut joining = prof("bamboohr", "2", Some("anna@example.com"), false);
        kept.observations = vec![input("bamboohr", "1", "id", "1", false, t)];
        joining.observations = vec![input("bamboohr", "2", "id", "2", false, t)];
        let known = HashMap::from([(kept.account.clone(), seed_bound(7))]);
        let profiles = vec![kept, joining];
        let claims = claims_of(&profiles, &known);

        let out = resolve_without_roster(group_by_email(profiles), &known, &claims, counter());
        let rows = assignments_to_rows(&out.assignments, Uuid::nil(), &known);

        let written: Vec<(Option<&str>, DateTime)> = rows
            .iter()
            .map(|row| (row.value_id.as_deref(), row.created_at))
            .collect();
        assert_eq!(
            written,
            vec![(Some("2"), t + TimeDelta::microseconds(1))],
            "the kept account reserves the first instant though the seed writes no id row for it"
        );
        Ok(())
    }

    #[test]
    fn distinct_value_types_at_one_instant_keep_their_timestamp() -> anyhow::Result<()> {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let mut p = prof("bamboohr", "1", Some("anna@corp.com"), false);
        p.observations = vec![
            input("bamboohr", "1", "id", "1", false, t),
            input("bamboohr", "1", "email", "anna@corp.com", false, t),
        ];

        let rows = assignments_to_rows(
            &[PersonAssignment {
                person_id: Uuid::from_u128(7),
                kind: AssignmentKind::Minted,
                profiles: vec![p],
            }],
            Uuid::nil(),
            &HashMap::new(),
        );

        assert!(
            rows.iter().all(|r| r.created_at == t),
            "distinct value_types do not collide"
        );
        Ok(())
    }

    #[test]
    fn route_value_by_type_and_drops_oversized() {
        assert_eq!(
            route_value("email", "a@b.com"),
            (Some("a@b.com".to_owned()), None, None)
        );
        assert_eq!(
            route_value("display_name", "Ann Smith"),
            (None, Some("Ann Smith".to_owned()), None)
        );
        assert_eq!(
            route_value("person_department", "Engineering"),
            (None, Some("Engineering".to_owned()), None)
        );
        assert_eq!(
            route_value("custom", "whatever"),
            (None, None, Some("whatever".to_owned()))
        );
        let huge = "x".repeat(321);
        assert_eq!(
            route_value("email", &huge),
            (None, None, None),
            "over 320 chars → dropped, not truncated"
        );
    }

    #[test]
    fn build_profiles_folds_latest_first() -> anyhow::Result<()> {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let profiles = build_profiles(vec![
            input("bamboohr", "5001", "email", "new@corp.com", false, t),
            input("bamboohr", "5001", "email", "old@corp.com", false, t),
            input("bamboohr", "5001", "status", "Active", false, t),
            input("bamboohr", "5001", "username", "tomb", true, t),
        ]);
        assert_eq!(profiles.len(), 1);
        let p = &profiles[0];
        assert_eq!(p.latest_email.as_deref(), Some("new@corp.com"));
        assert!(!p.is_closed);
        assert_eq!(
            p.observations.len(),
            2,
            "only the latest current value per type is persisted"
        );
        Ok(())
    }

    #[test]
    fn an_open_account_takes_the_address_the_queue_fold_reads() -> anyhow::Result<()> {
        let newer: DateTime = "2026-02-01T00:00:00".parse()?;
        let older: DateTime = "2026-01-01T00:00:00".parse()?;
        let cases = [
            (
                "a delete row beside an upsert in one sync",
                vec![
                    input("slack", "U1", "email", "a.old@example.com", true, newer),
                    input("slack", "U1", "email", "b.new@example.com", false, newer),
                ],
                Some("b.new@example.com"),
            ),
            (
                "only a deleted address",
                vec![input(
                    "slack",
                    "U1",
                    "email",
                    "gone@example.com",
                    true,
                    newer,
                )],
                None,
            ),
            (
                "a blank newest address",
                vec![
                    input("slack", "U1", "email", "  ", false, newer),
                    input("slack", "U1", "email", "ann@example.com", false, older),
                ],
                None,
            ),
        ];

        for (case, mut rows, expected) in cases {
            rows.push(input("slack", "U1", BINDING_VALUE_TYPE, "U1", false, older));
            let profiles = build_profiles(rows);
            assert!(!profiles[0].is_closed, "the account is open: {case}");
            assert_eq!(
                profiles[0].latest_email.as_deref(),
                expected,
                "wrong address for: {case}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_profile_carries_each_address_its_account_stated_once_casefolded() -> anyhow::Result<()> {
        let newer: DateTime = "2026-02-01T00:00:00".parse()?;
        let older: DateTime = "2026-01-01T00:00:00".parse()?;
        let profiles = build_profiles(vec![
            input("directory", "U1", "email", "Ann@Example.com", false, newer),
            input("directory", "U1", "email", "gone@example.com", true, newer),
            input("directory", "U1", "email", "", false, newer),
            input("directory", "U1", "email", "  ", false, newer),
            input(
                "directory",
                "U1",
                "username",
                "ann.handle@example.com",
                false,
                newer,
            ),
            input("directory", "U1", "email", "ann@example.com", false, older),
            input(
                "directory",
                "U1",
                "email",
                "ann.old@example.com",
                false,
                older,
            ),
        ]);

        assert_eq!(
            profiles[0].emails,
            vec![
                casefold_email("ann@example.com"),
                casefold_email("ann.old@example.com"),
            ]
        );
        Ok(())
    }

    #[test]
    fn build_profiles_marks_closed_when_latest_is_tombstone() -> anyhow::Result<()> {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let profiles = build_profiles(vec![input("slack", "U1", "email", "x@y.com", true, t)]);
        assert!(profiles[0].is_closed, "latest observation is a tombstone");
        assert!(
            profiles[0].observations.is_empty(),
            "tombstone not persisted"
        );
        assert_eq!(profiles[0].latest_email.as_deref(), Some("x@y.com"));
        Ok(())
    }

    #[test]
    fn build_profiles_applies_tombstones_per_value_type() -> anyhow::Result<()> {
        let older: DateTime = "2026-01-01T00:00:00".parse()?;
        let newer: DateTime = "2026-02-01T00:00:00".parse()?;
        let profiles = build_profiles(vec![
            input("directory", "U1", "person_display_name", "", true, newer),
            input("directory", "U1", "id", "U1", false, newer),
            input(
                "directory",
                "U1",
                "person_display_name",
                "Old Name",
                false,
                older,
            ),
        ]);

        assert!(!profiles[0].is_closed);
        assert!(
            profiles[0]
                .observations
                .iter()
                .all(|row| row.value_type != "person_display_name")
        );
        Ok(())
    }

    #[test]
    fn build_profiles_keeps_the_latest_roster_membership_state() -> anyhow::Result<()> {
        let older: DateTime = "2026-01-01T00:00:00".parse()?;
        let newer: DateTime = "2026-02-01T00:00:00".parse()?;
        let profiles = build_profiles(vec![
            input("directory", "U1", "roster_membership", "", true, newer),
            input(
                "directory",
                "U1",
                "roster_membership",
                "active",
                false,
                older,
            ),
        ]);

        assert_eq!(
            profiles[0].roster_membership,
            Some(RosterMembership {
                active: false,
                observed_at: newer,
            })
        );
        Ok(())
    }

    #[test]
    fn assignments_to_rows_stamps_person_routes_and_reason() -> anyhow::Result<()> {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let profile = SeedProfile {
            account: SourceAccountKey {
                source_type: "bamboohr".to_owned(),
                source_id: Uuid::from_u128(1),
                account_id: "5001".to_owned(),
            },
            latest_email: Some("a@b.com".to_owned()),
            emails: vec![casefold_email("a@b.com")],
            is_closed: false,
            roster_membership: None,
            observations: vec![
                input("bamboohr", "5001", "email", "a@b.com", false, t),
                input("bamboohr", "5001", "display_name", "Ann Smith", false, t),
                input("bamboohr", "5001", "email", &"x".repeat(321), false, t),
            ],
        };
        let minted = PersonAssignment {
            person_id: Uuid::from_u128(10),
            kind: AssignmentKind::Minted,
            profiles: vec![profile.clone()],
        };
        let linked = PersonAssignment {
            person_id: Uuid::from_u128(20),
            kind: AssignmentKind::LinkedByEmail,
            profiles: vec![profile],
        };

        let rows = assignments_to_rows(&[minted, linked], Uuid::from_u128(99), &HashMap::new());
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().any(|r| r.value_type == "email"
            && r.value_id.as_deref() == Some("a@b.com")
            && r.value_full_text.is_none()));
        assert!(
            rows.iter().any(|r| r.value_type == "display_name"
                && r.value_full_text.as_deref() == Some("Ann Smith"))
        );
        assert!(
            rows.iter()
                .filter(|r| r.person_id == Uuid::from_u128(10))
                .all(|r| r.reason.as_deref() == Some("")
                    && r.author_person_id == Uuid::from_u128(99))
        );
        assert!(
            rows.iter()
                .filter(|r| r.person_id == Uuid::from_u128(20))
                .all(|r| r.reason.as_deref() == Some("auto-seed-link"))
        );
        Ok(())
    }

    #[test]
    fn pure_pipeline_build_group_resolve_rows() -> anyhow::Result<()> {
        let t: DateTime = "2026-01-01T00:00:00".parse()?;
        let profiles = build_profiles(vec![
            input("bamboohr", "5001", "id", "5001", false, t),
            input("bamboohr", "5001", "email", "anna@corp.com", false, t),
            input("bamboohr", "5001", "display_name", "Anna P", false, t),
            input("slack", "U777", "id", "U777", false, t),
            input("slack", "U777", "email", "anna@corp.com", false, t),
        ]);
        let out = resolve_without_roster(
            group_by_email(profiles),
            &HashMap::new(),
            &HashMap::new(),
            counter(),
        );
        assert_eq!(out.assignments.len(), 1, "one person for the email group");
        assert_eq!(out.minted, 2, "both accounts counted");

        let person = out.assignments[0].person_id;
        let obs_rows = assignments_to_rows(&out.assignments, Uuid::from_u128(99), &HashMap::new());
        assert!(!obs_rows.is_empty());
        assert!(
            obs_rows.iter().all(|r| r.person_id == person),
            "every observation stamped with the one resolved person"
        );
        Ok(())
    }

    fn epoch() -> DateTime {
        chrono::DateTime::UNIX_EPOCH.naive_utc()
    }

    fn rostered(source_type: &str, account_id: &str, closed: bool) -> SeedProfile {
        prof(source_type, account_id, None, closed)
    }

    fn member(source_type: &str, account_id: &str, active: bool) -> SeedProfile {
        let mut profile = rostered(source_type, account_id, !active);
        profile.roster_membership = Some(RosterMembership {
            active,
            observed_at: epoch(),
        });
        profile
    }

    #[test]
    fn a_blank_roster_setting_names_no_source() {
        for (case, configured) in [("unset", ""), ("spaces", "   "), ("a tab", "\t")] {
            assert!(
                RosterSource::parse(configured).is_none(),
                "should name no source: {case}"
            );
        }

        let Some(parsed) = RosterSource::parse("  bamboohr  ") else {
            panic!("a named source must parse");
        };
        assert_eq!(
            parsed.name(),
            "bamboohr",
            "the name is trimmed, not rejected"
        );
        assert!(parsed.speaks_for("bamboohr"));
        assert!(!parsed.speaks_for("bamboohr-eu"), "no prefix matching");
    }

    #[test]
    fn the_roster_mints_a_person_for_an_account_with_no_address() {
        let groups = group_by_email(vec![member("bamboohr", "e-1", true)]);

        let out = resolve_assignments(
            groups,
            &HashMap::new(),
            &HashMap::new(),
            RosterEmployeeIds::default(),
            RosterSource::parse("bamboohr").as_ref(),
            counter(),
        );

        assert_eq!(out.minted_from_roster, 1);
        assert_eq!(out.skipped_no_email, 0, "the roster vouches for it");
        assert_eq!(out.minted, 0, "counted apart from an address-matched mint");
        assert_eq!(
            out.assignments.iter().map(|a| a.kind).collect::<Vec<_>>(),
            vec![AssignmentKind::MintedFromRoster],
        );
    }

    #[test]
    fn membership_without_roster_configuration_cannot_mint_a_person() {
        let out = resolve_without_roster(
            group_by_email(vec![member("directory", "e-1", true)]),
            &HashMap::new(),
            &HashMap::new(),
            counter(),
        );

        assert_eq!(out.minted_from_roster, 0);
        assert_eq!(out.skipped_no_email, 1);
        assert!(out.assignments.is_empty());
    }

    #[test]
    fn configured_source_without_membership_cannot_mint_a_person() {
        let out = resolve_assignments(
            group_by_email(vec![rostered("bamboohr", "e-1", false)]),
            &HashMap::new(),
            &HashMap::new(),
            RosterEmployeeIds::default(),
            RosterSource::parse("bamboohr").as_ref(),
            counter(),
        );

        assert_eq!(out.minted_from_roster, 0);
        assert_eq!(out.skipped_no_email, 1);
        assert!(out.assignments.is_empty());
    }

    #[test]
    fn only_the_configured_source_mints_without_an_address() {
        let groups = group_by_email(vec![
            member("bamboohr", "e-1", true),
            member("zoom", "Z1", true),
        ]);

        let out = resolve_assignments(
            groups,
            &HashMap::new(),
            &HashMap::new(),
            RosterEmployeeIds::default(),
            RosterSource::parse("bamboohr").as_ref(),
            counter(),
        );

        assert_eq!(out.minted_from_roster, 1, "only the bamboohr account");
        assert_eq!(out.skipped_no_email, 1, "the zoom account is still skipped");
    }

    #[test]
    fn no_roster_configured_leaves_every_addressless_account_alone() {
        let groups = group_by_email(vec![rostered("bamboohr", "e-1", false)]);

        let out = resolve_without_roster(groups, &HashMap::new(), &HashMap::new(), counter());

        assert_eq!(out.minted_from_roster, 0);
        assert_eq!(out.skipped_no_email, 1, "the default is the old behaviour");
        assert!(out.assignments.is_empty());
    }

    #[test]
    fn a_closed_roster_account_is_not_minted() {
        let groups = group_by_email(vec![member("bamboohr", "e-1", false)]);

        let out = resolve_assignments(
            groups,
            &HashMap::new(),
            &HashMap::new(),
            RosterEmployeeIds::default(),
            RosterSource::parse("bamboohr").as_ref(),
            counter(),
        );

        assert_eq!(out.minted_from_roster, 0);
        assert_eq!(out.skipped_closed, 1);
        assert!(out.assignments.is_empty());
    }

    #[test]
    fn an_account_that_states_no_id_is_not_minted_on_the_address_path_either() {
        let out = resolve_without_roster(
            group_by_email(vec![claim_only(
                "github-commit-email",
                "sam@corp.com",
                "sam@corp.com",
            )]),
            &HashMap::new(),
            &HashMap::new(),
            counter(),
        );

        assert_eq!(out.minted, 0, "no person for an account nothing can bind");
        assert_eq!(out.skipped_no_source_id, 1);
        assert!(out.assignments.is_empty());
    }

    #[test]
    fn a_closed_id_less_group_is_counted_closed_not_unbindable() {
        let mut gone = claim_only("github-commit-email", "gone@corp.com", "gone@corp.com");
        gone.is_closed = true;

        let out = resolve_without_roster(
            group_by_email(vec![gone]),
            &HashMap::new(),
            &HashMap::new(),
            counter(),
        );

        assert_eq!(out.skipped_closed, 1);
        assert_eq!(
            out.skipped_no_source_id, 0,
            "closure is the reason, not the id"
        );
        assert_eq!(out.minted, 0);
    }

    #[test]
    fn a_group_still_mints_when_any_of_its_accounts_states_an_id() {
        let out = resolve_without_roster(
            group_by_email(vec![
                prof("bamboohr", "1", Some("anna@corp.com"), false),
                claim_only("github-commit-email", "anna@corp.com", "anna@corp.com"),
            ]),
            &HashMap::new(),
            &HashMap::new(),
            counter(),
        );

        assert_eq!(out.minted, 2, "both accounts join the minted person");
        assert_eq!(out.skipped_no_source_id, 0);
        assert_eq!(out.assignments.len(), 1, "one person for the address");
    }

    #[test]
    fn a_roster_account_that_states_no_id_is_not_minted() {
        let mut silent = prof("bamboohr", "e-1", None, false);
        silent.observations = vec![input(
            "bamboohr",
            "e-1",
            "display_name",
            "Sam Example",
            false,
            epoch(),
        )];

        let out = resolve_assignments(
            group_by_email(vec![silent]),
            &HashMap::new(),
            &HashMap::new(),
            RosterEmployeeIds::default(),
            RosterSource::parse("bamboohr").as_ref(),
            counter(),
        );

        assert_eq!(out.minted_from_roster, 0);
        assert_eq!(out.skipped_no_email, 1);
        assert!(out.assignments.is_empty());
    }

    #[test]
    fn a_roster_account_with_an_address_takes_the_address_path() {
        let addressed = prof("bamboohr", "e-1", Some("sam@example.com"), false);
        let mut known_person = HashMap::new();
        known_person.insert(
            casefold_email("sam@example.com"),
            AddressClaim::Person(Uuid::from_u128(0x5A_11)),
        );

        let out = resolve_assignments(
            group_by_email(vec![addressed]),
            &HashMap::new(),
            &known_person,
            RosterEmployeeIds::default(),
            RosterSource::parse("bamboohr").as_ref(),
            counter(),
        );

        assert_eq!(out.minted_from_roster, 0);
        assert_eq!(out.linked_by_email, 1);
        assert_eq!(out.assignments[0].person_id, Uuid::from_u128(0x5A_11));
    }

    #[test]
    fn an_already_bound_roster_account_is_reused_not_minted_again() {
        let mut known = HashMap::new();
        known.insert(
            SourceAccountKey {
                source_type: "bamboohr".to_owned(),
                source_id: Uuid::from_u128(1),
                account_id: "e-1".to_owned(),
            },
            KnownBinding {
                person_id: Uuid::from_u128(0x5A_11),
                author: Author::System,
                provenance: Provenance::RosterMint,
            },
        );

        let out = resolve_assignments(
            group_by_email(vec![rostered("bamboohr", "e-1", false)]),
            &known,
            &HashMap::new(),
            RosterEmployeeIds::default(),
            RosterSource::parse("bamboohr").as_ref(),
            counter(),
        );

        assert_eq!(out.minted_from_roster, 0);
        assert_eq!(out.reused_known, 1);
        assert_eq!(out.assignments[0].person_id, Uuid::from_u128(0x5A_11));
    }

    #[test]
    fn a_roster_mint_is_stamped_so_the_queue_can_find_it() {
        let rows = assignments_to_rows(
            &[PersonAssignment {
                person_id: Uuid::from_u128(7),
                kind: AssignmentKind::MintedFromRoster,
                profiles: vec![rostered("bamboohr", "e-1", false)],
            }],
            Uuid::nil(),
            &HashMap::new(),
        );

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].value_type, BINDING_VALUE_TYPE);
        assert_eq!(rows[0].reason.as_deref(), Some(ROSTER_MINT_REASON));
        assert!(
            rows[0].author_person_id.is_nil(),
            "automation, not an operator decision"
        );
    }

    #[test]
    fn every_assignment_kind_stamps_its_own_reason() {
        for (kind, expected) in [
            (AssignmentKind::ReusedKnown, ""),
            (AssignmentKind::Minted, ""),
            (AssignmentKind::LinkedByEmail, AUTO_SEED_LINK_REASON),
            (AssignmentKind::MintedFromRoster, ROSTER_MINT_REASON),
            (
                AssignmentKind::LinkedToSeededAdmin,
                TENANT_ADMIN_SEED_LINK_REASON,
            ),
        ] {
            let rows = assignments_to_rows(
                &[PersonAssignment {
                    person_id: Uuid::from_u128(7),
                    kind,
                    profiles: vec![rostered("bamboohr", "e-1", false)],
                }],
                Uuid::nil(),
                &HashMap::new(),
            );

            assert_eq!(
                rows[0].reason.as_deref(),
                Some(expected),
                "wrong reason for {kind:?}"
            );
        }
    }

    fn roster_bound(person: u128) -> KnownBinding {
        KnownBinding {
            person_id: Uuid::from_u128(person),
            author: Author::System,
            provenance: Provenance::RosterMint,
        }
    }

    fn login_bound(person: u128) -> KnownBinding {
        KnownBinding {
            person_id: Uuid::from_u128(person),
            author: Author::System,
            provenance: Provenance::LoginBootstrap,
        }
    }

    #[test]
    fn an_unconfirmed_mint_keeps_saying_so_when_the_source_changes_the_account() {
        let account = SourceAccountKey {
            source_type: "bamboohr".to_owned(),
            source_id: Uuid::from_u128(1),
            account_id: "e-1".to_owned(),
        };
        let mut known = HashMap::new();
        known.insert(account.clone(), roster_bound(0x5A_11));
        let mut renamed = rostered("bamboohr", "e-1", false);
        renamed.observations.push(input(
            "bamboohr",
            "e-1",
            "display_name",
            "Sam Example",
            false,
            epoch(),
        ));

        let out = resolve_assignments(
            group_by_email(vec![renamed]),
            &known,
            &HashMap::new(),
            RosterEmployeeIds::default(),
            RosterSource::parse("bamboohr").as_ref(),
            counter(),
        );
        let rows = assignments_to_rows(&out.assignments, Uuid::nil(), &known);

        assert_eq!(out.reused_known, 1, "the binding is reused, not re-minted");
        assert!(
            !rows.is_empty(),
            "the account's observations are re-emitted"
        );
        for row in &rows {
            assert_eq!(
                row.reason.as_deref(),
                Some(ROSTER_MINT_REASON),
                "a re-emitted row must not overwrite the mint reason"
            );
        }
    }

    #[test]
    fn the_seed_writes_an_id_row_only_for_an_account_it_gives_a_person() -> anyhow::Result<()> {
        const PERSON: u128 = 0x5A_11;
        let changed: DateTime = "2026-02-01T00:00:00".parse()?;
        let mut account = prof("bamboohr", "e-1", Some("sam@example.com"), false);
        account.observations = vec![
            input("bamboohr", "e-1", BINDING_VALUE_TYPE, "e-1", false, changed),
            input("bamboohr", "e-1", "display_name", "Sam", false, changed),
        ];
        let claims = HashMap::from([(
            casefold_email("sam@example.com"),
            AddressClaim::Person(Uuid::from_u128(PERSON)),
        )]);

        for (case, binding, writes_id) in [
            (
                "an admin-bound account",
                Some(operator_bound(PERSON)),
                false,
            ),
            ("a roster-minted account", Some(roster_bound(PERSON)), false),
            (
                "an ordinarily bound account",
                Some(seed_bound(PERSON)),
                false,
            ),
            ("an account the run links", None, true),
        ] {
            let known: HashMap<_, _> = binding
                .map(|binding| (account.account.clone(), binding))
                .into_iter()
                .collect();

            let out = resolve_without_roster(
                group_by_email(vec![account.clone()]),
                &known,
                &claims,
                counter(),
            );
            let rows = assignments_to_rows(&out.assignments, Uuid::nil(), &known);

            let written: Vec<(&str, Uuid)> = rows
                .iter()
                .map(|row| (row.value_type.as_str(), row.person_id))
                .collect();
            let mut expected = vec![("display_name", Uuid::from_u128(PERSON))];
            if writes_id {
                expected.insert(0, (BINDING_VALUE_TYPE, Uuid::from_u128(PERSON)));
            }
            assert_eq!(written, expected, "wrong rows for: {case}");
        }
        Ok(())
    }

    #[test]
    fn a_bound_account_keeps_its_person_when_its_evidence_names_another() {
        const OWN: u128 = 0x5A_11;
        const OTHER: u128 = 0xBEEF;
        let mut account = prof("chat", "c-1", Some("sam@example.com"), false);
        account.observations.push(input(
            "chat",
            "c-1",
            EMPLOYEE_ID_VALUE_TYPE,
            "E-1",
            false,
            epoch(),
        ));
        let address = |claim| HashMap::from([(casefold_email("sam@example.com"), claim)]);

        for (binding_case, binding) in [
            ("a roster mint", roster_bound(OWN)),
            ("a login bootstrap mint", login_bound(OWN)),
            ("an automatic link", seed_bound(OWN)),
            ("an operator decision", operator_bound(OWN)),
        ] {
            for (evidence, claims) in [
                (
                    "its address",
                    address(AddressClaim::Person(Uuid::from_u128(OTHER))),
                ),
                (
                    "its employee ID on a contested address",
                    address(AddressClaim::Contested(vec![
                        Uuid::from_u128(OTHER),
                        Uuid::from_u128(0xC0),
                    ])),
                ),
                ("its employee ID", HashMap::new()),
            ] {
                let known = HashMap::from([(account.account.clone(), binding)]);

                let out = resolve_assignments(
                    group_by_email(vec![account.clone()]),
                    &known,
                    &claims,
                    RosterEmployeeIds::from_pairs([("E-1".to_owned(), Uuid::from_u128(OTHER))]),
                    RosterSource::parse("bamboohr").as_ref(),
                    counter(),
                );

                let persons: Vec<(Uuid, AssignmentKind)> = out
                    .assignments
                    .iter()
                    .map(|a| (a.person_id, a.kind))
                    .collect();
                assert_eq!(
                    (persons, out.reused_known, out.linked_by_email),
                    (
                        vec![(Uuid::from_u128(OWN), AssignmentKind::ReusedKnown)],
                        1,
                        0
                    ),
                    "{binding_case} moved by {evidence}"
                );
            }
        }
    }

    #[test]
    fn an_excluded_roster_account_is_never_minted_a_person() {
        let mut known = HashMap::new();
        known.insert(
            SourceAccountKey {
                source_type: "bamboohr".to_owned(),
                source_id: Uuid::from_u128(1),
                account_id: "svc-1".to_owned(),
            },
            KnownBinding {
                person_id: EXCLUDED_PERSON,
                author: Author::Operator(Uuid::from_u128(0xAD_1119)),
                provenance: Provenance::Resolved,
            },
        );

        let out = resolve_assignments(
            group_by_email(vec![rostered("bamboohr", "svc-1", false)]),
            &known,
            &HashMap::new(),
            RosterEmployeeIds::default(),
            RosterSource::parse("bamboohr").as_ref(),
            counter(),
        );

        assert_eq!(out.skipped_excluded, 1);
        assert_eq!(out.minted_from_roster, 0);
        assert!(out.assignments.is_empty(), "nothing is re-emitted for it");
    }

    #[test]
    fn an_id_too_long_to_store_is_not_a_licence_to_mint() {
        let mut oversized = prof("bamboohr", "e-1", None, false);
        let too_long = "x".repeat(321);
        oversized.observations = vec![input(
            "bamboohr",
            "e-1",
            BINDING_VALUE_TYPE,
            &too_long,
            false,
            epoch(),
        )];

        let out = resolve_assignments(
            group_by_email(vec![oversized]),
            &HashMap::new(),
            &HashMap::new(),
            RosterEmployeeIds::default(),
            RosterSource::parse("bamboohr").as_ref(),
            counter(),
        );

        assert_eq!(out.minted_from_roster, 0);
        assert_eq!(out.skipped_no_email, 1);
    }

    const ANN: u128 = 0xA1;
    const BOB: u128 = 0xB0;

    #[derive(Debug, PartialEq, Eq)]
    enum Decision {
        Person(Uuid, AssignmentKind),
        Contested,
        NoAddress,
        NoSourceId,
    }

    fn linked(person: u128) -> Decision {
        Decision::Person(Uuid::from_u128(person), AssignmentKind::LinkedByEmail)
    }

    fn first_mint() -> Decision {
        Decision::Person(Uuid::from_u128(1), AssignmentKind::Minted)
    }

    fn account_carrying(source_type: &str, account_id: &str, addresses: &[&str]) -> SeedProfile {
        let newest = epoch() + TimeDelta::days(30);
        let mut rows = vec![input(
            source_type,
            account_id,
            BINDING_VALUE_TYPE,
            account_id,
            false,
            newest,
        )];
        for (age, address) in (0..).zip(addresses) {
            let synced = newest - TimeDelta::days(age);
            rows.push(input(
                source_type,
                account_id,
                "email",
                address,
                false,
                synced,
            ));
        }
        build_profiles(rows).remove(0)
    }

    fn resolve_beside_ann_and_bob(accounts: Vec<SeedProfile>) -> ResolveOutcome {
        let ann = prof("directory", "D1", Some("ann@example.com"), false);
        let bob = prof("directory", "D2", Some("bob@example.com"), false);
        let known = HashMap::from([
            (ann.account.clone(), seed_bound(ANN)),
            (bob.account.clone(), seed_bound(BOB)),
        ]);
        let mut profiles = vec![ann, bob];
        profiles.extend(accounts);
        let claims = claims_of(&profiles, &known);

        resolve_without_roster(group_by_email(profiles), &known, &claims, counter())
    }

    fn decision_of(out: &ResolveOutcome, account_id: &str) -> Decision {
        let assigned = out.assignments.iter().find(|a| {
            a.profiles
                .iter()
                .any(|p| p.account.account_id == account_id)
        });
        if let Some(assignment) = assigned {
            return Decision::Person(assignment.person_id, assignment.kind);
        }

        match (
            out.skipped_contested_email,
            out.skipped_no_email,
            out.skipped_no_source_id,
        ) {
            (1.., 0, 0) => Decision::Contested,
            (0, 1.., 0) => Decision::NoAddress,
            (0, 0, 1..) => Decision::NoSourceId,
            counts => panic!("no one reason skips {account_id}: {counts:?}"),
        }
    }

    #[test]
    fn an_unbound_account_is_decided_by_every_address_it_carries() {
        let cases = [
            (
                "an older address names a person",
                &["noreply@example.com", "ann@example.com"][..],
                linked(ANN),
            ),
            (
                "the newest address is blank",
                &["  ", "ann@example.com"],
                linked(ANN),
            ),
            (
                "the addresses name two persons",
                &["ann@example.com", "bob@example.com"],
                Decision::Contested,
            ),
            (
                "no address names a person",
                &["noreply@example.com", "old@example.com"],
                first_mint(),
            ),
            ("no address at all", &[], Decision::NoAddress),
        ];

        let decided: Vec<(&str, Decision)> = cases
            .iter()
            .map(|(case, addresses, _)| {
                let out =
                    resolve_beside_ann_and_bob(vec![account_carrying("gitlab", "G1", addresses)]);
                (*case, decision_of(&out, "G1"))
            })
            .collect();

        let expected: Vec<(&str, Decision)> = cases
            .into_iter()
            .map(|(case, _, decision)| (case, decision))
            .collect();
        assert_eq!(decided, expected);
    }

    #[test]
    fn a_group_of_unbound_accounts_links_only_when_each_names_the_same_person() {
        const ACCOUNTS: [(&str, &str); 3] = [("gitlab", "G1"), ("jira", "J1"), ("slack", "S1")];
        let cases = [
            (
                "one account names a person, the others only share its newest address",
                vec![
                    &["team@example.com", "ann@example.com"][..],
                    &["team@example.com"],
                    &["team@example.com"],
                ],
                vec![
                    Decision::Contested,
                    Decision::Contested,
                    Decision::Contested,
                ],
            ),
            (
                "each account names the same person",
                vec![
                    &["team@example.com", "ann@example.com"][..],
                    &["team@example.com", "ann@example.com"],
                ],
                vec![linked(ANN), linked(ANN)],
            ),
            (
                "the accounts name two persons",
                vec![
                    &["team@example.com", "ann@example.com"][..],
                    &["team@example.com", "bob@example.com"],
                ],
                vec![Decision::Contested, Decision::Contested],
            ),
            (
                "one account is contested, the other names a person",
                vec![
                    &["team@example.com", "ann@example.com", "bob@example.com"][..],
                    &["team@example.com", "ann@example.com"],
                ],
                vec![Decision::Contested, Decision::Contested],
            ),
            (
                "no account names a person",
                vec![
                    &["team@example.com", "old@example.com"][..],
                    &["team@example.com"],
                ],
                vec![first_mint(), first_mint()],
            ),
        ];

        let decided: Vec<(&str, Vec<Decision>)> = cases
            .iter()
            .map(|(case, addresses, _)| {
                let out = resolve_beside_ann_and_bob(
                    ACCOUNTS
                        .iter()
                        .zip(addresses)
                        .map(|((source, id), carried)| account_carrying(source, id, carried))
                        .collect(),
                );
                let decisions = ACCOUNTS
                    .iter()
                    .take(addresses.len())
                    .map(|(_, id)| decision_of(&out, id))
                    .collect();
                (*case, decisions)
            })
            .collect();

        let expected: Vec<(&str, Vec<Decision>)> = cases
            .into_iter()
            .map(|(case, _, decisions)| (case, decisions))
            .collect();
        assert_eq!(decided, expected);
    }

    fn closed_account_on_team_address(account_id: &str, address_deleted: bool) -> SeedProfile {
        let closed_at = epoch() + TimeDelta::days(30);
        build_profiles(vec![
            input(
                "chat",
                account_id,
                BINDING_VALUE_TYPE,
                account_id,
                true,
                closed_at,
            ),
            input(
                "chat",
                account_id,
                "email",
                "team@example.com",
                address_deleted,
                closed_at - TimeDelta::days(1),
            ),
        ])
        .remove(0)
    }

    #[test]
    fn a_closed_account_counts_in_the_agreement_of_its_group_only_by_an_address_it_carries() {
        let cases = [
            (
                "it carries the shared address",
                false,
                [Decision::Contested, Decision::Contested],
            ),
            (
                "its only address is deleted",
                true,
                [linked(ANN), linked(ANN)],
            ),
        ];

        let decided: Vec<(&str, [Decision; 2])> = cases
            .iter()
            .map(|(case, address_deleted, _)| {
                let out = resolve_beside_ann_and_bob(vec![
                    account_carrying("gitlab", "G1", &["team@example.com", "ann@example.com"]),
                    closed_account_on_team_address("C1", *address_deleted),
                ]);
                (*case, [decision_of(&out, "G1"), decision_of(&out, "C1")])
            })
            .collect();

        let expected: Vec<(&str, [Decision; 2])> = cases
            .into_iter()
            .map(|(case, _, decisions)| (case, decisions))
            .collect();
        assert_eq!(decided, expected);
    }

    #[test]
    fn an_account_that_states_no_id_is_never_minted_whatever_its_addresses_name() {
        let cases = [
            (
                "no address names a person",
                &["noreply@example.com", "old@example.com"][..],
                Decision::NoSourceId,
            ),
            (
                "an older address names a person",
                &["noreply@example.com", "ann@example.com"],
                linked(ANN),
            ),
        ];

        let decided: Vec<(&str, Decision)> = cases
            .iter()
            .map(|(case, addresses, _)| {
                let mut id_less = account_carrying("gitlab-commit-email", "C1", addresses);
                id_less
                    .observations
                    .retain(|o| o.value_type != BINDING_VALUE_TYPE);
                let out = resolve_beside_ann_and_bob(vec![id_less]);
                (*case, decision_of(&out, "C1"))
            })
            .collect();

        let expected: Vec<(&str, Decision)> = cases
            .into_iter()
            .map(|(case, _, decision)| (case, decision))
            .collect();
        assert_eq!(decided, expected);
    }

    fn seeded_admin(source_type: &str, account_id: &str) -> SourceAccountKey {
        SourceAccountKey {
            source_type: source_type.to_owned(),
            source_id: crate::domain::tenant_admin_seed::TENANT_ADMIN_SEED_SOURCE_ID,
            account_id: account_id.to_owned(),
        }
    }

    fn resolve_seed(
        profiles: Vec<SeedProfile>,
        known: &HashMap<SourceAccountKey, KnownBinding>,
    ) -> ResolveOutcome {
        let claims = address_claims(
            profiles.iter().map(|p| (&p.account, p.emails.as_slice())),
            known,
        );
        resolve_without_roster(group_by_email(profiles), known, &claims, counter())
    }

    #[test]
    fn an_account_of_a_seeded_admin_joins_the_seeded_person_with_its_address() {
        let known = HashMap::from([(seeded_admin("ms-entra", "oid-1"), seed_bound(7))]);

        let out = resolve_seed(
            vec![
                prof("ms-entra", "oid-1", Some("admin@example.com"), false),
                prof("github", "gh-1", Some("admin@example.com"), false),
            ],
            &known,
        );

        assert_eq!(
            persons_by_account(&out),
            vec![
                ("gh-1", Uuid::from_u128(7), AssignmentKind::LinkedByEmail),
                (
                    "oid-1",
                    Uuid::from_u128(7),
                    AssignmentKind::LinkedToSeededAdmin
                ),
            ]
        );
        assert_eq!(out.linked_to_seeded_admin, 1);
        assert_eq!(out.minted, 0);
    }

    #[test]
    fn only_an_unbound_account_with_the_admin_source_type_and_id_joins_the_seeded_person() {
        let account = prof("ms-entra", "oid-1", Some("user@example.com"), false);
        for (case, seed, bound, expected) in [
            (
                "a seed decided as not a person",
                (seeded_admin("ms-entra", "oid-1"), excluded_bound()),
                None,
                (Uuid::from_u128(1), AssignmentKind::Minted),
            ),
            (
                "a seed of another source type",
                (seeded_admin("okta", "oid-1"), seed_bound(7)),
                None,
                (Uuid::from_u128(1), AssignmentKind::Minted),
            ),
            (
                "a seed of another external id",
                (seeded_admin("ms-entra", "oid-2"), seed_bound(7)),
                None,
                (Uuid::from_u128(1), AssignmentKind::Minted),
            ),
            (
                "an account already bound",
                (seeded_admin("ms-entra", "oid-1"), seed_bound(7)),
                Some(seed_bound(9)),
                (Uuid::from_u128(9), AssignmentKind::ReusedKnown),
            ),
        ] {
            let mut known = HashMap::from([seed]);
            if let Some(binding) = bound {
                known.insert(account.account.clone(), binding);
            }

            let out = resolve_seed(vec![account.clone()], &known);

            assert_eq!(
                persons_by_account(&out),
                vec![("oid-1", expected.0, expected.1)],
                "case: {case}"
            );
        }
    }
}
