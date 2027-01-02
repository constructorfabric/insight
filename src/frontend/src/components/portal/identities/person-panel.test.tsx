// @vitest-environment jsdom
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";
import type { AccountMatch, PersonAccountEntry, PersonSummary } from "@/api/identity-client";
import type { SequenceReport } from "@/lib/identities/use-correction-sequence";

const hooks = vi.hoisted(() => ({
  accounts: {
    data: undefined as { person_id: string; accounts: PersonAccountEntry[] } | undefined,
    isLoading: false,
    isError: false,
    refetch: vi.fn(),
  },
  excludeKeys: [] as string[],
  picked: undefined as unknown as AccountMatch,
  binding: { data: undefined as { person_id: string | null } | undefined },
  readBinding: vi.fn(),
  found: [] as PersonSummary[],
}));

vi.mock("@/queries/identity-resolution", () => ({
  MAX_SEARCH_CHARS: 200,
  usePersonAccounts: () => hooks.accounts,
  useAccountBinding: () => hooks.binding,
  useReadAccountBinding: () => hooks.readBinding,
  usePersonList: () => ({ data: { pages: [{ items: hooks.found }] }, isLoading: false }),
}));
vi.mock("@/components/portal/identities/admin-role-control", () => ({
  AdminRoleControl: ({ personId, name }: { personId: string; name: string }) => (
    <span title={name}>admin control {personId}</span>
  ),
}));
vi.mock("@/components/portal/identities/account-picker", () => ({
  AccountPicker: ({
    ref,
    excludeKeys,
    disabled,
    placeholder,
    onPick,
  }: {
    ref?: React.Ref<HTMLInputElement>;
    excludeKeys: string[];
    disabled: boolean;
    placeholder: string;
    onPick: (account: AccountMatch) => void;
  }) => {
    hooks.excludeKeys = excludeKeys;
    return (
      <>
        <p>{placeholder}</p>
        <input ref={ref} aria-label="Account search" />
        <button type="button" disabled={disabled} onClick={() => onPick(hooks.picked)}>
          Pick the zoom account
        </button>
      </>
    );
  },
}));
vi.mock("@/components/portal/identities/person-combobox", () => ({
  PersonCombobox: ({
    suggested,
    hint,
    onPick,
  }: {
    suggested: readonly { person: PersonSummary }[];
    hint?: string;
    onPick: (person: PersonSummary) => void;
  }) => (
    <>
      <p>suggested: {suggested.map(({ person }) => person.display_name).join(", ")}</p>
      {hint ? <p>{hint}</p> : null}
      <button type="button" onClick={() => onPick(DAN)}>
        Pick Dan Ito
      </button>
    </>
  ),
}));
vi.mock("@/components/portal/identities/merge-dialog", () => ({
  MergeDialog: ({
    people,
    onMerged,
  }: {
    people: readonly PersonSummary[];
    onMerged: (kept: PersonSummary) => void;
  }) => (
    <div role="dialog">
      merge {people.map((person) => person.display_name).join(" and ")}
      <button type="button" onClick={() => onMerged(people[1]!)}>
        Keep the second
      </button>
    </div>
  ),
}));

import { PersonPanel } from "./person-panel";

const ANN: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000a0",
  display_name: "Ann Lee",
  status: "terminated",
};
const BOB: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000b0",
  display_name: "Bob Park",
};
const DAN: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000d0",
  display_name: "Dan Ito",
};

function entry(over: Partial<PersonAccountEntry> = {}): PersonAccountEntry {
  return {
    source: "github",
    source_id: "s1",
    account_id: "ann-gh",
    email: "ann@example.com",
    username: null,
    bound_by_operator: false,
    ...over,
  };
}

const GH = entry();
const GL = entry({ source: "gitlab", account_id: "ann-gl", bound_by_operator: true });
const ZOOM: AccountMatch = {
  source: "zoom",
  source_id: "s2",
  account_id: "zm-9",
  username: "annlee",
  person: BOB,
  bound_by_operator: false,
};

const CLEAN: SequenceReport = {
  outcome: { applied: 1, already_decided: 0, items: [] },
  failure: null,
};

