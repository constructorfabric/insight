// @vitest-environment jsdom
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import i18n from "@/i18n";
import type { AttentionItem, PersonSummary } from "@/api/identity-client";
import { accountKey } from "@/lib/identities/account-key";
import type { Decision } from "@/lib/identities/decision";
import { matchRow } from "@/lib/identities/match-rows";
import { reviewRows } from "@/lib/identities/review-rows";
import type { SequenceReport } from "@/lib/identities/use-correction-sequence";

import { SelectionBar } from "./selection-bar";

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
      <button type="button" onClick={() => onPick(CAROL)}>
        Pick Carol Chen
      </button>
    </>
  ),
}));

const t = i18n.t.bind(i18n);
const EACH_ROW = "Each account goes to, or stays with, the person in its row.";

const CAROL: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000c0",
  display_name: "Carol Chen",
};
const DAN: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000d0",
  display_name: "Dan Ito",
};
const EVE: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000e0",
  display_name: "Eve Park",
};

function item(over: Partial<AttentionItem>): AttentionItem {
  return {
    kind: "no_source_id",
    source: "github",
    source_id: "s1",
    account_id: "dev-1",
    email: "ann@example.com",
    username: null,
    candidates: [],
    ...over,
  };
}

const ANN = [
  item({ account_id: "dev-1", email: "ann@example.com" }),
  item({ account_id: "ann-k", source: "gitlab", email: "ann@example.com" }),
];
const BOT = item({ account_id: "bot-1", email: null });
const ITEMS = [...ANN, BOT];
const [ANN_ROW, BOT_ROW] = reviewRows(ITEMS);
const DANS_ANN = ANN.map((account) => ({ ...account, bound_to: DAN.person_id, candidates: [DAN] }));
const EVES_BOT = { ...BOT, bound_to: EVE.person_id, candidates: [EVE] };
const CLEAN: SequenceReport = {
  outcome: { applied: 3, already_decided: 0, items: [] },
  failure: null,
};

function rows(picks: ReadonlyMap<string, PersonSummary> = new Map(), items = ITEMS) {
  return reviewRows(items).map((row) => matchRow(row, picks.get(row.key), t));
}

function renderBar(over: Partial<Parameters<typeof SelectionBar>[0]> = {}) {
  const props = {
    rows: rows(),
    running: false,
    onDecide: vi.fn().mockResolvedValue(CLEAN),
    onClear: vi.fn(),
    ...over,
  };
  render(<SelectionBar {...props} />);
  return props;
}

