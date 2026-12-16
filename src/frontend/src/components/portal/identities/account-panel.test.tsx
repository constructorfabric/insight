// @vitest-environment jsdom
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";
import type { AccountMatch, PersonSummary } from "@/api/identity-client";
import type { SequenceReport } from "@/lib/identities/use-correction-sequence";

import { AccountPanel } from "./account-panel";

const hooks = vi.hoisted(() => ({
  owned: 2,
  bindingAsked: [] as unknown[],
}));

vi.mock("@/queries/identity-resolution", () => ({
  usePersonAccounts: (personId: string | null) => ({
    data: personId ? { person_id: personId, accounts: Array.from({ length: hooks.owned }) } : undefined,
  }),
  useAccountBinding: (ref: unknown) => {
    hooks.bindingAsked.push(ref);
    return { data: undefined, isLoading: true, isError: false, refetch: vi.fn() };
  },
}));

vi.mock("@/components/portal/identities/person-combobox", () => ({
  PersonCombobox: ({
    exclude,
    value,
    onPick,
    onRevert,
  }: {
    exclude: readonly PersonSummary[];
    value?: PersonSummary | null;
    onPick: (person: PersonSummary) => void;
    onRevert?: () => void;
  }) => (
    <>
      <button
        type="button"
        data-exclude={exclude.map((person) => person.person_id).join(",")}
        onClick={() => onPick(DAN)}
      >
        Pick Dan Ito
      </button>
      <p>staged: {value?.display_name ?? "nobody"}</p>
      {onRevert ? (
        <button type="button" onClick={onRevert}>
          Undo the pick
        </button>
      ) : null}
    </>
  ),
}));

const BOB: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000b0",
  display_name: "Bob Park",
};
const CAROL: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000c0",
  display_name: "Carol Chen",
};
const DAN: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000d0",
  display_name: "Dan Ito",
};

function account(over: Partial<AccountMatch> = {}): AccountMatch {
  return {
    source: "github",
    source_id: "s1",
    account_id: "dev-1",
    email: "ann@example.com",
    username: "annlee",
    display_name: null,
    person: null,
    excluded: false,
    bound_by_operator: false,
    address_holder: null,
    ...over,
  };
}

const CLEAN: SequenceReport = {
  outcome: { applied: 1, already_decided: 0, items: [] },
  failure: null,
};

function renderPanel(subject: AccountMatch) {
  const onDecide = vi.fn().mockResolvedValue(CLEAN);
  render(<AccountPanel account={subject} running={false} onDecide={onDecide} />);
  return onDecide;
}

const decided = (subject: AccountMatch) => [
  { ...subject, bound_to: subject.person?.person_id ?? null },
];

const suggestions = () =>
  within(screen.getByRole("list", { name: "Suggested people" })).getAllByRole("listitem");
const notAPerson = () => userEvent.click(screen.getByRole("button", { name: "Not a person" }));
const separate = async () => {
  await userEvent.click(screen.getByRole("button", { name: "Make a separate person" }));
};

beforeEach(() => {
  hooks.owned = 2;
  hooks.bindingAsked = [];
});

