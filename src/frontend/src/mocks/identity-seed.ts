import type { BindingHistoryEntry, PersonSummary } from "@/api/identity-client";

import { PEOPLE } from "./registry";

const GITHUB = "01900000-0000-7000-8000-00000000aa01";
const GITLAB = "01900000-0000-7000-8000-00000000aa02";
const HR = "01900000-0000-7000-8000-00000000aa03";
const COMMIT_EMAIL = "01900000-0000-7000-8000-00000000aa04";
export const AUTOMATION = "00000000-0000-0000-0000-000000000000";
const SEEDED_AT = "2026-08-14T06:30:00.000000";

export interface MockAccount {
  source: string;
  source_id: string;
  account_id: string;
  email: string | null;
  username: string | null;
  display_name?: string | null;
  job_title?: string | null;
  department?: string | null;
  status?: string | null;
  manager_email?: string | null;
  person_id: string | null;
  excluded: boolean;
  review: string | null;
  candidates: string[];
  history: BindingHistoryEntry[];
}

const [carol, bob, alice, david] = PEOPLE;
export const ADMIN = carol?.person_id ?? AUTOMATION;

const EXTRA_PEOPLE: PersonSummary[] = [
  {
    person_id: "01900000-0000-7000-8000-0000000000d0",
    display_name: "Ravi Menon",
    job_title: "Facilities Lead",
    provisional: true,
  },
  {
    person_id: "01900000-0000-7000-8000-0000000000d1",
    display_name: "Jordan Blake",
    email: "jordan.blake@example.com",
    provisional: true,
  },
  {
    person_id: "01900000-0000-7000-8000-0000000000d2",
    display_name: "Alice Kim",
    email: "alice.kim@example.com",
    job_title: "Contractor",
  },
];
const [ravi, jordan, aliceTwin] = EXTRA_PEOPLE;

export interface RosterFacts {
  department: string;
  supervisor_person_id: string | null;
}

const EXTRA_FACTS: ReadonlyMap<string, RosterFacts> = new Map([
  [ravi?.person_id ?? "", { department: "Operations", supervisor_person_id: carol?.person_id ?? null }],
  [jordan?.person_id ?? "", { department: "Engineering", supervisor_person_id: bob?.person_id ?? null }],
  [aliceTwin?.person_id ?? "", { department: "Engineering", supervisor_person_id: bob?.person_id ?? null }],
]);

export function rosterFacts(personId: string): RosterFacts | undefined {
  return PEOPLE.find((person) => person.person_id === personId) ?? EXTRA_FACTS.get(personId);
}

export function rosterPeople(): Map<string, PersonSummary> {
  const people = new Map<string, PersonSummary>();
  for (const person of PEOPLE) {
    people.set(person.person_id, {
      person_id: person.person_id,
      email: person.email,
      display_name: person.name,
      job_title: person.role,
    });
  }
  for (const person of EXTRA_PEOPLE) people.set(person.person_id, person);
  return people;
}

function seeded(personId: string, reason: string): BindingHistoryEntry[] {
  return [
    {
      person_id: personId,
      author_person_id: AUTOMATION,
      by_operator: false,
      reason,
      recorded_at: SEEDED_AT,
    },
  ];
}

function account(
  over: Partial<MockAccount> & Pick<MockAccount, "source" | "source_id" | "account_id">,
): MockAccount {
  const person = over.person_id ?? null;
  return {
    email: null,
    username: null,
    person_id: person,
    excluded: false,
    review: null,
    candidates: [],
    history: person ? seeded(person, "auto-seed-link") : [],
    ...over,
  };
}

function bot(source: "github" | "gitlab", name: string): MockAccount {
  return account({
    source,
    source_id: source === "github" ? GITHUB : GITLAB,
    account_id: name,
    username: name,
    review: "no_evidence",
  });
}

