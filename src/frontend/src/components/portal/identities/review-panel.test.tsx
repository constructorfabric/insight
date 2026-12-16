// @vitest-environment jsdom
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";
import type { AttentionItem, CorrectionResponse, PersonSummary } from "@/api/identity-client";
import type { SequenceReport } from "@/lib/identities/use-correction-sequence";
import { reviewRows, type ReviewRow } from "@/lib/identities/review-rows";

import { ReviewPanel } from "./review-panel";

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
    label,
    value,
    onPick,
  }: {
    label: string;
    value: PersonSummary | null;
    onPick: (person: PersonSummary) => void;
  }) => (
    <>
      <p>
        {label}: {value?.display_name ?? "nobody"}
      </p>
      <button type="button" onClick={() => onPick(DAN)}>
        Pick Dan Ito
      </button>
    </>
  ),
}));

vi.mock("@/components/portal/identities/merge-dialog", () => ({
  MergeDialog: ({ people }: { people: readonly PersonSummary[] }) => (
    <div role="dialog">merge {people.map((person) => person.display_name).join(", ")}</div>
  ),
}));

const BOB: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000b0",
  display_name: "Bob Park",
  job_title: "Engineer",
};
const CAROL: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000c0",
  display_name: "Carol Chen",
};
const DAN: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000d0",
  display_name: "Dan Ito",
};

function item(over: Partial<AttentionItem>): AttentionItem {
  return {
    kind: "contested",
    source: "github",
    source_id: "s1",
    account_id: "dev-1",
    email: "ann@example.com",
    username: null,
    candidates: [BOB, CAROL],
    ...over,
  };
}

function rowOf(items: AttentionItem[]): ReviewRow {
  const [row] = reviewRows(items);
  if (!row) throw new Error("no row");
  return row;
}

const CLEAN: SequenceReport = {
  outcome: { applied: 1, already_decided: 0, items: [] },
  failure: null,
};

function renderPanel(row: ReviewRow, over: Partial<Parameters<typeof ReviewPanel>[0]> = {}) {
  const onDecide = vi.fn().mockResolvedValue(CLEAN);
  render(<ReviewPanel row={row} running={false} onDecide={onDecide} {...over} />);
  return onDecide;
}

const suggestions = () =>
  within(screen.getByRole("list", { name: "Suggested people" })).getAllByRole("listitem");
const confirmWith = (name: string) =>
  userEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name }));

const TWO_ACCOUNTS = [
  item({ account_id: "dev-1" }),
  item({ account_id: "ann-k", source: "gitlab" }),
];

beforeEach(() => {
  hooks.owned = 2;
  hooks.bindingAsked = [];
});

