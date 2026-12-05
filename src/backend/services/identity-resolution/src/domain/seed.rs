use std::collections::{HashMap, HashSet};

use sea_orm::prelude::DateTime;
use uuid::Uuid;

use super::employee_id::RosterEmployeeIds;
use super::observation_slot::SlotAllocator;
use super::provenance::{Provenance, ROSTER_MINT_REASON};
use super::resolution::{BINDING_VALUE_TYPE, EXCLUDED_PERSON};
use super::roster::RosterSource;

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
    pub fn is_unconfirmed_mint(&self) -> bool {
        !self.is_operator_authored() && self.provenance != Provenance::Resolved
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignmentKind {
    ReusedKnown,
    LinkedByEmail,
    /// The group has no address match, and its employee ID names one roster person.
    LinkedByEmployeeId,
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

#[must_use]
pub fn claimant(email: &NormalizedEmail, claimed: &HashMap<NormalizedEmail, Uuid>) -> Option<Uuid> {
    claimed
        .get(email)
        .copied()
        .filter(|person| *person != EXCLUDED_PERSON)
}

#[must_use]
pub fn group_by_email(profiles: Vec<SeedProfile>) -> Vec<ProfileGroup> {
    let mut by_email: HashMap<NormalizedEmail, Vec<SeedProfile>> = HashMap::new();
    let mut singletons: Vec<ProfileGroup> = Vec::new();

    for profile in profiles {
        match profile
            .latest_email
            .as_deref()
            .map(casefold_email)
            .filter(|e| !e.as_str().trim().is_empty())
        {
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
    email_to_person: &HashMap<NormalizedEmail, Uuid>,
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
            email_to_person,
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

fn resolve_group(
    group: ProfileGroup,
    known: &HashMap<SourceAccountKey, KnownBinding>,
    email_to_person: &HashMap<NormalizedEmail, Uuid>,
    employee_ids: &RosterEmployeeIds,
    roster: Option<&RosterSource>,
    mint: &mut impl FnMut() -> Uuid,
    out: &mut ResolveOutcome,
) {
    // 0. Excluded accounts (bound to the sentinel) are not persons: they
    //    contribute no new observations, and they leave the group before
    //    any linking decision so their values claim nobody. The exclusion
    //    itself stays in force — its journal row is already the latest.
    let (excluded, remaining): (Vec<_>, Vec<_>) = group.profiles.into_iter().partition(|p| {
        known
            .get(&p.account)
            .is_some_and(|b| b.person_id == EXCLUDED_PERSON)
    });
    out.skipped_excluded += excluded.len();
    if remaining.is_empty() {
        return;
    }

    // The group's address — shared by every profile in an e-mail group; an
    // addressless group is a singleton with none. (`first` is always `Some`
    // here, groups being non-empty by construction, but avoid the panicking
    // index.)
    let email = remaining
        .first()
        .and_then(|p| p.latest_email.as_deref())
        .map(casefold_email)
        .filter(|e| !e.as_str().trim().is_empty());

    // The person that address already names, if any. A binding automation
    // wrote and nobody confirmed gives way to it: leaving such an account on
    // its minted person would hand one human two persons AND give the
    // address two claimants, which resolves to NOBODY downstream — so the
    // human's activity would reach no metric at all.
    let email_claim = email.as_ref().and_then(|e| claimant(e, email_to_person));
    let claim = email_claim
        .map(Claim::Address)
        .or_else(|| employee_id_claim(&remaining, employee_ids, roster).map(Claim::EmployeeId));
    let claimed_by = claim.map(Claim::person);

    // 1. Known bindings win — and each bound account keeps its own person.
    //    A group whose accounts are bound to different persons is an
    //    intentional split when any binding is operator-authored (ADR-0003);
    //    otherwise it is a conflict to surface. Either way the e-mail is
    //    contested evidence, so unbound group members are not auto-linked.
    let (bound, unbound): (Vec<_>, Vec<_>) = remaining.into_iter().partition(|p| {
        known
            .get(&p.account)
            .is_some_and(|b| !yields_to_address(b, claimed_by))
    });
    if !bound.is_empty() {
        let bindings: Vec<KnownBinding> = bound.iter().map(|p| known[&p.account]).collect();
        let first_person = bindings[0].person_id;
        let divergent = bindings.iter().any(|b| b.person_id != first_person);

        if divergent {
            record_divergent_group(bound, &unbound, &bindings, known, out);
            return;
        }

        let mut profiles = bound;
        profiles.extend(unbound);
        out.reused_known += profiles.len();
        out.assignments.push(PersonAssignment {
            person_id: first_person,
            kind: AssignmentKind::ReusedKnown,
            profiles,
        });
        return;
    }
    let group = ProfileGroup { profiles: unbound };

    // 2. An address or a roster employee ID names an existing person → link.
    //    A map entry naming the excluded sentinel (legacy rows from before
    //    exclusions stopped re-emitting) is no person and links nobody.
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

    if email.is_none() {
        record_addressless_group(group, roster, mint, out);
        return;
    }

    // 3/4. No binding and no email match. A wholly-closed group creates no
    //      person — tested first, because a closed account never reaches the
    //      review queue and counting it as unbindable would promise operator
    //      work that never appears there.
    if !group.profiles.iter().any(|p| !p.is_closed) {
        out.skipped_closed += group.profiles.len();
        return;
    }

    //      Mint only if some account here states an id the seed can bind.
    //      Without one the person would be a bag of observations no account
    //      belongs to, and no later run could fix that: the queue surfaces
    //      the account for an operator instead.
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

pub const AUTO_SEED_LINK_REASON: &str = "auto-seed-link";

/// Reason stamped on observations linked by a roster employee ID.
pub const EMPLOYEE_ID_LINK_REASON: &str = "auto-seed-employee-id-link";

fn reason_for(
    assignment: &PersonAssignment,
    profile: &SeedProfile,
    known: &HashMap<SourceAccountKey, KnownBinding>,
) -> &'static str {
    let carried = known
        .get(&profile.account)
        .filter(|binding| binding.person_id == assignment.person_id)
        .filter(|binding| binding.is_unconfirmed_mint())
        .and_then(|binding| binding.provenance.reason_code());
    if let Some(reason) = carried {
        return reason;
    }

    match assignment.kind {
        AssignmentKind::LinkedByEmail => AUTO_SEED_LINK_REASON,
        AssignmentKind::LinkedByEmployeeId => EMPLOYEE_ID_LINK_REASON,
        AssignmentKind::MintedFromRoster => ROSTER_MINT_REASON,
        AssignmentKind::ReusedKnown | AssignmentKind::Minted => "",
    }
}

fn record_divergent_group(
    bound: Vec<SeedProfile>,
    unbound: &[SeedProfile],
    bindings: &[KnownBinding],
    known: &HashMap<SourceAccountKey, KnownBinding>,
    out: &mut ResolveOutcome,
) {
    if bindings.iter().any(KnownBinding::is_operator_authored) {
        out.operator_settled_groups += 1;
    } else {
        out.known_binding_conflicts += 1;
        tracing::warn!(
            accounts = bound.len(),
            "persons-seed: group accounts bound to multiple persons with no \
             operator decision; keeping each binding, surfacing for review"
        );
    }

    let mut by_person: HashMap<Uuid, Vec<SeedProfile>> = HashMap::new();
    for profile in bound {
        let person = known[&profile.account].person_id;
        by_person.entry(person).or_default().push(profile);
    }
    for (person_id, profiles) in by_person {
        out.reused_known += profiles.len();
        out.assignments.push(PersonAssignment {
            person_id,
            kind: AssignmentKind::ReusedKnown,
            profiles,
        });
    }

    if !unbound.is_empty() {
        out.skipped_contested_email += unbound.len();
        tracing::warn!(
            accounts = unbound.len(),
            "persons-seed: e-mail contested between persons; not auto-linking \
             new accounts"
        );
    }
}

fn yields_to_address(binding: &KnownBinding, claimed_by: Option<Uuid>) -> bool {
    let Some(person) = claimed_by else {
        return false;
    };

    person != binding.person_id && binding.is_unconfirmed_mint()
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
        if !acc.seen_value_types.insert(row.value_type.clone()) {
            continue;
        }
        if row.value_type == BINDING_VALUE_TYPE {
            acc.id_is_closed = Some(row.is_delete);
        }
        if row.value_type == "email" && acc.latest_email.is_none() && !row.value.trim().is_empty() {
            acc.latest_email = Some(row.value.clone());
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
        .map(|(account, acc)| SeedProfile {
            account,
            latest_email: acc.latest_email,
            is_closed: acc.id_is_closed.unwrap_or(acc.latest_event_is_delete),
            roster_membership: acc.roster_membership,
            observations: acc.upserts,
        })
        .collect()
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
            let reason = reason_for(assignment, profile, known);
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

    fn resolve_without_roster(
        groups: Vec<ProfileGroup>,
        known: &HashMap<SourceAccountKey, KnownBinding>,
        email_to_person: &HashMap<NormalizedEmail, Uuid>,
        mint: impl FnMut() -> Uuid,
    ) -> ResolveOutcome {
        resolve_assignments(
            groups,
            known,
            email_to_person,
            RosterEmployeeIds::default(),
            None,
            mint,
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
    fn reuses_known_account_binding_over_email() {
        let p = prof("bamboohr", "1", Some("anna@corp.com"), false);
        let mut known = HashMap::new();
        known.insert(p.account.clone(), seed_bound(42));
        let mut email_map = HashMap::new();
        email_map.insert(casefold_email("anna@corp.com"), Uuid::from_u128(99));

        let out = resolve_without_roster(group_by_email(vec![p]), &known, &email_map, counter());
        assert_eq!(out.reused_known, 1);
        assert_eq!(out.linked_by_email, 0);
        assert_eq!(out.assignments[0].person_id, Uuid::from_u128(42));
        assert_eq!(out.assignments[0].kind, AssignmentKind::ReusedKnown);
    }

    #[test]
    fn links_new_account_to_existing_person_by_email() {
        let groups = group_by_email(vec![prof("github", "gh1", Some("Anna@corp.com"), false)]);
        let mut email_map = HashMap::new();
        email_map.insert(casefold_email("anna@corp.com"), Uuid::from_u128(7));
        let out = resolve_without_roster(groups, &HashMap::new(), &email_map, counter());
        assert_eq!(out.linked_by_email, 1);
        assert_eq!(out.assignments[0].kind, AssignmentKind::LinkedByEmail);
        assert_eq!(out.assignments[0].person_id, Uuid::from_u128(7));
    }

    #[test]
    fn whole_email_group_binds_to_one_person_via_known_member() {
        let known_acc = prof("slack", "U1", Some("anna@corp.com"), false);
        let new_acc = prof("github", "gh1", Some("anna@corp.com"), false);
        let mut known = HashMap::new();
        known.insert(known_acc.account.clone(), seed_bound(5));

        let out = resolve_without_roster(
            group_by_email(vec![known_acc, new_acc]),
            &known,
            &HashMap::new(),
            counter(),
        );
        assert_eq!(out.assignments.len(), 1);
        assert_eq!(out.reused_known, 2, "both accounts in the group counted");
        assert_eq!(out.assignments[0].person_id, Uuid::from_u128(5));
        assert_eq!(out.assignments[0].profiles.len(), 2);
        assert_eq!(
            out.known_binding_conflicts, 0,
            "single binding, no conflict"
        );
    }

    #[test]
    fn divergent_group_keeps_each_accounts_own_binding() {
        let acc_a = prof("slack", "U1", Some("anna@corp.com"), false);
        let acc_b = prof("github", "gh1", Some("anna@corp.com"), false);
        let mut known = HashMap::new();
        known.insert(acc_a.account.clone(), seed_bound(5));
        known.insert(acc_b.account.clone(), seed_bound(6));

        let out = resolve_without_roster(
            group_by_email(vec![acc_a, acc_b]),
            &known,
            &HashMap::new(),
            counter(),
        );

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

        let out = resolve_without_roster(
            group_by_email(vec![acc_a, acc_b]),
            &known,
            &HashMap::new(),
            counter(),
        );

        assert_eq!(out.assignments.len(), 2);
        assert_eq!(
            out.known_binding_conflicts, 0,
            "operator decision settles it"
        );
        assert_eq!(out.operator_settled_groups, 1);
    }

    #[test]
    fn contested_email_does_not_auto_link_new_accounts() {
        let acc_a = prof("slack", "U1", Some("team@corp.com"), false);
        let acc_b = prof("github", "gh1", Some("team@corp.com"), false);
        let newcomer = prof("zoom", "Z9", Some("team@corp.com"), false);
        let mut known = HashMap::new();
        known.insert(acc_a.account.clone(), seed_bound(5));
        known.insert(acc_b.account.clone(), operator_bound(6));

        let out = resolve_without_roster(
            group_by_email(vec![acc_a, acc_b, newcomer]),
            &known,
            &HashMap::new(),
            counter(),
        );

        assert_eq!(out.skipped_contested_email, 1, "newcomer not auto-linked");
        assert_eq!(out.minted, 0);
        assert_eq!(out.reused_known, 2, "bound accounts keep their persons");
        let assigned: usize = out.assignments.iter().map(|a| a.profiles.len()).sum();
        assert_eq!(assigned, 2, "the newcomer is in no assignment");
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

        let out = resolve_without_roster(
            group_by_email(vec![acc_a, acc_b, bot]),
            &known,
            &HashMap::new(),
            counter(),
        );

        assert_eq!(out.known_binding_conflicts, 1, "the split still surfaces");
        assert_eq!(out.operator_settled_groups, 0);
        assert_eq!(out.skipped_excluded, 1);
    }

    #[test]
    fn a_legacy_email_map_entry_naming_the_sentinel_links_nobody() {
        let newcomer = prof("jira", "jr-1", Some("ci@corp.com"), false);
        let mut email_map = HashMap::new();
        email_map.insert(casefold_email("ci@corp.com"), EXCLUDED_PERSON);

        let out = resolve_without_roster(
            group_by_email(vec![newcomer]),
            &HashMap::new(),
            &email_map,
            counter(),
        );

        assert_eq!(out.linked_by_email, 0, "the sentinel links nobody");
        assert_eq!(out.minted, 1);
        assert_ne!(out.assignments[0].person_id, EXCLUDED_PERSON);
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
        known_person.insert(casefold_email("sam@example.com"), Uuid::from_u128(0x5A_11));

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

    #[test]
    fn an_unconfirmed_mint_keeps_saying_so_when_the_source_changes_the_account() {
        let account = SourceAccountKey {
            source_type: "bamboohr".to_owned(),
            source_id: Uuid::from_u128(1),
            account_id: "e-1".to_owned(),
        };
        let mut known = HashMap::new();
        known.insert(account.clone(), roster_bound(0x5A_11));

        let out = resolve_assignments(
            group_by_email(vec![rostered("bamboohr", "e-1", false)]),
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
    fn an_operators_decision_is_never_re_stamped_as_unconfirmed() {
        let account = SourceAccountKey {
            source_type: "bamboohr".to_owned(),
            source_id: Uuid::from_u128(1),
            account_id: "e-1".to_owned(),
        };
        let mut known = HashMap::new();
        known.insert(
            account.clone(),
            KnownBinding {
                person_id: Uuid::from_u128(0x5A_11),
                author: Author::Operator(Uuid::from_u128(0xAD_1119)),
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
        let rows = assignments_to_rows(&out.assignments, Uuid::nil(), &known);

        for row in &rows {
            assert_eq!(
                row.reason.as_deref(),
                Some(""),
                "an operator has decided; nothing is owed a second look"
            );
        }
    }

    #[test]
    fn an_address_reclaims_an_account_from_the_person_it_was_minted_for() {
        let real = Uuid::from_u128(0xBEEF);
        let mut known = HashMap::new();
        known.insert(
            SourceAccountKey {
                source_type: "bamboohr".to_owned(),
                source_id: Uuid::from_u128(1),
                account_id: "e-1".to_owned(),
            },
            roster_bound(0x5A_11),
        );
        let mut email_map = HashMap::new();
        email_map.insert(casefold_email("sam@example.com"), real);

        let mut addressed = rostered("bamboohr", "e-1", false);
        addressed.latest_email = Some("sam@example.com".to_owned());

        let out = resolve_assignments(
            group_by_email(vec![addressed]),
            &known,
            &email_map,
            RosterEmployeeIds::default(),
            RosterSource::parse("bamboohr").as_ref(),
            counter(),
        );
        let rows = assignments_to_rows(&out.assignments, Uuid::nil(), &known);

        assert_eq!(out.linked_by_email, 1, "the address decides now");
        assert_eq!(out.reused_known, 0, "the unconfirmed mint gave way");
        assert_eq!(out.assignments[0].person_id, real);
        for row in &rows {
            assert_eq!(
                row.reason.as_deref(),
                Some(AUTO_SEED_LINK_REASON),
                "the link is the resolution; it is not still unconfirmed"
            );
        }
    }

    #[test]
    fn an_address_does_not_override_a_decision_a_human_made() {
        let mut known = HashMap::new();
        known.insert(
            SourceAccountKey {
                source_type: "bamboohr".to_owned(),
                source_id: Uuid::from_u128(1),
                account_id: "e-1".to_owned(),
            },
            operator_bound(0x5A_11),
        );
        let mut email_map = HashMap::new();
        email_map.insert(casefold_email("sam@example.com"), Uuid::from_u128(0x0B_11));

        let mut addressed = rostered("bamboohr", "e-1", false);
        addressed.latest_email = Some("sam@example.com".to_owned());

        let out = resolve_assignments(
            group_by_email(vec![addressed]),
            &known,
            &email_map,
            RosterEmployeeIds::default(),
            RosterSource::parse("bamboohr").as_ref(),
            counter(),
        );

        assert_eq!(out.reused_known, 1);
        assert_eq!(out.linked_by_email, 0, "an operator's decision is final");
        assert_eq!(out.assignments[0].person_id, Uuid::from_u128(0x5A_11));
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
}