function renderPanel(over: Partial<Parameters<typeof PersonPanel>[0]> = {}) {
  const props = {
    person: ANN,
    running: false,
    onDecide: vi.fn().mockResolvedValue(CLEAN),
    onMerged: vi.fn(),
    ...over,
  };
  const view = render(<PersonPanel {...props} />);
  return { ...props, rerender: () => view.rerender(<PersonPanel {...props} />) };
}

const held = (account: PersonAccountEntry) => ({ ...account, bound_to: ANN.person_id });

async function act(label: string, item: RegExp) {
  await userEvent.click(screen.getByRole("button", { name: `Actions for ${label}` }));
  await userEvent.click(await screen.findByRole("menuitem", { name: item }));
}

beforeEach(() => {
  hooks.accounts.data = { person_id: ANN.person_id, accounts: [GH, GL] };
  hooks.accounts.isLoading = false;
  hooks.accounts.isError = false;
  hooks.accounts.refetch.mockReset();
  hooks.excludeKeys = [];
  hooks.picked = ZOOM;
  hooks.binding.data = undefined;
  hooks.readBinding.mockReset();
  hooks.readBinding.mockImplementation(async () => {
    const holder = hooks.picked.person;
    return {
      person_id: holder?.person_id ?? null,
      history: holder ? [{ person_id: holder.person_id, person: holder }] : [],
    };
  });
  hooks.found = [];
});