describe("AccountPanel", () => {
  it.each([
    ["the person an admin set", account({ person: BOB, bound_by_operator: true }), "Bob Park", "assigned by an admin"],
    ["the person set automatically", account({ person: BOB }), "Bob Park", "assigned by Insight"],
    ["no person", account(), "No person has this account.", null],
    ["not a person", account({ excluded: true }), "This account is marked as not a person.", null],
  ])("says who has the account now: %s", (_case, subject, holder, mark) => {
    renderPanel(subject);

    const section = screen.getByText("Assigned to").parentElement as HTMLElement;
    expect(section).toHaveTextContent(holder);
    if (mark) expect(section).toHaveTextContent(mark);
  });

  it("suggests the person who has the email and assigns to them in one click", async () => {
    const subject = account({ address_holder: CAROL });
    const onDecide = renderPanel(subject);

    const [card] = suggestions();
    expect(card).toHaveTextContent("Carol Chen");
    expect(card).toHaveTextContent("Has this email");
    await userEvent.click(within(card!).getByRole("button", { name: "Assign" }));

    expect(onDecide).toHaveBeenCalledWith(decided(subject), { kind: "assign", person: CAROL });
  });

  it("does not suggest the person who has the account already", () => {
    renderPanel(account({ person: CAROL, address_holder: CAROL }));

    expect(screen.queryByRole("list", { name: "Suggested people" })).not.toBeInTheDocument();
  });

  it.each([
    ["no person", "Assign to", account()],
    ["a person", "Someone else", account({ person: BOB })],
  ])("labels the picker of an account with %s as %s", (_case, label, subject) => {
    renderPanel(subject);

    expect(screen.getByText(label)).toBeInTheDocument();
    expect(screen.queryByText(label === "Assign to" ? "Someone else" : "Assign to")).not.toBeInTheDocument();
  });

  it("keeps a person picked under Someone else in the picker, and assigns them only on its Assign", async () => {
    const subject = account({ person: BOB, address_holder: CAROL });
    const onDecide = renderPanel(subject);
    const picker = screen.getByRole("button", { name: "Pick Dan Ito" });
    expect(picker.dataset.exclude).toBe([BOB.person_id, CAROL.person_id].join(","));
    expect(within(screen.getByText("Someone else").parentElement!).getByRole("button", { name: "Assign" })).toBeDisabled();

    await userEvent.click(picker);

    expect(screen.getByText("staged: Dan Ito")).toBeInTheDocument();
    expect(suggestions().map((card) => card.textContent)).toEqual(["CCCarol ChenHas this emailAssign"]);
    expect(onDecide).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Assign Dan Ito" }));
    await userEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Assign" }));
    expect(onDecide).toHaveBeenCalledWith(decided(subject), { kind: "assign", person: DAN });
  });

  it("drops the pick when the admin undoes it", async () => {
    renderPanel(account());

    await userEvent.click(screen.getByRole("button", { name: "Pick Dan Ito" }));
    await userEvent.click(screen.getByRole("button", { name: "Undo the pick" }));

    expect(screen.getByText("staged: nobody")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Assign" })).toBeDisabled();
  });

  it("confirms the person Insight assigned with the decision the table's Confirm sends", async () => {
    const subject = account({ person: BOB });
    const onDecide = renderPanel(subject);

    await userEvent.click(within(screen.getByText("Assigned to").parentElement!).getByRole("button", { name: "Confirm" }));

    expect(onDecide).toHaveBeenCalledWith(decided(subject), { kind: "keep", person: BOB });
  });

  it.each([
    ["an admin set the person", account({ person: BOB, bound_by_operator: true })],
    ["nobody holds the account", account()],
  ])("offers no Confirm when %s", (_case, subject) => {
    renderPanel(subject);

    expect(screen.queryByRole("button", { name: "Confirm" })).not.toBeInTheDocument();
  });

  it("keeps the focus in the drawer once Confirm leaves", async () => {
    const onDecide = vi.fn().mockResolvedValue(CLEAN);
    const panel = (subject: AccountMatch) => (
      <div role="dialog" tabIndex={-1} aria-label="Account">
        <AccountPanel account={subject} running={false} onDecide={onDecide} />
      </div>
    );
    const { rerender } = render(panel(account({ person: BOB })));

    await userEvent.click(screen.getByRole("button", { name: "Confirm" }));
    rerender(panel(account({ person: BOB, bound_by_operator: true })));

    await waitFor(() => expect(screen.getByRole("dialog", { name: "Account" })).toHaveFocus());
  });

  it("asks before it takes the account from its person, naming that person", async () => {
    const subject = account({ person: BOB, address_holder: CAROL });
    const onDecide = renderPanel(subject);

    await userEvent.click(within(suggestions()[0]!).getByRole("button", { name: "Assign" }));
    const confirm = within(screen.getByRole("alertdialog", { name: "Assign ann@example.com (github) to Carol Chen?" }));
    expect(confirm.getByText("Bob Park holds this account today. It moves to Carol Chen.")).toBeInTheDocument();
    expect(onDecide).not.toHaveBeenCalled();

    await userEvent.click(confirm.getByRole("button", { name: "Assign" }));
    expect(onDecide).toHaveBeenCalledWith(decided(subject), { kind: "assign", person: CAROL });
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });

  it.each([
    ["the account leaves its person", account({ address_holder: CAROL })],
    ["the account moves to another person", account({ person: DAN, address_holder: CAROL })],
  ])("closes the confirm for good when %s while it is open", async (_case, changed) => {
    const subject = account({ person: BOB, address_holder: CAROL });
    const onDecide = vi.fn().mockResolvedValue(CLEAN);
    const panel = (shown: AccountMatch) => <AccountPanel account={shown} running={false} onDecide={onDecide} />;
    const view = render(panel(subject));

    await userEvent.click(within(suggestions()[0]!).getByRole("button", { name: "Assign" }));
    expect(screen.getByRole("alertdialog", { name: "Assign ann@example.com (github) to Carol Chen?" })).toBeInTheDocument();

    view.rerender(panel(changed));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    view.rerender(panel(subject));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(onDecide).not.toHaveBeenCalled();
  });

  it.each([
    ["Not a person", notAPerson, "Mark ann@example.com (github) as not a person?", "This account stays out of the metrics of every person.", "Mark as not a person", { kind: "not_a_person" }, "You can assign it to a person later."],
    ["Make a separate person", separate, "Make ann@example.com (github) a separate person?", "Insight creates a new person for this account.", "Make a separate person", { kind: "separate" }, "You can assign it to a person later."],
  ] as const)(
    "asks before %s for an account with no person, naming the result",
    async (_case, press, title, result, confirmLabel, decision, final) => {
      const subject = account();
      const onDecide = renderPanel(subject);

      await press();
      const confirm = within(screen.getByRole("alertdialog", { name: title }));
      expect(confirm.getByText(`${result} ${final}`)).toBeInTheDocument();
      expect(onDecide).not.toHaveBeenCalled();

      await userEvent.click(confirm.getByRole("button", { name: confirmLabel }));
      expect(onDecide).toHaveBeenCalledWith(decided(subject), decision);
    },
  );

  it.each([
    ["Not a person", notAPerson, "Mark ann@example.com (github) as not a person?", "This account stays out of the metrics of every person.", "Mark as not a person", { kind: "not_a_person" }, "You can assign it to a person later."],
    ["Make a separate person", separate, "Make ann@example.com (github) a separate person?", "Insight creates a new person for this account.", "Make a separate person", { kind: "separate" }, "You can assign it to a person later."],
  ] as const)(
    "asks before %s takes the account from its person, naming that person and the result",
    async (_case, press, title, result, confirmLabel, decision, final) => {
      const subject = account({ person: BOB });
      const onDecide = renderPanel(subject);

      await press();
      const confirm = within(screen.getByRole("alertdialog", { name: title }));
      expect(confirm.getByText(`${result} Bob Park holds this account today. ${final}`)).toBeInTheDocument();
      expect(onDecide).not.toHaveBeenCalled();

      await userEvent.click(confirm.getByRole("button", { name: confirmLabel }));
      expect(onDecide).toHaveBeenCalledWith(decided(subject), decision);
      expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    },
  );

  it("offers no Not a person for an account that is already not a person", () => {
    renderPanel(account({ excluded: true }));

    expect(screen.queryByRole("button", { name: "Not a person" })).not.toBeInTheDocument();
  });

  it("offers no separate person for the only account of its person", () => {
    hooks.owned = 1;
    renderPanel(account({ person: BOB }));

    expect(screen.queryByRole("button", { name: "Make a separate person" })).not.toBeInTheDocument();
  });

  it("reads the history at once", () => {
    renderPanel(account());

    expect(screen.getByText("History")).toBeInTheDocument();
    expect(hooks.bindingAsked).toContainEqual(expect.objectContaining({ account_id: "dev-1" }));
  });

  it("shows why a decision stopped", async () => {
    const onDecide = vi.fn().mockResolvedValue({
      outcome: { applied: 0, already_decided: 0, items: [] },
      failure: "The account is locked.",
    });
    render(<AccountPanel account={account()} running={false} onDecide={onDecide} />);

    await userEvent.click(screen.getByRole("button", { name: "Not a person" }));
    await userEvent.click(screen.getByRole("button", { name: "Mark as not a person" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("The account is locked.");
  });

  it("locks every decision while one runs", () => {
    render(
      <AccountPanel
        account={account({ address_holder: CAROL })}
        running
        onDecide={vi.fn()}
      />,
    );

    for (const name of ["Assign", "Not a person"]) {
      expect(within(screen.getByText("Other decisions").parentElement!).queryByRole("button", { name }) ?? within(suggestions()[0]!).getByRole("button", { name })).toBeDisabled();
    }
  });
});
