use std::collections::HashMap;

use uuid::Uuid;

use super::provenance::Provenance;
use super::resolution::EXCLUDED_PERSON;
use super::seed::{
    AddressClaim, KnownBinding, NormalizedEmail, SourceAccountKey, address_claims, carried_claim,
    casefold_email, group_claim, group_key,
};
use super::tenant_admin_seed::seeded_admin_person;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Contested,
    BindingConflict,
    ProvisionedAtLogin,
    MintedFromRoster,
    NoSourceId,
    NoEvidence,
}

impl ItemKind {
    pub const ALL: [Self; 6] = [
        Self::Contested,
        Self::BindingConflict,
        Self::ProvisionedAtLogin,
        Self::MintedFromRoster,
        Self::NoSourceId,
        Self::NoEvidence,
    ];

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Contested => "contested",
            Self::BindingConflict => "binding_conflict",
            Self::ProvisionedAtLogin => "provisioned_at_login",
            Self::MintedFromRoster => "minted_from_roster",
            Self::NoSourceId => "no_source_id",
            Self::NoEvidence => "no_evidence",
        }
    }

    #[must_use]
    pub const fn priority(self) -> u8 {
        match self {
            Self::Contested => 0,
            Self::BindingConflict => 1,
            Self::ProvisionedAtLogin => 2,
            Self::MintedFromRoster => 3,
            Self::NoSourceId => 4,
            Self::NoEvidence => 5,
        }
    }

    #[must_use]
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.label() == label)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountDescription {
    pub display_name: Option<String>,
    pub job_title: Option<String>,
    pub department: Option<String>,
    pub status: Option<String>,
    pub manager_email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueItem {
    pub kind: ItemKind,
    pub account: SourceAccountKey,
    pub email: Option<String>,
    pub username: Option<String>,
    pub description: AccountDescription,
    pub bound_to: Option<Uuid>,
    pub candidates: Vec<Uuid>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResolutionRates {
    pub observed: usize,
    pub bound: usize,
    pub pending: usize,
    pub no_source_id: usize,
    pub no_evidence: usize,
    pub excluded: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Review {
    pub items: Vec<QueueItem>,
    pub rates: ResolutionRates,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceAccount {
    pub account: SourceAccountKey,
    pub email: Option<String>,
    pub emails: Vec<NormalizedEmail>,
    pub username: Option<String>,
    pub description: AccountDescription,
    pub is_closed: bool,
    pub states_binding_id: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceReach {
    Whole,
    Prefix,
}

#[must_use]
pub fn build(
    evidence: &[EvidenceAccount],
    reach: EvidenceReach,
    bindings: &HashMap<SourceAccountKey, KnownBinding>,
) -> Review {
    let claims = address_claims(
        evidence.iter().map(|e| (&e.account, e.emails.as_slice())),
        bindings,
    );
    let groups = unbound_groups(evidence, bindings);
    let active: Vec<&EvidenceAccount> = evidence.iter().filter(|e| !e.is_closed).collect();

    let mut by_email: HashMap<NormalizedEmail, Vec<&EvidenceAccount>> = HashMap::new();
    for &account in &active {
        if let Some(email) = account.email.as_deref().map(casefold_email) {
            by_email.entry(email).or_default().push(account);
        }
    }

    let mut items = Vec::new();
    let mut rates = ResolutionRates {
        observed: active.len(),
        ..ResolutionRates::default()
    };

    for &account in &active {
        match bindings.get(&account.account) {
            Some(binding) if binding.person_id == EXCLUDED_PERSON => rates.excluded += 1,
            Some(binding) => {
                rates.bound += 1;
                items.extend(unconfirmed_item(account, binding));
            }
            None if seeded_admin_person(&account.account, bindings).is_some() => {
                rates.pending += 1;
            }
            None if !has_matchable_evidence(account) => {
                rates.no_evidence += 1;
                items.push(item(ItemKind::NoEvidence, account, None, Vec::new()));
            }
            None => {
                match unbound_claim(account, &groups, &claims) {
                    Some(AddressClaim::Contested(persons)) => {
                        rates.pending += 1;
                        items.push(item(ItemKind::Contested, account, None, persons));
                    }

                    Some(AddressClaim::Person(person)) => {
                        rates.pending += 1;

                        // SAFETY: a prefix can hide a second claimant, so one claimant settles nothing.
                        match reach {
                            EvidenceReach::Whole => {}
                            EvidenceReach::Prefix => {
                                items.push(item(ItemKind::Contested, account, None, vec![person]));
                            }
                        }
                    }

                    None if account.states_binding_id => rates.pending += 1,

                    None => {
                        rates.no_source_id += 1;
                        items.push(item(ItemKind::NoSourceId, account, None, Vec::new()));
                    }
                }
            }
        }
    }

    items.extend(binding_conflicts(&by_email, bindings));

    items.sort_by(|a, b| {
        (
            a.kind.priority(),
            &a.account.source_type,
            a.account.source_id,
            &a.account.account_id,
        )
            .cmp(&(
                b.kind.priority(),
                &b.account.source_type,
                b.account.source_id,
                &b.account.account_id,
            ))
    });

    Review { items, rates }
}

#[derive(Debug, PartialEq, Eq)]
pub enum KindFilter {
    Any,
    Only(Vec<ItemKind>),
}

impl KindFilter {
    #[must_use]
    pub fn from_labels(labels: &[String]) -> Self {
        if labels.is_empty() {
            return Self::Any;
        }

        Self::Only(
            labels
                .iter()
                .filter_map(|label| ItemKind::from_label(label))
                .collect(),
        )
    }

    fn admits(&self, kind: ItemKind) -> bool {
        match self {
            Self::Any => true,
            Self::Only(kinds) => kinds.contains(&kind),
        }
    }
}

#[must_use]
pub fn narrow(items: Vec<QueueItem>, sources: &[String], kinds: &KindFilter) -> Vec<QueueItem> {
    items
        .into_iter()
        .filter(|item| {
            (sources.is_empty() || sources.contains(&item.account.source_type))
                && kinds.admits(item.kind)
        })
        .collect()
}

fn binding_conflicts(
    by_email: &HashMap<NormalizedEmail, Vec<&EvidenceAccount>>,
    bindings: &HashMap<SourceAccountKey, KnownBinding>,
) -> Vec<QueueItem> {
    let mut conflicts = Vec::new();

    for group in by_email.values() {
        let bound: Vec<KnownBinding> = group
            .iter()
            .filter_map(|a| bindings.get(&a.account).copied())
            .filter(|b| b.person_id != EXCLUDED_PERSON)
            .collect();

        let mut persons: Vec<Uuid> = bound.iter().map(|b| b.person_id).collect();
        persons.sort();
        persons.dedup();
        if persons.len() < 2 || bound.iter().any(KnownBinding::is_operator_authored) {
            continue;
        }

        for account in group {
            let bound_to = bindings.get(&account.account).map(|b| b.person_id);
            conflicts.push(item(
                ItemKind::BindingConflict,
                account,
                bound_to,
                persons.clone(),
            ));
        }
    }

    conflicts
}

fn has_matchable_evidence(account: &EvidenceAccount) -> bool {
    !account.emails.is_empty()
}

fn unbound_groups<'a>(
    evidence: &'a [EvidenceAccount],
    bindings: &HashMap<SourceAccountKey, KnownBinding>,
) -> HashMap<NormalizedEmail, Vec<&'a [NormalizedEmail]>> {
    let mut groups: HashMap<NormalizedEmail, Vec<&[NormalizedEmail]>> = HashMap::new();
    for account in evidence {
        if bindings.contains_key(&account.account)
            || seeded_admin_person(&account.account, bindings).is_some()
        {
            continue;
        }
        if let Some(key) = group_key(account.email.as_deref()) {
            groups.entry(key).or_default().push(&account.emails);
        }
    }
    groups
}

fn unbound_claim(
    account: &EvidenceAccount,
    groups: &HashMap<NormalizedEmail, Vec<&[NormalizedEmail]>>,
    claims: &HashMap<NormalizedEmail, AddressClaim>,
) -> Option<AddressClaim> {
    let group = group_key(account.email.as_deref()).and_then(|key| groups.get(&key));
    match group {
        Some(members) => group_claim(members.iter().copied(), claims),
        None => carried_claim(&account.emails, claims),
    }
}

#[must_use]
pub(crate) fn address_holder(
    addresses: &[NormalizedEmail],
    binding: Option<&KnownBinding>,
    claims: &HashMap<NormalizedEmail, AddressClaim>,
) -> Option<Uuid> {
    if binding.is_some() {
        return None;
    }

    match carried_claim(addresses, claims)? {
        AddressClaim::Person(person) => Some(person),
        AddressClaim::Contested(_) => None,
    }
}

fn unconfirmed_item(account: &EvidenceAccount, binding: &KnownBinding) -> Option<QueueItem> {
    if binding.is_operator_authored() {
        return None;
    }

    let kind = match binding.provenance {
        Provenance::Resolved => return None,
        Provenance::LoginBootstrap => ItemKind::ProvisionedAtLogin,
        Provenance::RosterMint => ItemKind::MintedFromRoster,
    };

    Some(item(
        kind,
        account,
        Some(binding.person_id),
        vec![binding.person_id],
    ))
}

fn item(
    kind: ItemKind,
    account: &EvidenceAccount,
    bound_to: Option<Uuid>,
    candidates: Vec<Uuid>,
) -> QueueItem {
    QueueItem {
        kind,
        account: account.account.clone(),
        email: account.email.clone(),
        username: account.username.clone(),
        description: account.description.clone(),
        bound_to,
        candidates,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::seed::Author;

    fn build(
        evidence: &[EvidenceAccount],
        bindings: &HashMap<SourceAccountKey, KnownBinding>,
    ) -> Review {
        super::build(evidence, EvidenceReach::Whole, bindings)
    }

    fn account(source_type: &str, id: &str) -> SourceAccountKey {
        SourceAccountKey {
            source_type: source_type.to_owned(),
            source_id: Uuid::from_u128(1),
            account_id: id.to_owned(),
        }
    }

    fn observed(source_type: &str, id: &str, email: Option<&str>) -> EvidenceAccount {
        EvidenceAccount {
            account: account(source_type, id),
            email: email.map(str::to_owned),
            emails: email.map(casefold_email).into_iter().collect(),
            username: None,
            description: AccountDescription::default(),
            is_closed: false,
            states_binding_id: true,
        }
    }

    fn carrying(source_type: &str, id: &str, emails: &[&str]) -> EvidenceAccount {
        EvidenceAccount {
            emails: emails.iter().copied().map(casefold_email).collect(),
            ..observed(source_type, id, emails.first().copied())
        }
    }

    fn without_source_id(source_type: &str, id: &str, email: Option<&str>) -> EvidenceAccount {
        EvidenceAccount {
            states_binding_id: false,
            ..observed(source_type, id, email)
        }
    }

    fn described(source_type: &str, id: &str, display_name: &str) -> EvidenceAccount {
        EvidenceAccount {
            description: AccountDescription {
                display_name: Some(display_name.to_owned()),
                job_title: Some("Engineer".to_owned()),
                ..AccountDescription::default()
            },
            ..observed(source_type, id, None)
        }
    }

    fn seed_bound(person: u128) -> KnownBinding {
        KnownBinding {
            person_id: Uuid::from_u128(person),
            author: Author::System,
            provenance: Provenance::Resolved,
        }
    }

    fn login_bound(person: u128) -> KnownBinding {
        KnownBinding {
            person_id: Uuid::from_u128(person),
            author: Author::System,
            provenance: Provenance::LoginBootstrap,
        }
    }

    fn operator_bound(person: u128) -> KnownBinding {
        KnownBinding {
            person_id: Uuid::from_u128(person),
            author: Author::Operator(Uuid::from_u128(0xAD_1119)),
            provenance: Provenance::Resolved,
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
    fn a_roster_mint_asks_the_operator_whose_person_it_is() {
        let mut bindings = HashMap::new();
        bindings.insert(account("bamboohr", "e-1"), roster_bound(7));

        let review = build(&[described("bamboohr", "e-1", "Sam Example")], &bindings);

        assert_eq!(review.items.len(), 1);
        assert_eq!(review.items[0].kind, ItemKind::MintedFromRoster);
        assert_eq!(review.items[0].bound_to, Some(Uuid::from_u128(7)));
        assert_eq!(
            review.items[0].candidates,
            vec![Uuid::from_u128(7)],
            "the minted person is the one being confirmed"
        );
        assert_eq!(
            review.items[0].description.display_name.as_deref(),
            Some("Sam Example")
        );
        assert_eq!(review.rates.bound, 1);
        assert_eq!(review.rates.no_evidence, 0, "bound, so not unmatched");
    }

    #[test]
    fn the_authorship_guard_outranks_any_provenance() {
        let mut bindings = HashMap::new();
        bindings.insert(
            account("bamboohr", "e-1"),
            KnownBinding {
                person_id: Uuid::from_u128(7),
                author: Author::Operator(Uuid::from_u128(0xAD_1119)),
                provenance: Provenance::RosterMint,
            },
        );

        let review = build(&[observed("bamboohr", "e-1", None)], &bindings);

        assert!(
            review.items.is_empty(),
            "a human has said whose it is; nothing left to ask"
        );
    }

    #[test]
    fn a_binding_the_resolver_matched_asks_nothing() {
        let mut bindings = HashMap::new();
        bindings.insert(account("bamboohr", "e-1"), seed_bound(7));

        let review = build(
            &[observed("bamboohr", "e-1", Some("sam@example.com"))],
            &bindings,
        );

        assert!(
            review.items.is_empty(),
            "an address is the evidence; there is nothing to confirm"
        );
    }

    #[test]
    fn the_queue_orders_the_operators_work_before_the_unanswerable() {
        let contested_a = observed("github", "gh-1", Some("shared@example.com"));
        let contested_b = observed("jira", "jr-1", Some("shared@example.com"));
        let newcomer = observed("slack", "slk-1", Some("shared@example.com"));
        let login = observed("github", "gh-9", None);
        let roster = observed("bamboohr", "e-1", None);
        let unbindable = without_source_id("gitlab", "gl-1", Some("solo@example.com"));
        let orphan = observed("zoom", "z-1", None);

        let mut bindings = HashMap::new();
        bindings.insert(contested_a.account.clone(), seed_bound(17));
        bindings.insert(contested_b.account.clone(), seed_bound(23));
        bindings.insert(login.account.clone(), login_bound(31));
        bindings.insert(roster.account.clone(), roster_bound(37));

        let review = build(
            &[
                contested_a,
                contested_b,
                newcomer,
                login,
                roster,
                unbindable,
                orphan,
            ],
            &bindings,
        );

        let kinds: Vec<ItemKind> = review.items.iter().map(|i| i.kind).collect();
        assert_eq!(
            kinds,
            vec![
                ItemKind::Contested,
                ItemKind::BindingConflict,
                ItemKind::BindingConflict,
                ItemKind::BindingConflict,
                ItemKind::ProvisionedAtLogin,
                ItemKind::MintedFromRoster,
                ItemKind::NoSourceId,
                ItemKind::NoEvidence,
            ],
        );
    }

    #[test]
    fn an_account_whose_source_states_no_id_is_queued_not_left_to_automation() {
        let review = build(
            &[without_source_id(
                "github-commit-email",
                "sam@corp.com",
                Some("sam@corp.com"),
            )],
            &HashMap::new(),
        );

        assert_eq!(review.items.len(), 1);
        assert_eq!(review.items[0].kind, ItemKind::NoSourceId);
        assert_eq!(review.rates.no_source_id, 1);
        assert_eq!(review.rates.pending, 0, "it is not waiting on automation");
    }

    #[test]
    fn a_source_stated_id_keeps_an_unbound_account_off_the_queue() {
        let review = build(
            &[observed("bamboohr", "e-1", Some("sam@corp.com"))],
            &HashMap::new(),
        );

        assert!(review.items.is_empty());
        assert_eq!(review.rates.pending, 1);
        assert_eq!(review.rates.no_source_id, 0);
    }

    #[test]
    fn an_id_less_account_whose_address_is_already_held_stays_with_automation() {
        let held = observed("bamboohr", "e-1", Some("sam@corp.com"));
        let claim = without_source_id("github-commit-email", "sam@corp.com", Some("sam@corp.com"));

        let mut bindings = HashMap::new();
        bindings.insert(held.account.clone(), seed_bound(17));

        let review = build(&[held, claim], &bindings);

        assert!(review.items.is_empty(), "got {:?}", review.items);
        assert_eq!(review.rates.no_source_id, 0);
        assert_eq!(review.rates.pending, 1, "the claim waits on the next run");
    }

    #[test]
    fn one_claimant_settles_an_address_only_when_the_evidence_is_whole() {
        for (reach, listed) in [(EvidenceReach::Whole, false), (EvidenceReach::Prefix, true)] {
            let held = observed("bamboohr", "e-1", Some("sam@example.com"));
            let newcomer = observed("github", "G1", Some("sam@example.com"));
            let mut bindings = HashMap::new();
            bindings.insert(held.account.clone(), seed_bound(17));

            let review = super::build(&[held, newcomer.clone()], reach, &bindings);

            let candidates: Vec<Vec<Uuid>> = review
                .items
                .iter()
                .filter(|i| i.kind == ItemKind::Contested && i.account == newcomer.account)
                .map(|i| i.candidates.clone())
                .collect();
            let expected = if listed {
                vec![vec![Uuid::from_u128(17)]]
            } else {
                Vec::new()
            };
            assert_eq!(candidates, expected, "wrong queue for: {reach:?}");
            assert_eq!(review.rates.pending, 1, "wrong rate for: {reach:?}");
        }
    }

    #[test]
    fn an_address_a_closed_bound_account_carried_keeps_its_account_with_automation() {
        let mut held = carrying(
            "directory",
            "U1",
            &["sam.new@example.com", "Sam@Example.com"],
        );
        held.is_closed = true;
        let claim = without_source_id(
            "github-commit-email",
            "sam@example.com",
            Some("sam@example.com"),
        );
        let mut bindings = HashMap::new();
        bindings.insert(held.account.clone(), seed_bound(17));

        let review = build(&[held, claim], &bindings);

        assert!(review.items.is_empty(), "got {:?}", review.items);
        assert_eq!(review.rates.no_source_id, 0);
        assert_eq!(review.rates.pending, 1);
    }

    #[test]
    fn a_newcomer_on_an_address_two_persons_carry_is_contested_though_neither_states_it_last() {
        let ann = carrying("directory", "U1", &["ann@example.com", "team@example.com"]);
        let bob = carrying("directory", "U2", &["bob@example.com", "team@example.com"]);
        let newcomer = observed("github", "G1", Some("team@example.com"));
        let mut bindings = HashMap::new();
        bindings.insert(ann.account.clone(), seed_bound(5));
        bindings.insert(bob.account.clone(), seed_bound(6));

        let review = build(&[ann, bob, newcomer.clone()], &bindings);

        let queued: Vec<(ItemKind, &[Uuid])> = review
            .items
            .iter()
            .filter(|i| i.account == newcomer.account)
            .map(|i| (i.kind, i.candidates.as_slice()))
            .collect();
        assert_eq!(
            queued,
            vec![(
                ItemKind::Contested,
                [Uuid::from_u128(5), Uuid::from_u128(6)].as_slice()
            )]
        );
        assert_eq!(review.rates.pending, 1);
    }

    #[test]
    fn an_address_only_an_excluded_account_carries_is_held_by_nobody() {
        let bot = observed("github", "gh-bot", Some("bot@example.com"));
        let claim = without_source_id(
            "github-commit-email",
            "bot@example.com",
            Some("bot@example.com"),
        );
        let mut bindings = HashMap::new();
        bindings.insert(
            bot.account.clone(),
            KnownBinding {
                person_id: EXCLUDED_PERSON,
                author: Author::Operator(Uuid::from_u128(0xAD_1119)),
                provenance: Provenance::Resolved,
            },
        );

        let review = build(&[bot, claim], &bindings);

        assert_eq!(review.items.len(), 1);
        assert_eq!(review.items[0].kind, ItemKind::NoSourceId);
    }

    #[test]
    fn a_contested_address_outranks_a_missing_source_id() {
        let a = observed("github", "gh-1", Some("shared@example.com"));
        let b = observed("jira", "jr-1", Some("shared@example.com"));
        let claim = without_source_id(
            "github-commit-email",
            "shared@example.com",
            Some("shared@example.com"),
        );

        let mut bindings = HashMap::new();
        bindings.insert(a.account.clone(), seed_bound(17));
        bindings.insert(b.account.clone(), seed_bound(23));

        let review = build(&[a, b, claim.clone()], &bindings);

        let claim_items: Vec<ItemKind> = review
            .items
            .iter()
            .filter(|i| i.account == claim.account)
            .map(|i| i.kind)
            .collect();
        assert!(
            claim_items.contains(&ItemKind::Contested),
            "expected the contested kind for the claim-only account, got {claim_items:?}"
        );
        assert_eq!(review.rates.no_source_id, 0);
    }

    #[test]
    fn accounts_without_identity_evidence_are_surfaced_not_hidden() {
        let review = build(&[observed("jira", "jr-1", None)], &HashMap::new());

        assert_eq!(review.items.len(), 1);
        assert_eq!(review.items[0].kind, ItemKind::NoEvidence);
        assert_eq!(review.rates.no_evidence, 1);
        assert_eq!(review.rates.observed, 1);
    }

    #[test]
    fn a_username_only_account_is_surfaced_because_nothing_can_match_it() {
        let mut orphan = observed("github", "gh-1", None);
        orphan.username = Some("octocat".to_owned());

        let review = build(&[orphan], &HashMap::new());

        assert_eq!(review.items.len(), 1);
        assert_eq!(review.items[0].kind, ItemKind::NoEvidence);
        assert_eq!(review.items[0].username.as_deref(), Some("octocat"));
        assert_eq!(review.rates.no_evidence, 1);
        assert_eq!(review.rates.pending, 0);
    }

    #[test]
    fn a_no_evidence_item_carries_what_the_source_says_the_account_is() {
        let review = build(&[described("bamboohr", "921", "Ann Lee")], &HashMap::new());

        assert_eq!(review.items[0].kind, ItemKind::NoEvidence);
        assert_eq!(
            review.items[0].description.display_name.as_deref(),
            Some("Ann Lee")
        );
        assert_eq!(
            review.items[0].description.job_title.as_deref(),
            Some("Engineer")
        );
    }

    #[test]
    fn an_unbound_account_is_contested_when_two_persons_carry_its_address_whoever_bound_them() {
        let anna = observed("github", "gh-1", Some("team@example.com"));
        let boris = observed("jira", "jr-1", Some("team@example.com"));
        let newcomer = observed("slack", "slk-1", Some("TEAM@example.com"));
        let bindings = HashMap::from([
            (anna.account.clone(), seed_bound(5)),
            (boris.account.clone(), operator_bound(6)),
        ]);

        let review = build(&[anna, boris, newcomer.clone()], &bindings);

        let contested: Vec<(SourceAccountKey, Vec<Uuid>)> = review
            .items
            .iter()
            .filter(|i| i.kind == ItemKind::Contested)
            .map(|i| (i.account.clone(), i.candidates.clone()))
            .collect();
        assert_eq!(
            contested,
            vec![(
                newcomer.account,
                vec![Uuid::from_u128(5), Uuid::from_u128(6)]
            )]
        );
        assert_eq!(
            (review.rates.bound, review.rates.pending),
            (2, 1),
            "the newcomer waits on the seed"
        );
    }

    #[test]
    fn operator_settled_divergence_is_not_a_conflict() {
        let anna = observed("github", "gh-1", Some("team@example.com"));
        let boris = observed("jira", "jr-1", Some("team@example.com"));
        let mut bindings = HashMap::new();
        bindings.insert(anna.account.clone(), seed_bound(5));
        bindings.insert(boris.account.clone(), operator_bound(6));

        let review = build(&[anna, boris], &bindings);

        assert!(
            !review
                .items
                .iter()
                .any(|i| i.kind == ItemKind::BindingConflict),
            "a human already settled this split"
        );
    }

    #[test]
    fn a_conflict_row_names_the_person_holding_that_account() {
        let mut bindings = HashMap::new();
        bindings.insert(account("hr", "1"), seed_bound(1));
        bindings.insert(account("chat", "2"), seed_bound(2));

        let review = build(
            &[
                observed("hr", "1", Some("a@example.com")),
                observed("chat", "2", Some("a@example.com")),
            ],
            &bindings,
        );

        let hr: Vec<&QueueItem> = review
            .items
            .iter()
            .filter(|i| i.account.source_type == "hr")
            .collect();

        assert_eq!(hr.len(), 1, "one row for the hr account");
        assert_eq!(hr[0].kind, ItemKind::BindingConflict);
        assert_eq!(hr[0].bound_to, Some(Uuid::from_u128(1)));
        assert_eq!(hr[0].candidates.len(), 2, "both sides stay listed");
    }

    #[test]
    fn a_login_minted_binding_waits_for_a_human_to_say_whose_it_is() {
        let mut bindings = HashMap::new();
        bindings.insert(account("github", "gh-1"), login_bound(7));

        let review = build(&[observed("github", "gh-1", None)], &bindings);

        assert_eq!(review.items.len(), 1);
        assert_eq!(review.items[0].kind, ItemKind::ProvisionedAtLogin);
        assert_eq!(review.items[0].bound_to, Some(Uuid::from_u128(7)));
        assert_eq!(
            review.items[0].candidates,
            vec![Uuid::from_u128(7)],
            "the minted person is the one being confirmed"
        );
        assert_eq!(review.rates.bound, 1);
        assert_eq!(review.rates.no_evidence, 0, "bound, so not unmatched");
    }

    #[test]
    fn an_operator_decision_retires_the_login_mint() {
        let mut bindings = HashMap::new();
        bindings.insert(
            account("github", "gh-1"),
            KnownBinding {
                person_id: Uuid::from_u128(7),
                author: Author::Operator(Uuid::from_u128(99)),
                provenance: Provenance::LoginBootstrap,
            },
        );

        let review = build(&[observed("github", "gh-1", None)], &bindings);

        assert!(
            review.items.is_empty(),
            "a human has said whose it is; nothing left to ask"
        );
    }

    #[test]
    fn an_unbound_queue_item_is_bound_to_nobody() {
        let review = build(&[observed("jira", "jr-1", None)], &HashMap::new());

        assert_eq!(review.items[0].bound_to, None);
    }

    #[test]
    fn all_seed_divergence_surfaces_as_a_binding_conflict() {
        let a = observed("github", "gh-1", Some("legacy@example.com"));
        let b = observed("jira", "jr-1", Some("legacy@example.com"));
        let mut bindings = HashMap::new();
        bindings.insert(a.account.clone(), seed_bound(17));
        bindings.insert(b.account.clone(), seed_bound(23));

        let review = build(&[a, b], &bindings);

        let conflicts: Vec<&QueueItem> = review
            .items
            .iter()
            .filter(|i| i.kind == ItemKind::BindingConflict)
            .collect();
        assert_eq!(conflicts.len(), 2, "both accounts of the group are shown");
        assert_eq!(
            conflicts[0].candidates,
            vec![Uuid::from_u128(17), Uuid::from_u128(23)]
        );
    }

    #[test]
    fn queue_order_is_stable_across_builds() {
        let a = observed("github", "gh-1", Some("legacy@example.com"));
        let b = observed("jira", "jr-1", Some("legacy@example.com"));
        let orphan = observed("slack", "slk-9", None);
        let mut bindings = HashMap::new();
        bindings.insert(a.account.clone(), seed_bound(17));
        bindings.insert(b.account.clone(), seed_bound(23));

        let first = build(&[a.clone(), b.clone(), orphan.clone()], &bindings);
        let again = build(&[orphan, b, a], &bindings);

        assert_eq!(
            first.items, again.items,
            "input order must not change what the operator sees"
        );
    }

    #[test]
    fn closed_accounts_leave_the_queue() {
        let mut closed = observed("github", "gh-9", None);
        closed.is_closed = true;

        let review = build(&[closed], &HashMap::new());

        assert!(
            review.items.is_empty(),
            "a closed account needs no decision"
        );
        assert_eq!(review.rates.observed, 0);
    }

    #[test]
    fn excluded_accounts_are_counted_but_never_shown() {
        let bot = observed("github", "gh-bot", Some("ci@example.com"));
        let mut bindings = HashMap::new();
        bindings.insert(
            bot.account.clone(),
            KnownBinding {
                person_id: EXCLUDED_PERSON,
                author: Author::Operator(Uuid::from_u128(0xAD_1119)),
                provenance: Provenance::Resolved,
            },
        );

        let review = build(&[bot], &bindings);

        assert!(review.items.is_empty());
        assert_eq!(review.rates.excluded, 1);
        assert_eq!(review.rates.bound, 0, "excluded is its own state");
    }

    fn queued(kind: ItemKind, source: &str, account_id: &str) -> QueueItem {
        QueueItem {
            kind,
            account: SourceAccountKey {
                source_type: source.to_owned(),
                source_id: Uuid::from_u128(1),
                account_id: account_id.to_owned(),
            },
            email: None,
            username: None,
            description: AccountDescription::default(),
            bound_to: None,
            candidates: Vec::new(),
        }
    }

    fn ids(items: &[QueueItem]) -> Vec<&str> {
        items
            .iter()
            .map(|i| i.account.account_id.as_str())
            .collect()
    }

    fn labels(raw: &[&str]) -> Vec<String> {
        raw.iter().map(|s| (*s).to_owned()).collect()
    }

    fn sample_queue() -> Vec<QueueItem> {
        vec![
            queued(ItemKind::BindingConflict, "gitlab", "x-1"),
            queued(ItemKind::Contested, "gitlab", "c-1"),
            queued(ItemKind::NoEvidence, "gitlab", "e-1"),
            queued(ItemKind::NoEvidence, "github", "e-2"),
            queued(ItemKind::NoSourceId, "hr", "n-1"),
        ]
    }

    #[test]
    fn narrowing_keeps_queue_order_and_applies_both_filters() {
        for (case, sources, kinds, expected) in [
            (
                "no filter keeps everything",
                labels(&[]),
                KindFilter::Any,
                vec!["x-1", "c-1", "e-1", "e-2", "n-1"],
            ),
            (
                "sources only",
                labels(&["gitlab", "hr"]),
                KindFilter::Any,
                vec!["x-1", "c-1", "e-1", "n-1"],
            ),
            (
                "a known kind keeps only its items",
                labels(&[]),
                KindFilter::from_labels(&labels(&["no_evidence"])),
                vec!["e-1", "e-2"],
            ),
            (
                "several kinds",
                labels(&[]),
                KindFilter::from_labels(&labels(&["contested", "no_source_id"])),
                vec!["c-1", "n-1"],
            ),
            (
                "unknown kinds only match nothing",
                labels(&[]),
                KindFilter::from_labels(&labels(&["nope"])),
                vec![],
            ),
            (
                "an unknown kind beside a known one keeps the known one",
                labels(&[]),
                KindFilter::from_labels(&labels(&["nope", "contested"])),
                vec!["c-1"],
            ),
            (
                "sources and kinds together",
                labels(&["gitlab"]),
                KindFilter::from_labels(&labels(&["no_evidence"])),
                vec!["e-1"],
            ),
            (
                "an unknown source matches nothing",
                labels(&["nope"]),
                KindFilter::Any,
                vec![],
            ),
        ] {
            let kept = narrow(sample_queue(), &sources, &kinds);

            assert_eq!(ids(&kept), expected, "wrong items for: {case}");
        }
    }

    #[test]
    fn no_kind_labels_is_no_filter_while_unknown_labels_is_an_empty_one() {
        assert_eq!(KindFilter::from_labels(&[]), KindFilter::Any);
        assert_eq!(
            KindFilter::from_labels(&labels(&["nope"])),
            KindFilter::Only(Vec::new())
        );
    }

    #[test]
    fn every_kind_label_round_trips() {
        for kind in ItemKind::ALL {
            assert_eq!(ItemKind::from_label(kind.label()), Some(kind));
        }
        assert_eq!(ItemKind::from_label("nope"), None);
        assert_eq!(ItemKind::from_label("Contested"), None);
    }

    #[test]
    fn every_queue_kind_has_the_wire_label_its_consumers_switch_on() {
        for (kind, expected) in [
            (ItemKind::Contested, "contested"),
            (ItemKind::BindingConflict, "binding_conflict"),
            (ItemKind::ProvisionedAtLogin, "provisioned_at_login"),
            (ItemKind::MintedFromRoster, "minted_from_roster"),
            (ItemKind::NoSourceId, "no_source_id"),
            (ItemKind::NoEvidence, "no_evidence"),
        ] {
            assert_eq!(kind.label(), expected, "wrong label for {kind:?}");
        }
        assert_eq!(ItemKind::ALL.len(), 6);
    }

    const ANN: u128 = 0xA1;
    const BOB: u128 = 0xB0;

    type Entries = Vec<(ItemKind, Vec<Uuid>)>;

    fn queued_beside_ann_and_bob(
        reach: EvidenceReach,
        accounts: &[EvidenceAccount],
    ) -> (Vec<Entries>, usize) {
        let ann = observed("directory", "D1", Some("ann@example.com"));
        let bob = observed("directory", "D2", Some("bob@example.com"));
        let bindings = HashMap::from([
            (ann.account.clone(), seed_bound(ANN)),
            (bob.account.clone(), seed_bound(BOB)),
        ]);
        let mut evidence = vec![ann, bob];
        evidence.extend_from_slice(accounts);

        let review = super::build(&evidence, reach, &bindings);

        let entries = accounts
            .iter()
            .map(|account| {
                review
                    .items
                    .iter()
                    .filter(|i| i.account == account.account)
                    .map(|i| (i.kind, i.candidates.clone()))
                    .collect()
            })
            .collect();
        (entries, review.rates.pending)
    }

    fn contested(persons: &[u128]) -> Entries {
        vec![(
            ItemKind::Contested,
            persons.iter().copied().map(Uuid::from_u128).collect(),
        )]
    }

    #[test]
    fn an_unbound_account_is_queued_by_every_address_it_carries() {
        let cases = [
            (
                "an older address names a person, whole evidence",
                EvidenceReach::Whole,
                carrying("gitlab", "G1", &["noreply@example.com", "ann@example.com"]),
                (Vec::new(), 1),
            ),
            (
                "an older address names a person, a prefix of the evidence",
                EvidenceReach::Prefix,
                carrying("gitlab", "G1", &["noreply@example.com", "ann@example.com"]),
                (contested(&[ANN]), 1),
            ),
            (
                "an older address of an account without an id names a person",
                EvidenceReach::Whole,
                EvidenceAccount {
                    states_binding_id: false,
                    ..carrying("gitlab", "G1", &["noreply@example.com", "ann@example.com"])
                },
                (Vec::new(), 1),
            ),
            (
                "no current address, a carried one names a person",
                EvidenceReach::Whole,
                EvidenceAccount {
                    email: None,
                    ..carrying("gitlab", "G1", &["ann@example.com"])
                },
                (Vec::new(), 1),
            ),
            (
                "the addresses name two persons",
                EvidenceReach::Whole,
                carrying("gitlab", "G1", &["ann@example.com", "bob@example.com"]),
                (contested(&[ANN, BOB]), 1),
            ),
            (
                "no address names a person",
                EvidenceReach::Whole,
                carrying("gitlab", "G1", &["noreply@example.com", "old@example.com"]),
                (Vec::new(), 1),
            ),
        ];

        let queued: Vec<(&str, (Entries, usize))> = cases
            .iter()
            .map(|(case, reach, account, _)| {
                let (mut entries, pending) =
                    queued_beside_ann_and_bob(*reach, std::slice::from_ref(account));
                (*case, (entries.remove(0), pending))
            })
            .collect();

        let expected: Vec<(&str, (Entries, usize))> = cases
            .into_iter()
            .map(|(case, _, _, entry)| (case, entry))
            .collect();
        assert_eq!(queued, expected, "(items, pending) per case");
    }

    #[test]
    fn a_group_of_unbound_accounts_is_contested_unless_each_names_the_same_person() {
        let cases = [
            (
                "one account names a person, the others only share its current address",
                vec![
                    carrying("gitlab", "G1", &["team@example.com", "ann@example.com"]),
                    observed("jira", "J1", Some("team@example.com")),
                    without_source_id("gitlab-commit-email", "C1", Some("team@example.com")),
                ],
                (
                    vec![contested(&[ANN]), contested(&[ANN]), contested(&[ANN])],
                    3,
                ),
            ),
            (
                "each account names the same person",
                vec![
                    carrying("gitlab", "G1", &["team@example.com", "ann@example.com"]),
                    carrying("jira", "J1", &["team@example.com", "ann@example.com"]),
                ],
                (vec![Vec::new(), Vec::new()], 2),
            ),
            (
                "the accounts name two persons",
                vec![
                    carrying("gitlab", "G1", &["team@example.com", "ann@example.com"]),
                    carrying("jira", "J1", &["team@example.com", "bob@example.com"]),
                ],
                (vec![contested(&[ANN, BOB]), contested(&[ANN, BOB])], 2),
            ),
            (
                "one account is contested, the other names a person",
                vec![
                    carrying(
                        "gitlab",
                        "G1",
                        &["team@example.com", "ann@example.com", "bob@example.com"],
                    ),
                    carrying("jira", "J1", &["team@example.com", "ann@example.com"]),
                ],
                (vec![contested(&[ANN, BOB]), contested(&[ANN, BOB])], 2),
            ),
            (
                "a closed account only shares the current address",
                vec![
                    carrying("gitlab", "G1", &["team@example.com", "ann@example.com"]),
                    EvidenceAccount {
                        is_closed: true,
                        ..observed("jira", "J1", Some("team@example.com"))
                    },
                ],
                (vec![contested(&[ANN]), Vec::new()], 1),
            ),
            (
                "no account names a person",
                vec![
                    carrying("gitlab", "G1", &["team@example.com", "old@example.com"]),
                    carrying("jira", "J1", &["team@example.com"]),
                ],
                (vec![Vec::new(), Vec::new()], 2),
            ),
        ];

        let queued: Vec<(&str, (Vec<Entries>, usize))> = cases
            .iter()
            .map(|(case, accounts, _)| {
                (
                    *case,
                    queued_beside_ann_and_bob(EvidenceReach::Whole, accounts),
                )
            })
            .collect();

        let expected: Vec<(&str, (Vec<Entries>, usize))> = cases
            .into_iter()
            .map(|(case, _, entries)| (case, entries))
            .collect();
        assert_eq!(queued, expected, "(items per account, pending) per case");
    }

    #[test]
    fn the_address_holder_is_the_one_person_that_the_addresses_of_an_account_name() {
        let ann = carrying("directory", "U1", &["ann@example.com", "team@example.com"]);
        let bob = carrying(
            "directory",
            "U2",
            &["bob@example.com", "team@example.com", "ops@example.com"],
        );
        let decided = carrying("chat", "C1", &["ops@example.com"]);
        let bot = carrying("github", "gh-bot", &["bot@example.com"]);
        let excluded = KnownBinding {
            person_id: EXCLUDED_PERSON,
            author: Author::System,
            provenance: Provenance::Resolved,
        };
        let bindings = HashMap::from([
            (ann.account.clone(), seed_bound(5)),
            (bob.account.clone(), seed_bound(6)),
            (decided.account.clone(), operator_bound(8)),
            (bot.account.clone(), excluded),
        ]);
        let carriers = [ann, bob, decided, bot];
        let claims = address_claims(
            carriers.iter().map(|c| (&c.account, c.emails.as_slice())),
            &bindings,
        );
        let bound = seed_bound(9);

        for (case, addresses, binding, expected) in [
            (
                "unbound, one person carries its address",
                &["bob@example.com"][..],
                None,
                Some(Uuid::from_u128(6)),
            ),
            (
                "an older address names one person",
                &["carol@example.com", "bob@example.com"],
                None,
                Some(Uuid::from_u128(6)),
            ),
            (
                "an operator decision beside an automatic carrier",
                &["ops@example.com"],
                None,
                None,
            ),
            ("a contested address", &["team@example.com"], None, None),
            (
                "the addresses name two persons",
                &["ann@example.com", "bob@example.com"],
                None,
                None,
            ),
            ("bound", &["bob@example.com"], Some(&bound), None),
            (
                "bound to the excluded person",
                &["bob@example.com"],
                Some(&excluded),
                None,
            ),
            (
                "only an excluded account carries it",
                &["bot@example.com"],
                None,
                None,
            ),
            ("no address", &[], None, None),
            ("nobody carries it", &["carol@example.com"], None, None),
        ] {
            let addresses: Vec<NormalizedEmail> =
                addresses.iter().copied().map(casefold_email).collect();
            assert_eq!(
                address_holder(&addresses, binding, &claims),
                expected,
                "wrong holder for: {case}"
            );
        }
    }

    fn seeded_admin(source_type: &str, id: &str) -> SourceAccountKey {
        SourceAccountKey {
            source_id: crate::domain::tenant_admin_seed::TENANT_ADMIN_SEED_SOURCE_ID,
            ..account(source_type, id)
        }
    }

    #[test]
    fn an_account_of_a_seeded_admin_waits_for_the_seed_even_with_no_address() {
        let bindings = HashMap::from([(seeded_admin("ms-entra", "oid-1"), seed_bound(7))]);

        let review = build(&[observed("ms-entra", "oid-1", None)], &bindings);

        assert!(review.items.is_empty(), "the seed links it; nothing to ask");
        assert_eq!(review.rates.pending, 1);
        assert_eq!(review.rates.no_evidence, 0);
    }

    #[test]
    fn the_address_of_a_seeded_admin_account_claims_like_the_seed() {
        let bindings = HashMap::from([
            (seeded_admin("ms-entra", "oid-1"), seed_bound(7)),
            (account("slack", "U1"), seed_bound(9)),
        ]);

        let review = build(
            &[
                observed("ms-entra", "oid-1", Some("admin@example.com")),
                observed("slack", "U1", Some("admin@example.com")),
                observed("github", "gh-1", Some("admin@example.com")),
            ],
            &bindings,
        );

        let contested: Vec<(&str, &[Uuid])> = review
            .items
            .iter()
            .map(|i| (i.account.account_id.as_str(), i.candidates.as_slice()))
            .collect();
        assert_eq!(
            contested,
            vec![("gh-1", &[Uuid::from_u128(7), Uuid::from_u128(9)][..])],
            "the seed finds the address contested, so the queue must too"
        );
        assert_eq!(review.items[0].kind, ItemKind::Contested);
    }

    #[test]
    fn a_sibling_of_a_seeded_admin_account_claims_only_with_its_own_addresses() {
        let bindings = HashMap::from([
            (seeded_admin("ms-entra", "oid-1"), seed_bound(7)),
            (account("slack", "U1"), seed_bound(9)),
        ]);

        let review = build(
            &[
                carrying(
                    "ms-entra",
                    "oid-1",
                    &["admin@example.com", "old@example.com"],
                ),
                observed("slack", "U1", Some("old@example.com")),
                observed("github", "gh-1", Some("admin@example.com")),
            ],
            &bindings,
        );

        assert!(
            review.items.is_empty(),
            "the seed links the admin account first, so the sibling claims only admin@example.com: {:?}",
            review.items
        );
        assert_eq!(review.rates.pending, 2);
    }
}