describe("SelectionBar", () => {
  it("counts the selected rows", () => {
    renderBar();

    expect(screen.getByRole("region", { name: "2 selected" })).toBeInTheDocument();
  });

  it("offers no confirm when no selected row has a person", () => {
    renderBar();

    expect(screen.queryByRole("button", { name: /^Confirm/ })).not.toBeInTheDocument();
  });

  it("assigns each selected row to the person in that row after one confirm", async () => {
    const picks = new Map([
      [ANN_ROW?.key ?? "", CAROL],
      [BOT_ROW?.key ?? "", DAN],
    ]);
    const onDecide = vi.fn().mockResolvedValue(CLEAN);
    renderBar({ rows: rows(picks), onDecide });

    await userEvent.click(screen.getByRole("button", { name: "Confirm 2" }));
    const confirm = screen.getByRole("alertdialog", { name: "Confirm 3 accounts?" });
    expect(within(confirm).getByText(EACH_ROW)).toBeInTheDocument();
    expect(confirm).not.toHaveTextContent("stays in To review");
    expect(onDecide).not.toHaveBeenCalled();
    await userEvent.click(within(confirm).getByRole("button", { name: "Confirm" }));

    const [accounts, decision] = onDecide.mock.calls[0] as [AttentionItem[], Decision];
    expect(accounts).toEqual(ITEMS);
    expect(decision.kind === "assign_each" && [...decision.people]).toEqual([
      [accountKey(ANN[0]!), CAROL],
      [accountKey(ANN[1]!), CAROL],
      [accountKey(BOT), DAN],
    ]);
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });

  it("lists every account the confirm decides, one line each, with the person it goes to", async () => {
    const picks = new Map([
      [ANN_ROW?.key ?? "", CAROL],
      [BOT_ROW?.key ?? "", DAN],
    ]);
    renderBar({ rows: rows(picks) });

    await userEvent.click(screen.getByRole("button", { name: "Confirm 2" }));
    const list = within(screen.getByRole("region", { name: "Accounts and the people they go to" }));

    expect(list.getAllByRole("row").slice(1).map((row) => row.textContent)).toEqual([
      "ann@example.com (github)Carol Chen",
      "ann@example.com (gitlab)Carol Chen",
      "bot-1 (github)Dan Ito",
    ]);
  });

  it("confirms only the selected rows that have a person and says the others stay", async () => {
    const onDecide = vi.fn().mockResolvedValue(CLEAN);
    renderBar({ rows: rows(new Map([[BOT_ROW?.key ?? "", DAN]])), onDecide });

    await userEvent.click(screen.getByRole("button", { name: "Confirm 1 of 2" }));
    expect(screen.getByRole("alertdialog", { name: "Confirm 1 account?" })).toBeInTheDocument();
    expect(screen.getByRole("alertdialog")).toHaveTextContent(
      "1 selected row has no person. It stays in To review.",
    );
    await userEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Confirm" }));

    const [accounts, decision] = onDecide.mock.calls[0] as [AttentionItem[], Decision];
    expect(accounts).toEqual([BOT]);
    expect(decision.kind === "assign_each" && [...decision.people]).toEqual([[accountKey(BOT), DAN]]);
  });

  it("assigns every account of the selected rows after the admin confirms the person", async () => {
    const { onDecide } = renderBar();

    await userEvent.click(screen.getByRole("button", { name: "Assign to…" }));
    expect(screen.getByRole("dialog")).toHaveTextContent("Assign 3 accounts to a person");
    await userEvent.click(screen.getByRole("button", { name: "Pick Carol Chen" }));

    const confirm = screen.getByRole("alertdialog");
    expect(confirm).toHaveTextContent("Assign 3 accounts to Carol Chen?");
    expect(within(confirm).getByText("Each selected account moves to this person.")).toBeInTheDocument();
    expect(onDecide).not.toHaveBeenCalled();
    await userEvent.click(within(confirm).getByRole("button", { name: "Assign" }));

    expect(onDecide).toHaveBeenCalledWith(ITEMS, { kind: "assign", person: CAROL });
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });

  it("offers each person suggested for the selected rows once before the admin searches", async () => {
    renderBar({ rows: rows(new Map(), [...DANS_ANN, { ...EVES_BOT, candidates: [EVE, DAN] }]) });

    await userEvent.click(screen.getByRole("button", { name: "Assign to…" }));

    expect(screen.getByRole("dialog")).toHaveTextContent("suggested: Dan Ito, Eve Park");
  });

  it("names the people who lose accounts when each row goes to the person it shows", async () => {
    const held = [...DANS_ANN, EVES_BOT];
    const picks = new Map([
      [ANN_ROW?.key ?? "", CAROL],
      [BOT_ROW?.key ?? "", DAN],
    ]);
    const onDecide = vi.fn().mockResolvedValue(CLEAN);
    renderBar({ rows: rows(picks, held), onDecide });

    await userEvent.click(screen.getByRole("button", { name: "Confirm 2" }));
    const confirm = within(screen.getByRole("alertdialog"));
    expect(
      confirm.getByText(`${EACH_ROW} Today 3 of these accounts belong to Dan Ito and Eve Park.`),
    ).toBeInTheDocument();
    expect(onDecide).not.toHaveBeenCalled();
    await userEvent.click(confirm.getByRole("button", { name: "Confirm" }));

    const [accounts, decision] = onDecide.mock.calls[0] as [AttentionItem[], Decision];
    expect(accounts).toEqual(held);
    expect(decision.kind === "assign_each" && [...decision.people]).toEqual([
      [accountKey(ANN[0]!), CAROL],
      [accountKey(ANN[1]!), CAROL],
      [accountKey(BOT), DAN],
    ]);
  });

  it("names the people who lose accounts when every selected row goes to one person", async () => {
    const held = [...DANS_ANN, BOT];
    const onDecide = vi.fn().mockResolvedValue(CLEAN);
    renderBar({ rows: rows(new Map(), held), onDecide });

    await userEvent.click(screen.getByRole("button", { name: "Assign to…" }));
    await userEvent.click(screen.getByRole("button", { name: "Pick Carol Chen" }));
    const confirm = within(screen.getByRole("alertdialog"));
    expect(
      confirm.getByText("Each selected account moves to this person. Today 2 of these accounts belong to Dan Ito."),
    ).toBeInTheDocument();
    expect(onDecide).not.toHaveBeenCalled();
    await userEvent.click(confirm.getByRole("button", { name: "Assign" }));

    expect(onDecide).toHaveBeenCalledWith(held, { kind: "assign", person: CAROL });
  });

  it("marks every selected account as not a person after a confirm that counts them", async () => {
    const { onDecide } = renderBar();

    await userEvent.click(screen.getByRole("button", { name: "Not a person" }));
    const confirm = screen.getByRole("alertdialog");
    expect(confirm).toHaveTextContent("Mark 3 accounts as not a person?");
    await userEvent.click(within(confirm).getByRole("button", { name: "Mark as not a person" }));

    expect(onDecide).toHaveBeenCalledWith(ITEMS, { kind: "not_a_person" });
  });

  it("names the people who lose accounts when the selected accounts are marked as not a person", async () => {
    const held = [...DANS_ANN, EVES_BOT];
    const onDecide = vi.fn().mockResolvedValue(CLEAN);
    renderBar({ rows: rows(new Map(), held), onDecide });

    await userEvent.click(screen.getByRole("button", { name: "Not a person" }));
    const confirm = within(screen.getByRole("alertdialog", { name: "Mark 3 accounts as not a person?" }));
    expect(
      confirm.getByText(
        "These accounts stay out of the metrics of every person. Today 3 of these accounts belong to Dan Ito and Eve Park. You can assign them to people later.",
      ),
    ).toBeInTheDocument();
    expect(onDecide).not.toHaveBeenCalled();
    await userEvent.click(confirm.getByRole("button", { name: "Mark as not a person" }));

    expect(onDecide).toHaveBeenCalledWith(held, { kind: "not_a_person" });
  });

  it("names the one account and its holder when a single selected account is marked as not a person", async () => {
    renderBar({ rows: rows(new Map(), [EVES_BOT]) });

    await userEvent.click(screen.getByRole("button", { name: "Not a person" }));

    expect(
      within(screen.getByRole("alertdialog", { name: "Mark 1 account as not a person?" })).getByText(
        "This account stays out of the metrics of every person. Eve Park holds this account today. You can assign it to a person later.",
      ),
    ).toBeInTheDocument();
  });

  it.each([
    ["Assign to…", async () => userEvent.click(screen.getByRole("button", { name: "Pick Carol Chen" }))],
    ["Not a person", async () => {}],
  ])("lists each account and who holds it today in the %s confirm", async (opener, choose) => {
    renderBar({ rows: rows(new Map(), [...DANS_ANN, BOT]) });

    await userEvent.click(screen.getByRole("button", { name: opener }));
    await choose();

    const list = within(within(screen.getByRole("alertdialog")).getByRole("region", { name: "Accounts and who holds them today" }));
    expect(list.getAllByRole("row").map((row) => row.textContent)).toEqual([
      "AccountHolds it today",
      "ann@example.com (github)Dan Ito",
      "ann@example.com (gitlab)Dan Ito",
      "bot-1 (github)Nobody",
    ]);
  });

  it("names the holder by job title when the admin assigns to a person of the same name", async () => {
    const twin = { person_id: "01900000-0000-7000-8000-0000000000c9", display_name: "Carol Chen", job_title: "Designer" };
    renderBar({ rows: rows(new Map(), [{ ...BOT, bound_to: twin.person_id, candidates: [twin] }]) });

    await userEvent.click(screen.getByRole("button", { name: "Assign to…" }));
    await userEvent.click(screen.getByRole("button", { name: "Pick Carol Chen" }));

    const confirm = within(screen.getByRole("alertdialog"));
    expect(confirm.getByText(/Carol Chen \(Designer\) holds this account today\./)).toBeInTheDocument();
    expect(confirm.getAllByRole("row").map((row) => row.textContent)).toContain("bot-1 (github)Carol Chen (Designer)");
  });

  it.each(["Confirm 1", "Not a person", "Assign to…"])("closes the %s confirm when a holder changes before the admin confirms", async (opener) => {
    const onDecide = vi.fn().mockResolvedValue(CLEAN);
    const picks = new Map([[BOT_ROW?.key ?? "", DAN]]);
    const bar = (items: AttentionItem[]) => (
      <SelectionBar rows={rows(picks, items)} running={false} onDecide={onDecide} onClear={vi.fn()} />
    );
    const { rerender } = render(bar([BOT]));

    await userEvent.click(screen.getByRole("button", { name: opener }));
    if (opener === "Assign to…") await userEvent.click(screen.getByRole("button", { name: "Pick Carol Chen" }));
    expect(screen.getByRole("alertdialog")).toBeInTheDocument();
    rerender(bar([EVES_BOT]));

    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(onDecide).not.toHaveBeenCalled();
  });

  it("closes the Confirm confirm when the person of a row changes before the admin confirms", async () => {
    const onDecide = vi.fn().mockResolvedValue(CLEAN);
    const bar = (person: PersonSummary) => (
      <SelectionBar rows={rows(new Map([[BOT_ROW?.key ?? "", person]]), [BOT])} running={false} onDecide={onDecide} onClear={vi.fn()} />
    );
    const { rerender } = render(bar(DAN));

    await userEvent.click(screen.getByRole("button", { name: "Confirm 1" }));
    expect(screen.getByRole("alertdialog")).toHaveTextContent("Dan Ito");
    rerender(bar(EVE));

    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(onDecide).not.toHaveBeenCalled();
  });

  it("keeps the dialog open with the reason when the decision stops", async () => {
    const onDecide = vi.fn().mockResolvedValue({
      outcome: { applied: 0, already_decided: 0, items: [] },
      failure: "The account is locked.",
    });
    renderBar({ onDecide });

    await userEvent.click(screen.getByRole("button", { name: "Not a person" }));
    await userEvent.click(screen.getByRole("button", { name: "Mark as not a person" }));

    expect(screen.getByRole("alertdialog")).toHaveTextContent("The account is locked.");
  });

  it("clears the selection", async () => {
    const { onClear } = renderBar();

    await userEvent.click(screen.getByRole("button", { name: "Clear selection" }));

    expect(onClear).toHaveBeenCalledOnce();
  });

  it("locks every action while a decision runs", () => {
    renderBar({ rows: rows(new Map([[BOT_ROW?.key ?? "", DAN]])), running: true });

    for (const name of ["Confirm 1 of 2", "Assign to…", "Not a person", "Clear selection"]) {
      expect(screen.getByRole("button", { name })).toBeDisabled();
    }
  });
});