export function initialAccounts(): MockAccount[] {
  const id = (person: (typeof PEOPLE)[number] | PersonSummary | undefined) =>
    person?.person_id ?? AUTOMATION;
  const rostered = PEOPLE.map((person, index) =>
    account({
      source: index % 2 === 0 ? "github" : "gitlab",
      source_id: index % 2 === 0 ? GITHUB : GITLAB,
      account_id: `acct-${index + 1}`,
      email: person.email,
      display_name: person.name,
      person_id: person.person_id,
    }),
  );
  const contested = [id(bob), id(carol)];

  return [
    ...rostered,
    account({
      source: "github",
      source_id: GITHUB,
      account_id: "dev-42",
      email: "dev42@example.com",
      username: "dev42",
      review: "contested",
      candidates: contested,
    }),
    account({
      source: "gitlab",
      source_id: GITLAB,
      account_id: "dev42",
      email: "dev42@example.com",
      username: "dev42",
      review: "contested",
      candidates: contested,
    }),
    account({
      source: "gitlab-commit-email",
      source_id: COMMIT_EMAIL,
      account_id: "dev42@example.com",
      email: "dev42@example.com",
      review: "contested",
      candidates: contested,
    }),
    account({
      source: "gitlab",
      source_id: GITLAB,
      account_id: "shared-ci",
      email: "shared.ci@example.com",
      username: "shared-ci",
      review: "contested",
      candidates: [id(alice), id(carol)],
    }),
    account({
      source: "gitlab",
      source_id: GITLAB,
      account_id: "a.kim",
      email: "alice.kim@example.com",
      person_id: id(alice),
      review: "binding_conflict",
      candidates: [id(alice), id(aliceTwin)],
    }),
    account({
      source: "github",
      source_id: GITHUB,
      account_id: "new-joiner",
      email: "jordan.blake@example.com",
      username: "new-joiner",
      person_id: id(jordan),
      history: seeded(id(jordan), "login-bootstrap"),
      review: "provisioned_at_login",
      candidates: [id(jordan)],
    }),
    account({
      source: "hr",
      source_id: HR,
      account_id: "874",
      display_name: "Ravi Menon",
      job_title: "Facilities Lead",
      department: "Operations",
      status: "Active",
      manager_email: carol?.email ?? null,
      person_id: id(ravi),
      history: seeded(id(ravi), "roster-mint"),
      review: "minted_from_roster",
      candidates: [id(ravi)],
    }),
    account({
      source: "hr",
      source_id: HR,
      account_id: "921",
      display_name: "Nadia Orlov",
      job_title: "Office Manager",
      department: "Operations",
      status: "Inactive",
      manager_email: carol?.email ?? null,
      review: "no_evidence",
    }),
    account({
      source: "hr",
      source_id: HR,
      account_id: "1042",
      email: "alice.kim@example.com",
      display_name: "Alice Kim",
      job_title: "Contractor",
      department: "Engineering",
      status: "Active",
      person_id: id(aliceTwin),
      history: seeded(id(aliceTwin), "roster-mint"),
    }),
    account({
      source: "gitlab",
      source_id: GITLAB,
      account_id: "pm.lee",
      email: "pm.lee@example.com",
      review: "no_source_id",
    }),
    account({
      source: "gitlab-commit-email",
      source_id: COMMIT_EMAIL,
      account_id: david?.email ?? "david.liu@example.com",
      email: david?.email ?? "david.liu@example.com",
    }),
    bot("github", "ci-bot-7"),
    bot("github", "release-bot"),
    bot("github", "dependabot-mirror"),
    bot("gitlab", "build-agent"),
    bot("gitlab", "deploy-bot"),
    bot("gitlab", "renovate-runner"),
    account({
      source: "github",
      source_id: GITHUB,
      account_id: "ci-runner-3",
      username: "ci-runner-3",
      excluded: true,
      history: [
        {
          person_id: AUTOMATION,
          author_person_id: ADMIN,
          by_operator: true,
          reason: "operator-exclude",
          recorded_at: SEEDED_AT,
        },
      ],
    }),
  ];
}