describe("PersonPanel", () => {
  it("shows the marks and the admin role control, and copies the person ID without printing it", async () => {
    const user = userEvent.setup();
    renderPanel();

    expect(screen.getByText("terminated")).toBeInTheDocument();
    expect(screen.getByText(`admin control ${ANN.person_id}`)).toBeInTheDocument();
    expect(screen.queryByText(ANN.person_id)).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Copy person ID" }));

    expect(await navigator.clipboard.readText()).toBe(ANN.person_id);
  });

  it("puts the accounts first, the role next, Merge under Other decisions, and Copy person ID last", () => {
    renderPanel();

    const order = [
      screen.getByRole("list"),
      screen.getByText(`admin control ${ANN.person_id}`),
      screen.getByText("Other decisions"),
      screen.getByRole("button", { name: "Merge with another person" }),
      screen.getByRole("button", { name: "Copy person ID" }),
    ];
    for (const [before, after] of order.slice(1).map((each, index) => [order[index]!, each] as const)) {
      expect(before.compareDocumentPosition(after) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    }
  });

  it("lists each account and marks only the ones an admin assigned", () => {
    renderPanel();

    const lines = within(screen.getByRole("list")).getAllByRole("listitem");
    expect(lines.map((line) => line.textContent)).toEqual([
      "github · ann-ghann@example.comHistory",
      "gitlab · ann-glann@example.comassigned by an adminHistory",
    ]);
    expect(screen.getByText("Accounts · 2")).toBeInTheDocument();
  });

  it.each([
    {
      item: /^not a person$/i,
      title: "Mark ann@example.com (github) as not a person?",
      result: "This account stays out of the metrics of every person.",
      final: "You can assign it to a person later.",
      button: "Mark as not a person",
      decision: { kind: "not_a_person" } as const,
    },
    {
      item: /make a separate person/i,
      title: "Make ann@example.com (github) a separate person?",
      result: "Insight creates a new person for this account.",
      final: "You can assign it to a person later.",
      button: "Make a separate person",
      decision: { kind: "separate" } as const,
    },
  ])("asks before $decision.kind takes an account from the person", async (c) => {
    const { onDecide } = renderPanel();

    await act("github · ann-gh", c.item);
    const confirm = screen.getByRole("alertdialog", { name: c.title });
    expect(confirm).toHaveTextContent(`${c.result} Ann Lee holds this account today. ${c.final}`);
    expect(onDecide).not.toHaveBeenCalled();

    await userEvent.click(within(confirm).getByRole("button", { name: c.button }));

    expect(onDecide).toHaveBeenCalledWith([held(GH)], c.decision);
  });

  it("offers no separate person for the only account", async () => {
    hooks.accounts.data = { person_id: ANN.person_id, accounts: [GH] };
    renderPanel();

    await userEvent.click(screen.getByRole("button", { name: "Actions for github · ann-gh" }));

    expect(await screen.findByRole("menuitem", { name: /not a person/i })).toBeInTheDocument();
    expect(screen.queryByRole("menuitem", { name: /make a separate person/i })).not.toBeInTheDocument();
  });

  it("assigns an account, named with its source, to someone else after a person search and a confirm", async () => {
    const { onDecide } = renderPanel();

    await act("github · ann-gh", /assign to someone else/i);
    const pick = screen.getByRole("dialog", { name: "Assign ann@example.com (github) to someone else" });
    await userEvent.click(within(pick).getByRole("button", { name: "Pick Dan Ito" }));
    const confirm = screen.getByRole("alertdialog", { name: "Assign ann@example.com (github) to Dan Ito?" });
    expect(confirm).toHaveTextContent("Ann Lee holds this account today. It moves to Dan Ito.");
    expect(onDecide).not.toHaveBeenCalled();

    await userEvent.click(within(confirm).getByRole("button", { name: "Assign" }));

    expect(onDecide).toHaveBeenCalledWith([held(GH)], { kind: "assign", person: DAN });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });

  it("names the person of the drawer by job title when the account goes to a person of the same name", async () => {
    const twin = { ...ANN, display_name: "Dan Ito", job_title: "Designer" };
    renderPanel({ person: twin });

    await act("github · ann-gh", /assign to someone else/i);
    await userEvent.click(screen.getByRole("button", { name: "Pick Dan Ito" }));

    expect(screen.getByRole("alertdialog")).toHaveTextContent("Dan Ito (Designer) holds this account today. It moves to Dan Ito.");
  });

  it("opens the history of an account from its line, as the review drawer does", async () => {
    hooks.binding.data = {
      person_id: ANN.person_id,
      history: [
        {
          person_id: ANN.person_id,
          person: ANN,
          author_person_id: BOB.person_id,
          author: BOB,
          by_operator: true,
          recorded_at: "2026-01-02T10:00:00Z",
        },
      ],
    } as typeof hooks.binding.data;
    renderPanel();
    expect(screen.queryByText(/Bob Park/)).not.toBeInTheDocument();

    await userEvent.click(screen.getAllByRole("button", { name: "History" })[0]!);

    expect(screen.getByText(/Bob Park/)).toBeInTheDocument();
  });

  it.each([
    ["by name and job title", { job_title: " Designer " }, "Ann Lee (Designer)"],
    ["by name alone when the person has no job title", {}, "Ann Lee"],
  ])("names the person of the admin role %s", (_case, over, shown) => {
    renderPanel({ person: { ...ANN, ...over } });

    expect(screen.getByText(`admin control ${ANN.person_id}`)).toHaveAttribute("title", shown);
  });

  it("names the holder from the search result when the binding history has no name for it", async () => {
    hooks.readBinding.mockResolvedValue({ person_id: BOB.person_id, history: [{ person_id: BOB.person_id }] });
    renderPanel();

    await userEvent.click(screen.getByRole("button", { name: "Pick the zoom account" }));

    expect(screen.getByRole("alertdialog")).toHaveTextContent("Bob Park holds this account today. It moves to Ann Lee.");
  });

  it.each([
    ["the next account's actions", [GH, GL], [GL], () => screen.getByRole("button", { name: "Actions for gitlab · ann-gl" })],
    ["the account search when no account is left", [GH], [], () => screen.getByRole("textbox", { name: "Account search" })],
  ])("moves the focus to %s once an account goes to someone else", async (_case, before, after, target) => {
    hooks.accounts.data = { person_id: ANN.person_id, accounts: before };
    const { rerender } = renderPanel();

    await act("github · ann-gh", /assign to someone else/i);
    await userEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Pick Dan Ito" }));
    await userEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Assign" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    hooks.accounts.data = { person_id: ANN.person_id, accounts: after };
    rerender();

    await waitFor(() => expect(target()).toHaveFocus());
  });

  it.each([
    ["on a control the admin moved to", CLEAN, () => screen.getByRole("button", { name: "Copy person ID" }).focus(), () => screen.getByRole("button", { name: "Copy person ID" })],
    ["where it is when the decision applied nothing", { ...CLEAN, outcome: { ...CLEAN.outcome, applied: 0 } }, () => {}, () => document.body],
  ])("leaves the focus %s when the account leaves later", async (_case, report, moveFocus, target) => {
    const { rerender } = renderPanel({ onDecide: vi.fn().mockResolvedValue(report) });

    await act("github · ann-gh", /assign to someone else/i);
    await userEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Pick Dan Ito" }));
    await userEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Assign" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    (document.activeElement as HTMLElement | null)?.blur();
    moveFocus();
    hooks.accounts.data = { person_id: ANN.person_id, accounts: [GL] };
    rerender();

    expect(target()).toHaveFocus();
  });

  it("asks before it takes an account from another person, and keeps owned accounts out of the search", async () => {
    const { onDecide } = renderPanel();
    expect(hooks.excludeKeys).toEqual(["github:s1:ann-gh", "gitlab:s1:ann-gl"]);

    await userEvent.click(screen.getByRole("button", { name: "Pick the zoom account" }));
    const confirm = screen.getByRole("alertdialog", { name: "Assign annlee (zoom) to Ann Lee?" });
    expect(confirm).toHaveTextContent("Bob Park holds this account today. It moves to Ann Lee.");
    expect(onDecide).not.toHaveBeenCalled();

    await userEvent.click(within(confirm).getByRole("button", { name: "Assign" }));

    expect(onDecide).toHaveBeenCalledWith([{ ...ZOOM, bound_to: BOB.person_id }], {
      kind: "assign",
      person: ANN,
    });
  });

  it("closes an account's confirm for good when the account leaves the person while it is open", async () => {
    const { onDecide, rerender } = renderPanel();
    await act("github · ann-gh", /^not a person$/i);
    expect(screen.getByRole("alertdialog", { name: "Mark ann@example.com (github) as not a person?" })).toBeInTheDocument();

    hooks.accounts.data = { person_id: ANN.person_id, accounts: [GL] };
    rerender();
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();

    hooks.accounts.data = { person_id: ANN.person_id, accounts: [GH, GL] };
    rerender();
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(onDecide).not.toHaveBeenCalled();
  });

  it("closes the confirm of an added account when it moves to someone else while it is open", async () => {
    const { onDecide, rerender } = renderPanel();
    await userEvent.click(screen.getByRole("button", { name: "Pick the zoom account" }));
    hooks.binding.data = { person_id: BOB.person_id };
    rerender();
    expect(screen.getByRole("alertdialog", { name: "Assign annlee (zoom) to Ann Lee?" })).toBeInTheDocument();

    hooks.binding.data = { person_id: DAN.person_id };
    rerender();

    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(onDecide).not.toHaveBeenCalled();
  });

  it("assigns nothing when the confirm is cancelled", async () => {
    const { onDecide } = renderPanel();

    await userEvent.click(screen.getByRole("button", { name: "Pick the zoom account" }));
    await userEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Cancel" }));

    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(onDecide).not.toHaveBeenCalled();
  });

  it("adds an account that belongs to nobody in one pick", async () => {
    hooks.picked = { ...ZOOM, person: null };
    const { onDecide } = renderPanel();

    await userEvent.click(screen.getByRole("button", { name: "Pick the zoom account" }));

    await waitFor(() =>
      expect(onDecide).toHaveBeenCalledWith([{ ...ZOOM, person: null, bound_to: null }], {
        kind: "assign",
        person: ANN,
      }),
    );
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });

  it("asks before it adds an account the search showed as free that someone holds now", async () => {
    hooks.picked = { ...ZOOM, person: null };
    hooks.readBinding.mockResolvedValue({ person_id: BOB.person_id, history: [{ person_id: BOB.person_id, person: BOB }] });
    const { onDecide } = renderPanel();

    await userEvent.click(screen.getByRole("button", { name: "Pick the zoom account" }));

    const confirm = await screen.findByRole("alertdialog", { name: "Assign annlee (zoom) to Ann Lee?" });
    expect(confirm).toHaveTextContent("Bob Park holds this account today. It moves to Ann Lee.");
    expect(onDecide).not.toHaveBeenCalled();
  });

  it.each([
    ["an account that belongs to nobody", null, null],
    ["an account someone holds, after the confirm", BOB, "Assign"],
    ["an account someone holds, after a cancel", BOB, "Cancel"],
  ])("returns the focus to the account search after adding %s", async (_case, holder, press) => {
    hooks.picked = { ...ZOOM, person: holder };
    const { onDecide } = renderPanel();

    await userEvent.click(screen.getByRole("button", { name: "Pick the zoom account" }));
    if (press) await userEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: press }));

    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    expect(onDecide).toHaveBeenCalledTimes(press === "Cancel" ? 0 : 1);
    expect(screen.getByRole("textbox", { name: "Account search" })).toHaveFocus();
  });

  it("adds nothing and says why when it cannot read who holds the account", async () => {
    hooks.picked = { ...ZOOM, person: null };
    hooks.readBinding.mockRejectedValue(new Error("offline"));
    const { onDecide } = renderPanel();

    await userEvent.click(screen.getByRole("button", { name: "Pick the zoom account" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("Insight did not read who holds this account. Try again.");
    expect(onDecide).not.toHaveBeenCalled();
  });

  it("merges with a person found by search and reports whom the merge kept", async () => {
    const { onMerged } = renderPanel();

    await userEvent.click(screen.getByRole("button", { name: "Merge with another person" }));
    await userEvent.click(
      within(screen.getByRole("dialog", { name: "Merge Ann Lee with another person" })).getByRole(
        "button",
        { name: "Pick Dan Ito" },
      ),
    );
    const merge = screen.getByRole("dialog");
    expect(merge).toHaveTextContent("merge Ann Lee and Dan Ito");

    await userEvent.click(within(merge).getByRole("button", { name: "Keep the second" }));
    expect(onMerged).toHaveBeenCalledWith(DAN);
  });

  it("suggests the other people who share the name or the email for a merge", async () => {
    hooks.found = [
      ANN,
      { person_id: "01900000-0000-7000-8000-0000000000a1", display_name: "ann lee" },
      { person_id: "01900000-0000-7000-8000-0000000000a2", display_name: "A. Lee", email: "ANN@example.com" },
      { person_id: "01900000-0000-7000-8000-0000000000a3", display_name: "Ann Leeds" },
    ];
    renderPanel({ person: { ...ANN, email: "ann@example.com" } });

    await userEvent.click(screen.getByRole("button", { name: "Merge with another person" }));

    const pick = within(screen.getByRole("dialog", { name: "Merge Ann Lee with another person" }));
    expect(pick.getByText("suggested: ann lee, A. Lee")).toBeInTheDocument();
  });

  it("says in the merge picker when no other person shares the name or the email", async () => {
    hooks.found = [ANN];
    renderPanel();

    await userEvent.click(screen.getByRole("button", { name: "Merge with another person" }));

    expect(
      within(screen.getByRole("dialog", { name: "Merge Ann Lee with another person" })).getByText(
        "No other person has this name or email. Search by name or email.",
      ),
    ).toBeInTheDocument();
  });

  it("asks for an email, a name or a source in the account search, never an id", () => {
    renderPanel();

    expect(screen.getByText("Search by email, name or source")).toBeInTheDocument();
  });

  it("says when the person has no accounts", () => {
    hooks.accounts.data = { person_id: ANN.person_id, accounts: [] };
    renderPanel();

    expect(screen.getByText("This person has no accounts.")).toBeInTheDocument();
  });

  it("offers a retry when the accounts do not load", async () => {
    hooks.accounts.isError = true;
    hooks.accounts.data = undefined;
    renderPanel();

    await userEvent.click(screen.getByRole("button", { name: /retry/i }));

    expect(hooks.accounts.refetch).toHaveBeenCalledOnce();
  });

  it("locks the account actions and the merge while a decision runs", () => {
    renderPanel({ running: true });

    expect(screen.getByRole("button", { name: "Actions for github · ann-gh" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Merge with another person" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Pick the zoom account" })).toBeDisabled();
  });

  it("shows why a decision stopped", async () => {
    renderPanel({
      onDecide: vi.fn().mockResolvedValue({
        outcome: { applied: 0, already_decided: 0, items: [] },
        failure: "The account is locked.",
      }),
    });

    await act("github · ann-gh", /^not a person$/i);
    await userEvent.click(screen.getByRole("button", { name: "Mark as not a person" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("The account is locked.");
  });
});