describe("ReviewPanel", () => {
  it("says why the row needs review", () => {
    renderPanel(rowOf(TWO_ACCOUNTS));

    expect(
      screen.getByText("Two or more people have this email. Choose whose accounts these are."),
    ).toBeInTheDocument();
  });

  it("assigns every account of the row to a suggested person in one click", async () => {
    const onDecide = renderPanel(rowOf(TWO_ACCOUNTS));

    const card = suggestions().find((each) => each.textContent?.includes("Carol Chen"));
    await userEvent.click(within(card!).getByRole("button", { name: "Assign 2 accounts" }));

    expect(onDecide).toHaveBeenCalledWith(TWO_ACCOUNTS, { kind: "assign", person: CAROL });
  });

  it("decides only the accounts that stay ticked, and the buttons count them", async () => {
    const onDecide = renderPanel(rowOf(TWO_ACCOUNTS));

    const first = screen.getByRole("checkbox", { name: "Include github · dev-1 in the decision" });
    const second = screen.getByRole("checkbox", { name: "Include gitlab · ann-k in the decision" });
    await userEvent.click(first);
    expect(first).not.toBeChecked();
    expect(second).toBeChecked();

    expect(within(screen.getByRole("list", { name: "Suggested people" })).getAllByRole("button", { name: "Assign" })).toHaveLength(2);
    await userEvent.click(screen.getByRole("button", { name: "Not a person" }));
    expect(screen.getByRole("alertdialog", { name: "Mark ann@example.com (gitlab) as not a person?" })).toBeInTheDocument();
    await confirmWith("Mark as not a person");
    expect(onDecide).toHaveBeenCalledWith([TWO_ACCOUNTS[1]], { kind: "not_a_person" });
  });

  it("offers no tick to leave out the only account, so no decision counts 0 accounts", () => {
    renderPanel(rowOf([item({})]));

    expect(screen.queryByRole("checkbox")).not.toBeInTheDocument();
    expect(within(screen.getByRole("list", { name: "Suggested people" })).getAllByRole("button", { name: "Assign" })).toHaveLength(2);
  });

  it("offers no decision once every account is unticked", async () => {
    renderPanel(rowOf(TWO_ACCOUNTS));

    for (const box of screen.getAllByRole("checkbox", { name: /^include/i })) {
      await userEvent.click(box);
    }

    expect(screen.getByText("Select at least one account to decide.")).toBeInTheDocument();
    for (const name of [/^assign/i, /^not a person/i]) {
      for (const button of screen.getAllByRole("button", { name })) expect(button).toBeDisabled();
    }
  });

  it("never decides an account the admin unticked, even when a refetch leaves it alone in the row", async () => {
    const onDecide = vi.fn().mockResolvedValue(CLEAN);
    const view = render(<ReviewPanel row={rowOf(TWO_ACCOUNTS)} running={false} onDecide={onDecide} />);
    await userEvent.click(screen.getByRole("checkbox", { name: "Include github · dev-1 in the decision" }));

    view.rerender(<ReviewPanel row={rowOf([TWO_ACCOUNTS[0]!])} running={false} onDecide={onDecide} />);

    const box = screen.getByRole("checkbox", { name: "Include github · dev-1 in the decision" });
    expect(box).not.toBeChecked();
    expect(screen.getByText("Select at least one account to decide.")).toBeInTheDocument();
    for (const name of [/^assign/i, /^not a person/i]) {
      for (const button of screen.getAllByRole("button", { name })) expect(button).toBeDisabled();
    }
    expect(onDecide).not.toHaveBeenCalled();

    await userEvent.click(box);
    await userEvent.click(within(suggestions()[0]!).getByRole("button", { name: "Assign" }));
    expect(onDecide).toHaveBeenCalledWith([TWO_ACCOUNTS[0]], { kind: "assign", person: BOB });
  });

  it("offers to confirm the person who already has every account, by the verb of the row", async () => {
    const held = TWO_ACCOUNTS.map((account) => ({ ...account, bound_to: BOB.person_id }));
    const onDecide = renderPanel(rowOf(held));

    expect(screen.getByRole("button", { name: "Assign 2 accounts" })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Confirm Bob Park" }));
    expect(onDecide).toHaveBeenCalledWith(held, { kind: "keep", person: BOB });
  });

  it("keeps a person found under Someone else in its picker, and assigns to them only from the Assign beside it", async () => {
    const onDecide = renderPanel(rowOf(TWO_ACCOUNTS));
    const shown = suggestions().map((each) => each.textContent);
    expect(screen.getByRole("button", { name: "Assign" })).toBeDisabled();

    await userEvent.click(screen.getByRole("button", { name: "Pick Dan Ito" }));

    expect(screen.getByText("Someone else: Dan Ito")).toBeInTheDocument();
    expect(suggestions().map((each) => each.textContent)).toEqual(shown);
    expect(onDecide).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Assign Dan Ito" }));
    expect(onDecide).toHaveBeenCalledWith(TWO_ACCOUNTS, { kind: "assign", person: DAN });
    expect(screen.getByText("Someone else: nobody")).toBeInTheDocument();
  });

  it("names the picker Assign to when no person is suggested", () => {
    renderPanel(rowOf([item({ kind: "no_source_id", candidates: [] })]));

    expect(screen.getByText("Assign to: nobody")).toBeInTheDocument();
  });

  it.each<[string, () => Promise<void>, PersonSummary, string]>([
    [
      "a suggested person",
      () => userEvent.click(within(suggestions()[1]!).getByRole("button", { name: "Assign 2 accounts" })),
      CAROL,
      "Today 1 of these accounts belongs to Bob Park. They move to Carol Chen.",
    ],
    [
      "a person found under Someone else",
      async () => {
        await userEvent.click(screen.getByRole("button", { name: "Pick Dan Ito" }));
        await userEvent.click(screen.getByRole("button", { name: "Assign Dan Ito" }));
      },
      DAN,
      "Today 2 of these accounts belong to Bob Park and Carol Chen. They move to Dan Ito.",
    ],
  ])("asks before %s takes accounts from their people, naming each of them", async (_case, assign, to, description) => {
    const held = [
      item({ account_id: "dev-1", bound_to: BOB.person_id }),
      item({ account_id: "ann-k", source: "gitlab", bound_to: CAROL.person_id }),
    ];
    const onDecide = renderPanel(rowOf(held));

    await assign();
    const confirm = within(
      screen.getByRole("alertdialog", { name: `Assign the 2 accounts of ann@example.com to ${to.display_name}?` }),
    );
    expect(confirm.getByText(description)).toBeInTheDocument();
    expect(onDecide).not.toHaveBeenCalled();

    await userEvent.click(confirm.getByRole("button", { name: "Assign" }));
    expect(onDecide).toHaveBeenCalledWith(held, { kind: "assign", person: to });
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });

  it("asks before it marks ticked accounts that belong to nobody as not a person", async () => {
    const onDecide = renderPanel(rowOf(TWO_ACCOUNTS));

    await userEvent.click(screen.getByRole("button", { name: "Mark 2 accounts as not a person" }));
    const confirm = within(
      screen.getByRole("alertdialog", { name: "Mark the 2 accounts of ann@example.com as not a person?" }),
    );
    expect(confirm.getByText("These accounts stay out of the metrics of every person. You can assign them to people later.")).toBeInTheDocument();
    expect(onDecide).not.toHaveBeenCalled();

    await userEvent.click(confirm.getByRole("button", { name: "Mark as not a person" }));
    expect(onDecide).toHaveBeenCalledWith(TWO_ACCOUNTS, { kind: "not_a_person" });
  });

  it("asks before Not a person takes the ticked accounts from their people, naming each of them", async () => {
    const held = [
      item({ account_id: "dev-1", bound_to: BOB.person_id }),
      item({ account_id: "ann-k", source: "gitlab", bound_to: CAROL.person_id }),
      item({ account_id: "ann-x", source: "gitlab" }),
    ];
    const onDecide = renderPanel(rowOf(held));

    await userEvent.click(screen.getByRole("button", { name: "Mark 3 accounts as not a person" }));
    const confirm = within(
      screen.getByRole("alertdialog", { name: "Mark the 3 accounts of ann@example.com as not a person?" }),
    );
    expect(
      confirm.getByText(
        "These accounts stay out of the metrics of every person. Today 2 of these accounts belong to Bob Park and Carol Chen. You can assign them to people later.",
      ),
    ).toBeInTheDocument();
    expect(onDecide).not.toHaveBeenCalled();

    await userEvent.click(confirm.getByRole("button", { name: "Mark as not a person" }));
    expect(onDecide).toHaveBeenCalledWith(held, { kind: "not_a_person" });
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });

  it("counts the people with no name once in the confirm", async () => {
    const held = [
      item({ account_id: "dev-1", candidates: [BOB], bound_to: BOB.person_id }),
      item({ account_id: "ann-k", source: "gitlab", candidates: [BOB], bound_to: "01900000-0000-7000-8000-0000000000e1" }),
      item({ account_id: "ann-x", source: "gitlab", candidates: [BOB], bound_to: "01900000-0000-7000-8000-0000000000e2" }),
    ];
    renderPanel(rowOf(held));

    await userEvent.click(screen.getByRole("button", { name: "Mark 3 accounts as not a person" }));

    expect(
      within(screen.getByRole("alertdialog")).getByText(/Today 3 of these accounts belong to Bob Park and 2 unnamed people\. You can assign them to people later\.$/),
    ).toBeInTheDocument();
  });

  describe("a confirm whose accounts change person while it is open", () => {
    const held = [
      item({ account_id: "dev-1", bound_to: BOB.person_id }),
      item({ account_id: "ann-k", source: "gitlab", bound_to: CAROL.person_id }),
    ];
    const ask = async () => {
      const onDecide = vi.fn().mockResolvedValue(CLEAN);
      const panel = (shown: AttentionItem[]) => (
        <ReviewPanel row={rowOf(shown)} running={false} onDecide={onDecide} />
      );
      const view = render(panel(held));
      await userEvent.click(screen.getByRole("button", { name: "Mark 2 accounts as not a person" }));
      expect(screen.getByRole("alertdialog")).toHaveTextContent("Today 2 of these accounts belong to Bob Park and Carol Chen.");
      return { onDecide, show: (shown: AttentionItem[]) => view.rerender(panel(shown)) };
    };

    it("closes when a named account now belongs to someone else", async () => {
      const { onDecide, show } = await ask();

      show([{ ...held[0]!, bound_to: DAN.person_id }, held[1]!]);

      expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
      expect(onDecide).not.toHaveBeenCalled();
    });

    it("stays open for an account it did not name, and decides only the accounts it named", async () => {
      const { onDecide, show } = await ask();

      show([...held, item({ account_id: "ann-x", source: "gitlab", bound_to: DAN.person_id })]);
      await userEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Mark as not a person" }));

      expect(onDecide).toHaveBeenCalledWith(held, { kind: "not_a_person" });
    });
  });

  it.each([
    ["a held Enter", async () => {
      within(suggestions()[1]!).getByRole("button", { name: "Assign 2 accounts" }).focus();
      await userEvent.keyboard("{Enter>3/}");
    }],
    ["a double click", () => userEvent.dblClick(within(suggestions()[1]!).getByRole("button", { name: "Assign 2 accounts" }))],
  ])("decides once on %s", async (_case, press) => {
    const onDecide = renderPanel(rowOf(TWO_ACCOUNTS));

    await press();

    expect(onDecide).toHaveBeenCalledOnce();
  });

  it("offers a merge only when Insight suggests two or more people", async () => {
    const view = render(<ReviewPanel row={rowOf([item({ candidates: [BOB] })])} running={false} onDecide={vi.fn()} />);
    await userEvent.click(screen.getByRole("button", { name: "Pick Dan Ito" }));
    expect(screen.queryByRole("button", { name: "Merge the suggested people" })).not.toBeInTheDocument();
    view.unmount();

    renderPanel(rowOf(TWO_ACCOUNTS));
    await userEvent.click(screen.getByRole("button", { name: "Merge the suggested people" }));

    expect(screen.getByRole("dialog")).toHaveTextContent("merge Bob Park, Carol Chen");
  });

  it("locks every decision while one runs", () => {
    renderPanel(rowOf(TWO_ACCOUNTS), { running: true });

    for (const button of screen.getAllByRole("button", { name: /^assign|^not a person|merge/i })) {
      expect(button).toBeDisabled();
    }
  });

  it("shows why a decision stopped, with the outcome of each account", async () => {
    const outcome: CorrectionResponse = {
      applied: 0,
      already_decided: 0,
      items: [{ source: "github", source_id: "s1", account_id: "dev-1", outcome: "refused" }],
    };
    const onDecide = vi.fn().mockResolvedValue({ outcome, failure: "1 account was refused." });
    renderPanel(rowOf(TWO_ACCOUNTS), { onDecide });

    await userEvent.click(screen.getByRole("button", { name: "Mark 2 accounts as not a person" }));
    await confirmWith("Mark as not a person");

    expect(await screen.findByRole("status")).toHaveTextContent(/refused/i);
  });

  it("shows the reason alone when a decision stopped before any account", async () => {
    const onDecide = vi.fn().mockResolvedValue({
      outcome: { applied: 0, already_decided: 0, items: [] },
      failure: "The account is locked.",
    });
    renderPanel(rowOf(TWO_ACCOUNTS), { onDecide });

    await userEvent.click(screen.getByRole("button", { name: "Mark 2 accounts as not a person" }));
    await confirmWith("Mark as not a person");

    expect(await screen.findByRole("alert")).toHaveTextContent("The account is locked.");
  });

  describe("Make a separate person", () => {
    const held = item({ bound_to: BOB.person_id });
    const separate = async () => {
      await userEvent.click(screen.getByRole("button", { name: "Make a separate person" }));
    };

    it("asks before it moves one account with no person to a new person, saying it creates one", async () => {
      const account = item({});
      const onDecide = renderPanel(rowOf([account]));

      await separate();
      const confirm = within(screen.getByRole("alertdialog", { name: "Make ann@example.com (github) a separate person?" }));
      expect(confirm.getByText("Insight creates a new person for this account. You can assign it to a person later.")).toBeInTheDocument();
      expect(onDecide).not.toHaveBeenCalled();

      await userEvent.click(confirm.getByRole("button", { name: "Make a separate person" }));
      expect(onDecide).toHaveBeenCalledWith([account], { kind: "separate" });
    });

    it("asks before it takes an account from its person, naming that person", async () => {
      const onDecide = renderPanel(rowOf([held]));

      await separate();
      const confirm = within(screen.getByRole("alertdialog", { name: "Make ann@example.com (github) a separate person?" }));
      expect(
        confirm.getByText("Insight creates a new person for this account. Bob Park holds this account today. You can assign it to a person later."),
      ).toBeInTheDocument();
      expect(onDecide).not.toHaveBeenCalled();

      await userEvent.click(confirm.getByRole("button", { name: "Make a separate person" }));
      expect(onDecide).toHaveBeenCalledWith([held], { kind: "separate" });
    });

    it.each([
      ["the only account of its person", [held], 1],
      ["two ticked accounts", [held, { ...held, account_id: "dev-2" }], 3],
    ])("is not offered for %s", (_case, accounts, owned) => {
      hooks.owned = owned;
      renderPanel(rowOf(accounts));

      expect(screen.queryByRole("button", { name: "Make a separate person" })).not.toBeInTheDocument();
    });
  });

  it("reads an account's history only when it is opened", async () => {
    renderPanel(rowOf(TWO_ACCOUNTS));
    expect(hooks.bindingAsked).toHaveLength(0);

    await userEvent.click(screen.getAllByRole("button", { name: "History" })[1]!);

    expect(hooks.bindingAsked).toContainEqual(expect.objectContaining({ account_id: "ann-k" }));
  });

  it("leaves out a name that only repeats the account id", () => {
    renderPanel(
      rowOf([
        item({ account_id: "dev-42", username: "dev42" }),
        item({ account_id: "dev42", source: "gitlab", username: "Dev42", display_name: "Dev Forty" }),
      ]),
    );

    const lines = within(
      screen.getByText("Accounts with this email").parentElement as HTMLElement,
    ).getAllByRole("listitem");
    expect(lines.map((line) => line.textContent)).toEqual([
      "github · dev-42History",
      "gitlab · dev42Dev FortyHistory",
    ]);
  });

  it("leads each account with what tells it apart: source, id, then names and HR facts", () => {
    renderPanel(
      rowOf([
        item({
          username: "annlee",
          display_name: "Ann Lee",
          job_title: "Designer",
          department: "Product",
          manager_email: "max@example.com",
        }),
        item({ account_id: "ann-k", source: "gitlab" }),
      ]),
    );

    const lines = within(
      screen.getByText("Accounts with this email").parentElement as HTMLElement,
    ).getAllByRole("listitem");
    expect(lines.map((line) => line.textContent)).toEqual([
      "github · dev-1annlee · Ann Lee · Designer · Product · reports to max@example.comHistory",
      "gitlab · ann-kHistory",
    ]);
  });
});
