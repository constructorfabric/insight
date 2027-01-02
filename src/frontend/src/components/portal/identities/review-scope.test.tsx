// @vitest-environment jsdom
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";
import { accountKey } from "@/lib/identities/account-key";
import { encodePathValue } from "@/lib/portal/path-value";
import { SEARCH_DEBOUNCE_MS } from "@/queries/identity-resolution";

vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock } = await import("@/test/portal-router");
  return portalRouterMock();
});
vi.mock("@tanstack/react-virtual", async () => (await import("@/test/identity-workbench")).virtualizerMock());
vi.mock("@gears-frontx/ui-kit", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@gears-frontx/ui-kit")>()),
  toast: { add: vi.fn() },
}));
vi.mock("@/lib/portal/use-shell-layout", () => ({ useShellLayout: () => "wide" }));
vi.mock("@/queries/identity-resolution", async (importOriginal) =>
  (await import("@/test/identity-workbench")).identityQueriesMock(importOriginal),
);
vi.mock("@/components/portal/identities/find-scope", () => ({ FindScope: () => <div>find scope</div> }));

import {
  ANN_GH,
  ANN_GL,
  BO,
  BOT,
  CAROL,
  CY,
  DAN,
  EVE,
  item,
  publish,
  resetWorkbench,
  workbench,
} from "@/test/identity-workbench";
import { portalRouter } from "@/test/portal-router";
import { restoreRealTimers } from "@/test/real-timers";

import { Workbench } from "./workbench";

const BO_GL = { ...BO, account_id: "bo-gl", source: "gitlab" };

const rowOf = (label: string) => {
  const box = screen.getByRole("checkbox", { name: `Select ${label}` });
  const row = box.closest("tr");
  if (!row) throw new Error(`no row for ${label}`);
  return within(row);
};
const picker = (label: string) => screen.getByRole("combobox", { name: `Person for ${label}` });
const action = (label: string) => {
  const names = [`Assign ${label}`, `Confirm ${label}`];
  const buttons = rowOf(label).getAllByRole("button", { name: (name) => names.includes(name) });
  const [only] = buttons;
  if (!only || buttons.length !== 1) throw new Error(`expected one action in ${label}`);
  return only;
};
const noAction = (label: string) =>
  rowOf(label).queryByRole("button", { name: (name) => name === `Assign ${label}` || name === `Confirm ${label}` });
const drawer = () => screen.getByRole("dialog");
const highlighted = () => screen.queryAllByRole("option").filter((option) => option.hasAttribute("data-highlighted"));
const offered = () => screen.queryAllByRole("option").filter((option) => option.getAttribute("aria-disabled") !== "true");
const typeBeforeTheSearchAnswers = async (keys: string) => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  // WORKAROUND: Testing Library flushes its async wrapper with a zero timeout that it advances only under `jest`.
  vi.stubGlobal("jest", { advanceTimersByTime: vi.advanceTimersByTime });
  const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  await user.keyboard(keys);
  return user;
};
const letTheSearchAnswer = () => act(() => vi.advanceTimersByTime(SEARCH_DEBOUNCE_MS));

beforeEach(() => {
  resetWorkbench();
});

afterEach(() => {
  restoreRealTimers();
  vi.unstubAllGlobals();
});

describe("the review table", () => {
  it("pairs each account with a person and the one action that person allows", () => {
    render(<Workbench />);

    expect(picker("bo@example.com")).toHaveTextContent(/^Choose Carol Chen or Dan Ito$/);
    expect(noAction("bo@example.com")).not.toBeInTheDocument();

    expect(picker("cy@example.com")).toHaveTextContent("Dan Ito");
    expect(action("cy@example.com")).toHaveTextContent("Confirm");

    expect(picker("ann@example.com")).toHaveTextContent(/^CCCarol Chen$/);
    expect(action("ann@example.com")).toHaveTextContent("Assign");
    expect(rowOf("ann@example.com").getByText("nobody has this email · 2 accounts · github +1")).toBeInTheDocument();

    expect(picker("bot-1")).toHaveTextContent("Choose a person");
    expect(noAction("bot-1")).not.toBeInTheDocument();
  });

  it("counts the suggested people in the empty picker when their names do not fit", () => {
    const width = (value: number) => ({ configurable: true, get: () => value });
    Object.defineProperty(HTMLElement.prototype, "scrollWidth", width(300));
    Object.defineProperty(HTMLElement.prototype, "clientWidth", width(200));
    try {
      render(<Workbench />);

      expect(within(picker("bo@example.com")).getByText("Choose one of 2 people")).toBeInTheDocument();
      expect(within(picker("bot-1")).queryByText(/one of/)).not.toBeInTheDocument();
    } finally {
      Reflect.deleteProperty(HTMLElement.prototype, "scrollWidth");
      Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
    }
  });

  it.each([
    ["ann@example.com", "Assign ann@example.com", "Assign"],
    ["cy@example.com", "Confirm cy@example.com", "Confirm"],
  ])("names the action of the row of %s for its account and keeps its text short", (label, name, text) => {
    render(<Workbench />);

    expect(rowOf(label).getByRole("button", { name }).textContent).toBe(text);
  });

  it("marks a picked person as not saved until the action, and Escape on the picker drops the pick", async () => {
    render(<Workbench />);
    expect(picker("bo@example.com")).not.toHaveAccessibleDescription();

    await userEvent.click(picker("bo@example.com"));
    await userEvent.click(await screen.findByRole("option", { name: /Dan Ito/ }));
    expect(picker("bo@example.com")).toHaveAccessibleDescription("Not saved. Press Escape to undo the change.");

    picker("bo@example.com").focus();
    await userEvent.keyboard("{Escape}");

    expect(picker("bo@example.com")).toHaveTextContent("Carol Chen or Dan Ito");
    expect(picker("bo@example.com")).not.toHaveAccessibleDescription();
    expect(workbench.bind).not.toHaveBeenCalled();
  });

  it("shows a picked person as not saved, with an undo button that drops the pick and keeps the focus on the picker", async () => {
    render(<Workbench />);
    const undo = { name: "Undo pick" };
    expect(rowOf("bo@example.com").queryByText("Not saved")).not.toBeInTheDocument();
    expect(rowOf("bo@example.com").queryByRole("button", undo)).not.toBeInTheDocument();

    await userEvent.click(picker("bo@example.com"));
    await userEvent.click(await screen.findByRole("option", { name: /Dan Ito/ }));
    expect(rowOf("bo@example.com").getByText("Not saved")).toBeVisible();

    await userEvent.click(rowOf("bo@example.com").getByRole("button", undo));

    expect(picker("bo@example.com")).toHaveTextContent(/^Choose Carol Chen or Dan Ito$/);
    expect(rowOf("bo@example.com").queryByRole("button", undo)).not.toBeInTheDocument();
    expect(picker("bo@example.com")).toHaveFocus();
    expect(workbench.bind).not.toHaveBeenCalled();
  });

  it("marks which of two namesakes holds the account, in the picker and in the confirm", async () => {
    const twin = { person_id: "01900000-0000-7000-8000-0000000000c1", display_name: "Carol Chen", job_title: "Contractor" };
    publish([item({ kind: "contested", account_id: "cc", email: "cc@example.com", bound_to: twin.person_id, candidates: [CAROL, twin] })]);
    render(<Workbench />);

    await userEvent.click(picker("cc@example.com"));
    const holds = await screen.findByRole("group", { name: "Holds this account" });
    expect(within(holds).getAllByRole("option").map((option) => option.textContent)).toEqual(["CCCarol ChenContractor"]);
    await userEvent.keyboard("{Escape}");

    await userEvent.click(rowOf("cc@example.com").getByRole("button", { name: "More actions for cc@example.com" }));
    await userEvent.click(await screen.findByRole("menuitem", { name: "Not a person" }));
    expect(screen.getByRole("alertdialog")).toHaveTextContent("Carol Chen (Contractor) holds this account today.");
  });

  it("tells two namesakes with one job title apart in the picker by their email", async () => {
    const carol = { ...CAROL, job_title: "Engineer", email: "carol.chen@example.com" };
    const twin = { ...carol, person_id: "01900000-0000-7000-8000-0000000000c1", email: "c.chen@example.com" };
    publish([item({ kind: "contested", account_id: "cc", email: "cc@example.com", candidates: [carol, twin] })]);
    render(<Workbench />);

    await userEvent.click(picker("cc@example.com"));

    expect((await screen.findAllByRole("option")).map((option) => option.textContent)).toEqual([
      "CCCarol ChenEngineer · carol.chen@example.com",
      "CCCarol ChenEngineer · c.chen@example.com",
    ]);
  });

  it("fills the row with a picked person and decides nothing until the action", async () => {
    render(<Workbench />);

    await userEvent.click(picker("bo@example.com"));
    const hasEmail = await screen.findByRole("group", { name: "Has this email" });
    expect(within(hasEmail).getAllByRole("option").map((option) => option.textContent)).toEqual([
      "CCCarol ChenEngineer",
      "DIDan Ito",
    ]);
    await userEvent.click(screen.getByRole("option", { name: /Dan Ito/ }));

    expect(picker("bo@example.com")).toHaveTextContent("Dan Ito");
    expect(workbench.bind).not.toHaveBeenCalled();
    await userEvent.click(action("bo@example.com"));

    expect(workbench.bind).toHaveBeenCalledWith(expect.objectContaining({
      bindings: [{ account: expect.objectContaining({ id: "bo" }), person_id: DAN.person_id }],
    }));
  });

  it("shows the row's action only once the row has a person", async () => {
    render(<Workbench />);
    expect(noAction("bo@example.com")).not.toBeInTheDocument();

    await userEvent.click(picker("bo@example.com"));
    await userEvent.click(await screen.findByRole("option", { name: /Dan Ito/ }));

    expect(action("bo@example.com")).toHaveTextContent(/^Assign$/);
    expect(workbench.bind).not.toHaveBeenCalled();
  });

  it("swaps the suggested people for the search results once the admin types", async () => {
    render(<Workbench />);

    await userEvent.click(picker("bo@example.com"));
    await userEvent.type(await screen.findByRole("combobox", { name: /Search people/ }), "eve");

    await waitFor(() =>
      expect(screen.getAllByRole("option").map((option) => option.textContent)).toEqual([
        "EPEve Park",
      ]),
    );
    expect(screen.queryByRole("group", { name: "Has this email" })).not.toBeInTheDocument();
  });

  it("picks the first result on Enter after the admin types, once the search answers, and decides nothing", async () => {
    render(<Workbench />);

    await userEvent.click(picker("bot-1"));
    await userEvent.type(await screen.findByRole("combobox", { name: /Search people/ }), "eve");
    await waitFor(() => expect(screen.getByRole("option", { name: /Eve Park/ })).toHaveAttribute("data-highlighted"));
    await userEvent.keyboard("{Enter}");

    expect(picker("bot-1")).toHaveTextContent("Eve Park");
    expect(picker("bot-1")).toHaveAccessibleDescription("Not saved. Press Escape to undo the change.");
    expect(workbench.bind).not.toHaveBeenCalled();
  });

  it.each(["bo@example.com", "bot-1"])(
    "picks nobody on an Enter typed before the search answers in the picker of %s, and keeps the search open",
    async (label) => {
      render(<Workbench />);
      await userEvent.click(picker(label));
      const search = await screen.findByRole("combobox", { name: /Search people/ });
      await waitFor(() => expect(search).toHaveFocus());

      const user = await typeBeforeTheSearchAnswers("eve{Enter}");

      expect(picker(label)).toHaveAttribute("aria-expanded", "true");
      expect(search).toHaveValue("eve");
      expect(highlighted()).toEqual([]);
      expect(offered()).toEqual([]);
      expect(picker(label)).not.toHaveAccessibleDescription();
      letTheSearchAnswer();

      expect(screen.getByRole("option", { name: /Eve Park/ })).toHaveAttribute("data-highlighted");
      await user.keyboard("{Enter}");
      expect(picker(label)).toHaveTextContent("Eve Park");
      expect(workbench.bind).not.toHaveBeenCalled();
    },
  );

  it.each<[string, () => void]>([
    ["an account with the same email joins the row", () => publish([ANN_GH, ANN_GL, BO, BO_GL, CY, BOT])],
    ["the sources filter changes", () => portalRouter.set({ src: "github" })],
  ])("drops the person picked for a row when %s", async (_case, change) => {
    render(<Workbench />);
    for (const label of ["ann@example.com", "bo@example.com"]) {
      await userEvent.click(picker(label));
      await userEvent.type(await screen.findByRole("combobox", { name: /Search people/ }), "eve");
      await userEvent.click(await screen.findByRole("option", { name: /Eve Park/ }));
    }
    expect(picker("bo@example.com")).toHaveTextContent("Eve Park");

    act(change);

    expect(picker("bo@example.com")).toHaveTextContent("Carol Chen or Dan Ito");
    expect(noAction("bo@example.com")).not.toBeInTheDocument();
    expect(workbench.bind).not.toHaveBeenCalled();
  });

  it("opens the picker of a row with no email whose account belongs to a person with no name", async () => {
    const held = item({
      kind: "minted_from_roster",
      account_id: "ro-1",
      email: null,
      username: "roster-7",
      bound_to: "01900000-0000-7000-8000-0000000000f0",
    });
    publish([held, BOT]);
    render(<Workbench />);

    expect(picker("roster-7")).toHaveTextContent("Choose a person");
    await userEvent.click(picker("roster-7"));

    await waitFor(() => expect(screen.getByRole("combobox", { name: /Search people/ })).toHaveFocus());
    expect(workbench.exclude).not.toHaveBeenCalled();
    expect(workbench.bind).not.toHaveBeenCalled();

    await userEvent.keyboard("{Escape}");
    await userEvent.click(rowOf("roster-7").getByRole("button", { name: "More actions for roster-7" }));
    expect(await screen.findByRole("menuitem", { name: "Not a person" })).toBeInTheDocument();
  });

  it("finds any person by name in the row's picker", async () => {
    render(<Workbench />);

    await userEvent.click(picker("bot-1"));
    await userEvent.type(await screen.findByRole("combobox", { name: /Search people/ }), "eve");
    await userEvent.click(await screen.findByRole("option", { name: /Eve Park/ }));

    expect(picker("bot-1")).toHaveTextContent("Eve Park");
    expect(action("bot-1")).toHaveTextContent("Assign");
    expect(workbench.bind).not.toHaveBeenCalled();
  });

  it("asks before a pick takes the accounts from the person who has them, naming that person", async () => {
    render(<Workbench />);
    await userEvent.click(picker("cy@example.com"));
    await userEvent.type(await screen.findByRole("combobox", { name: /Search people/ }), "eve");
    await userEvent.click(await screen.findByRole("option", { name: /Eve Park/ }));

    await userEvent.click(action("cy@example.com"));
    const confirm = within(screen.getByRole("alertdialog", { name: "Assign cy@example.com (github) to Eve Park?" }));
    expect(confirm.getByText("Dan Ito holds this account today. It moves to Eve Park.")).toBeInTheDocument();
    expect(workbench.bind).not.toHaveBeenCalled();

    await userEvent.click(confirm.getByRole("button", { name: "Assign" }));
    expect(workbench.bind).toHaveBeenCalledWith(expect.objectContaining({
      bindings: [{ account: expect.objectContaining({ id: "cy" }), person_id: EVE.person_id }],
    }));
  });

  it("confirms the person who already holds the accounts", async () => {
    render(<Workbench />);

    await userEvent.click(action("cy@example.com"));

    expect(workbench.bind).toHaveBeenCalledWith(expect.objectContaining({
      bindings: [{ account: expect.objectContaining({ id: "cy" }), person_id: DAN.person_id }],
    }));
  });

  it("assigns every account of a row to its person in one click", async () => {
    render(<Workbench />);

    await userEvent.click(action("ann@example.com"));

    expect(workbench.bind).toHaveBeenCalledOnce();
    expect(workbench.bind).toHaveBeenCalledWith(expect.objectContaining({
      bindings: [
        { account: expect.objectContaining({ id: "ann-gh" }), person_id: CAROL.person_id },
        { account: expect.objectContaining({ id: "ann-gl" }), person_id: CAROL.person_id },
      ],
    }));
    await waitFor(() => expect(screen.queryByRole("checkbox", { name: "Select ann@example.com" })).not.toBeInTheDocument());
  });

  it("moves the focus to the action of the row that takes the place of a decided row", async () => {
    render(<Workbench />);

    await userEvent.click(action("cy@example.com"));

    await waitFor(() => expect(action("ann@example.com")).toHaveFocus());
  });

  it("moves the focus to the row in its place when the queue drops the decided row after the decision lands", async () => {
    workbench.bind.mockReset().mockResolvedValue({
      applied: 1,
      already_decided: 0,
      items: [{ source: CY.source, source_id: CY.source_id, account_id: CY.account_id, outcome: "applied" }],
    });
    render(<Workbench />);

    action("cy@example.com").focus();
    await userEvent.keyboard("{Enter}");
    await waitFor(() => expect(action("cy@example.com")).not.toHaveAttribute("aria-disabled", "true"));
    act(() => publish([ANN_GH, ANN_GL, BO, BOT]));

    await waitFor(() => expect(action("ann@example.com")).toHaveFocus());
  });

  it("moves the focus to the row before after the last row, then to the search field", async () => {
    publish([CY, BOT]);
    render(<Workbench />);

    await userEvent.click(rowOf("bot-1").getByRole("button", { name: "More actions for bot-1" }));
    await userEvent.click(await screen.findByRole("menuitem", { name: "Not a person" }));
    await userEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Mark as not a person" }));
    await waitFor(() => expect(action("cy@example.com")).toHaveFocus());

    await userEvent.click(action("cy@example.com"));
    await waitFor(() => expect(screen.getByRole("searchbox")).toHaveFocus());
    expect(screen.getByText("Nothing to review")).toBeInTheDocument();
  });

  it("ignores the second click of a double click, which lands on the next row", async () => {
    render(<Workbench />);

    await userEvent.click(action("cy@example.com"));
    await waitFor(() => expect(action("ann@example.com")).toHaveFocus());
    fireEvent.click(action("ann@example.com"), { detail: 2 });

    expect(workbench.bind).toHaveBeenCalledOnce();
  });

  it.each<[string, () => Promise<void>, () => HTMLElement]>([
    [
      "in the search typed while the decision runs, when the search hides the row",
      () => userEvent.type(screen.getByRole("searchbox"), "ann"),
      () => screen.getByRole("searchbox"),
    ],
    [
      "on the row action the admin moved to while the decision runs",
      async () => action("ann@example.com").focus(),
      () => action("ann@example.com"),
    ],
  ])("leaves the focus %s", async (_case, move, target) => {
    let land: () => void = () => {};
    const applied = { source: CY.source, source_id: CY.source_id, account_id: CY.account_id, outcome: "applied" };
    workbench.bind.mockReset().mockImplementation(
      () => new Promise((resolve) => (land = () => resolve({ applied: 1, already_decided: 0, items: [applied] }))),
    );
    render(<Workbench />);

    await userEvent.click(action("cy@example.com"));
    await move();
    await act(async () => land());
    act(() => publish([ANN_GH, ANN_GL, BO, BOT]));

    await waitFor(() => expect(workbench.bind).toHaveBeenCalledOnce());
    expect(target()).toHaveFocus();
  });

  it("leaves the focus alone after a decision that failed", async () => {
    workbench.bind.mockReset().mockRejectedValue(new Error("down"));
    render(<Workbench />);

    await userEvent.click(action("cy@example.com"));
    await waitFor(() => expect(action("cy@example.com")).not.toHaveAttribute("aria-disabled", "true"));
    const search = screen.getByRole("searchbox");
    search.focus();
    act(() => publish([ANN_GH, ANN_GL, BO, BOT]));

    expect(search).toHaveFocus();
  });

  it("asks before it marks a row as not a person from its menu, even when nobody holds its accounts", async () => {
    render(<Workbench />);

    await userEvent.click(rowOf("ann@example.com").getByRole("button", { name: "More actions for ann@example.com" }));
    await userEvent.click(await screen.findByRole("menuitem", { name: "Not a person" }));
    const confirm = within(
      screen.getByRole("alertdialog", { name: "Mark the 2 accounts of ann@example.com as not a person?" }),
    );
    expect(confirm.getByText("These accounts stay out of the metrics of every person. You can assign them to people later.")).toBeInTheDocument();
    expect(workbench.exclude).not.toHaveBeenCalled();

    await userEvent.click(confirm.getByRole("button", { name: "Mark as not a person" }));
    expect(workbench.exclude).toHaveBeenCalledTimes(2);
  });

  it("asks for a person on a record with no email from a roster of any name and keeps Not a person in its menu", async () => {
    publish([item({ kind: "no_evidence", source: "bamboohr", account_id: "hr-9", email: null, display_name: "Nadia Orlov" })]);
    render(<Workbench />);

    expect(picker("Nadia Orlov")).toHaveTextContent("Choose a person");
    expect(noAction("Nadia Orlov")).not.toBeInTheDocument();
    await userEvent.click(rowOf("Nadia Orlov").getByRole("button", { name: "More actions for Nadia Orlov" }));
    expect(await screen.findByRole("menuitem", { name: "Not a person" })).toBeInTheDocument();
  });

  it("asks before Not a person in the menu of a row with no email decides, and decides nothing on cancel", async () => {
    render(<Workbench />);

    await userEvent.click(rowOf("bot-1").getByRole("button", { name: "More actions for bot-1" }));
    await userEvent.click(await screen.findByRole("menuitem", { name: "Not a person" }));
    const confirm = within(screen.getByRole("alertdialog", { name: "Mark bot-1 (github) as not a person?" }));
    expect(confirm.getByText("This account stays out of the metrics of every person. You can assign it to a person later.")).toBeInTheDocument();
    await userEvent.click(confirm.getByRole("button", { name: "Cancel" }));

    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(workbench.exclude).not.toHaveBeenCalled();
  });

  it("asks before Not a person in a row's menu takes the account from its person", async () => {
    render(<Workbench />);

    await userEvent.click(rowOf("cy@example.com").getByRole("button", { name: "More actions for cy@example.com" }));
    await userEvent.click(await screen.findByRole("menuitem", { name: "Not a person" }));
    const confirm = within(screen.getByRole("alertdialog", { name: "Mark cy@example.com (github) as not a person?" }));
    expect(
      confirm.getByText("This account stays out of the metrics of every person. Dan Ito holds this account today. You can assign it to a person later."),
    ).toBeInTheDocument();
    expect(workbench.exclude).not.toHaveBeenCalled();

    await userEvent.click(confirm.getByRole("button", { name: "Mark as not a person" }));
    expect(workbench.exclude).toHaveBeenCalledOnce();
    expect(workbench.exclude).toHaveBeenCalledWith(expect.objectContaining({ account: expect.objectContaining({ id: "cy" }) }));
  });

  it("puts Open details first in a row's menu, apart from the decisions", async () => {
    render(<Workbench />);

    await userEvent.click(rowOf("bo@example.com").getByRole("button", { name: "More actions for bo@example.com" }));
    const menu = within(await screen.findByRole("menu"));

    expect(menu.getAllByRole("menuitem").map((each) => each.textContent)).toEqual([
      "Open details",
      "Not a person",
      "Merge the suggested people",
      "Make a separate person",
    ]);
    const [openDetails, notAPerson] = menu.getAllByRole("menuitem");
    const separator = menu.getByRole("separator");
    expect(openDetails!.compareDocumentPosition(separator) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(separator.compareDocumentPosition(notAPerson!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it.each([
    ["two suggested people", "bo@example.com", true],
    ["one suggested person", "ann@example.com", false],
  ])("offers a merge in the menu of a row with %s", async (_case, label, offered) => {
    render(<Workbench />);

    await userEvent.click(rowOf(label).getByRole("button", { name: `More actions for ${label}` }));
    await screen.findByRole("menuitem", { name: "Open details" });

    expect(Boolean(screen.queryByRole("menuitem", { name: "Merge the suggested people" }))).toBe(offered);
  });
});

describe("ticked rows", () => {
  it("ticks every row the filter shows from the header", async () => {
    portalRouter.set({ kind: "no_match" });
    render(<Workbench />);

    await userEvent.click(screen.getByRole("checkbox", { name: "Select every row shown" }));

    expect(screen.getByRole("region", { name: "2 selected" })).toBeInTheDocument();
  });

  it("keeps the selection bar out of the table and its row count", async () => {
    render(<Workbench />);
    const table = screen.getByRole("table");
    const rowcount = table.getAttribute("aria-rowcount");

    const tick = within(table).getAllByRole("checkbox", { name: /^Select / })[1]!;
    await userEvent.click(tick);

    expect(table).not.toContainElement(screen.getByRole("region", { name: "1 selected" }));
    expect(table).toHaveAttribute("aria-rowcount", rowcount);
    expect(tick).toHaveFocus();
  });

  describe("the person list of Assign to…", () => {
    const open = async () => {
      render(<Workbench />);
      await userEvent.click(screen.getByRole("checkbox", { name: "Select bo@example.com" }));
      await userEvent.click(screen.getByRole("checkbox", { name: "Select bot-1" }));
      await userEvent.click(screen.getByRole("button", { name: "Assign to…" }));
      const dialog = within(screen.getByRole("dialog", { name: "Assign 2 accounts to a person" }));
      const search = dialog.getByRole("combobox", { name: /Search people/ });
      await waitFor(() => expect(search).toHaveFocus());
      return dialog;
    };

    it("is a list box the arrow keys move through, and Enter opens the confirm for the highlighted person", async () => {
      const dialog = await open();

      expect(dialog.getByRole("listbox")).toBeInTheDocument();
      expect(dialog.getAllByRole("option").map((option) => option.textContent)).toEqual(["CCCarol ChenEngineer", "DIDan Ito"]);
      await userEvent.keyboard("{ArrowDown}");
      await waitFor(() => expect(dialog.getByRole("option", { name: /Dan Ito/ })).toHaveAttribute("data-highlighted"));
      await userEvent.keyboard("{Enter}");

      expect(await screen.findByRole("alertdialog", { name: "Assign 2 accounts to Dan Ito?" })).toBeInTheDocument();
      expect(workbench.bind).not.toHaveBeenCalled();
    });

    it("opens the confirm for the first result on Enter after the admin types", async () => {
      const dialog = await open();

      await userEvent.keyboard("eve");
      await waitFor(() => expect(dialog.getByRole("option", { name: /Eve Park/ })).toHaveAttribute("data-highlighted"));
      await userEvent.keyboard("{Enter}");

      expect(await screen.findByRole("alertdialog", { name: "Assign 2 accounts to Eve Park?" })).toBeInTheDocument();
      expect(workbench.bind).not.toHaveBeenCalled();
    });

    it("opens no confirm on an Enter typed before the search answers, and keeps the search", async () => {
      const dialog = await open();
      const search = dialog.getByRole("combobox", { name: /Search people/ });

      const user = await typeBeforeTheSearchAnswers("eve{Enter}");

      expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
      expect(search).toHaveValue("eve");
      expect(highlighted()).toEqual([]);
      expect(offered()).toEqual([]);
      letTheSearchAnswer();

      expect(dialog.getByRole("option", { name: /Eve Park/ })).toHaveAttribute("data-highlighted");
      await user.keyboard("{Enter}");
      expect(await screen.findByRole("alertdialog", { name: "Assign 2 accounts to Eve Park?" })).toBeInTheDocument();
      expect(workbench.bind).not.toHaveBeenCalled();
    });

    it("says what to type when no person is suggested for the selected rows", async () => {
      render(<Workbench />);
      await userEvent.click(screen.getByRole("checkbox", { name: "Select bot-1" }));
      await userEvent.click(screen.getByRole("button", { name: "Assign to…" }));

      expect(within(screen.getByRole("dialog")).getByRole("status")).toHaveTextContent(/^Type a name or email/);
    });

    it("closes on Escape from the search and picks nobody", async () => {
      await open();

      await userEvent.keyboard("{Escape}");

      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
      expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    });
  });

  it("moves the focus to the header tick when the selection is cleared", async () => {
    render(<Workbench />);
    await userEvent.click(screen.getByRole("checkbox", { name: "Select cy@example.com" }));

    await userEvent.click(screen.getByRole("button", { name: "Clear selection" }));

    expect(screen.queryByRole("region", { name: /selected/ })).not.toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "Select every row shown" })).toHaveFocus();
  });

  it("assigns each ticked row to the person in its row after one confirm", async () => {
    render(<Workbench />);
    await userEvent.click(screen.getByRole("checkbox", { name: "Select every row shown" }));

    await userEvent.click(screen.getByRole("button", { name: "Confirm 2 of 4" }));
    const confirm = screen.getByRole("alertdialog", { name: "Confirm 3 accounts?" });
    await userEvent.click(within(confirm).getByRole("button", { name: "Confirm" }));

    expect(workbench.bind).toHaveBeenCalledOnce();
    expect(workbench.bind).toHaveBeenCalledWith(expect.objectContaining({
      bindings: [
        { account: expect.objectContaining({ id: "cy" }), person_id: DAN.person_id },
        { account: expect.objectContaining({ id: "ann-gh" }), person_id: CAROL.person_id },
        { account: expect.objectContaining({ id: "ann-gl" }), person_id: CAROL.person_id },
      ],
    }));
    await waitFor(() => expect(screen.getByRole("region", { name: "2 selected" })).toBeInTheDocument());
  });

  it("puts the focus on Assign to… after it confirms only some ticked rows, and keeps it there once they leave", async () => {
    workbench.bind.mockReset().mockResolvedValue({ applied: 0, already_decided: 0, items: [] });
    render(<Workbench />);
    await userEvent.click(screen.getByRole("checkbox", { name: "Select every row shown" }));

    await userEvent.click(screen.getByRole("button", { name: "Confirm 2 of 4" }));
    await userEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    act(() => publish([BO, BOT]));

    const bar = within(screen.getByRole("region", { name: "2 selected" }));
    await waitFor(() => expect(bar.getByRole("button", { name: "Assign to…" })).toHaveFocus());
  });

  it("leaves the focus in the search after a partial bulk confirm, so a typed Enter decides nothing", async () => {
    publish([CY, ANN_GH, ANN_GL, BOT]);
    render(<Workbench />);
    await userEvent.click(screen.getByRole("checkbox", { name: "Select cy@example.com" }));
    await userEvent.click(screen.getByRole("checkbox", { name: "Select bot-1" }));
    await userEvent.click(screen.getByRole("button", { name: "Confirm 1 of 2" }));
    await userEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(screen.getByRole("region", { name: "1 selected" })).toBeInTheDocument());

    const search = screen.getByRole("searchbox");
    await userEvent.type(search, "ann{Enter}");

    expect(search).toHaveFocus();
    expect(workbench.bind).toHaveBeenCalledOnce();
  });

  it("marks every ticked account as not a person and clears the bar", async () => {
    render(<Workbench />);

    await userEvent.click(screen.getByRole("checkbox", { name: "Select every row shown" }));
    const bar = within(screen.getByRole("region", { name: "4 selected" }));
    await userEvent.click(bar.getByRole("button", { name: "Not a person" }));
    await userEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Mark as not a person" }));

    expect(workbench.exclude).toHaveBeenCalledTimes(5);
    await waitFor(() => expect(screen.getByText("Nothing to review")).toBeInTheDocument());
    expect(screen.queryByRole("region", { name: /selected/ })).not.toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("searchbox")).toHaveFocus());
  });

  it("moves the focus to the action of the first row left after a bulk action", async () => {
    render(<Workbench />);
    await userEvent.click(screen.getByRole("checkbox", { name: "Select bo@example.com" }));
    await userEvent.click(screen.getByRole("checkbox", { name: "Select cy@example.com" }));

    const bar = within(screen.getByRole("region", { name: "2 selected" }));
    await userEvent.click(bar.getByRole("button", { name: "Not a person" }));
    await userEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Mark as not a person" }));

    await waitFor(() => expect(screen.queryByRole("region", { name: /selected/ })).not.toBeInTheDocument());
    await waitFor(() => expect(action("ann@example.com")).toHaveFocus());
  });

  it.each<[string, () => Promise<void> | void]>([
    ["the search", () => userEvent.type(screen.getByRole("searchbox"), "example")],
    ["the review filter", () => userEvent.click(screen.getByRole("button", { name: /^To confirm1/ }))],
    ["the sources filter", () => act(() => portalRouter.set({ src: "github" }))],
  ])("clears the ticks when %s changes", async (_case, change) => {
    render(<Workbench />);
    await userEvent.click(screen.getByRole("checkbox", { name: "Select cy@example.com" }));
    expect(screen.getByRole("region", { name: "1 selected" })).toBeInTheDocument();

    await change();

    expect(screen.queryByRole("region", { name: /selected/ })).not.toBeInTheDocument();
  });

  it("drops the tick of a row that leaves the table", async () => {
    render(<Workbench />);
    await userEvent.click(screen.getByRole("checkbox", { name: "Select bo@example.com" }));
    await userEvent.click(screen.getByRole("checkbox", { name: "Select cy@example.com" }));

    act(() => publish([ANN_GH, ANN_GL, CY, BOT]));
    act(() => publish([ANN_GH, ANN_GL, BO, CY, BOT]));

    expect(screen.getByRole("region", { name: "1 selected" })).toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "Select bo@example.com" })).not.toBeChecked();
  });

  it("drops the tick of a row when an account with the same email joins it", async () => {
    render(<Workbench />);
    await userEvent.click(screen.getByRole("checkbox", { name: "Select bo@example.com" }));

    act(() => publish([ANN_GH, ANN_GL, BO, BO_GL, CY, BOT]));

    expect(screen.queryByRole("region", { name: /selected/ })).not.toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "Select bo@example.com" })).not.toBeChecked();
  });
});

describe("the row drawer", () => {
  it("opens from the account cell and replaces the URL entry", async () => {
    render(<Workbench />);

    await userEvent.click(rowOf("bo@example.com").getByRole("button", { name: /^bo@example\.com/ }));

    expect(within(drawer()).getByRole("heading", { name: "bo@example.com" })).toBeInTheDocument();
    expect(portalRouter.pathname).toBe(`/manage/identities/review/${accountKey(BO)}`);
    expect(portalRouter.navigations.at(-1)?.replace).not.toBe(true);
  });

  it("takes the focus itself on open, so the Enter that opened it decides nothing", async () => {
    render(<Workbench />);

    rowOf("cy@example.com").getByRole("button", { name: /^cy@example\.com/ }).focus();
    await userEvent.keyboard("{Enter}");
    await waitFor(() => expect(drawer()).toHaveFocus());
    await userEvent.keyboard("{Enter}");

    expect(workbench.bind).not.toHaveBeenCalled();
  });

  it("opens from the menu", async () => {
    render(<Workbench />);

    await userEvent.click(rowOf("cy@example.com").getByRole("button", { name: "More actions for cy@example.com" }));
    await userEvent.click(await screen.findByRole("menuitem", { name: "Open details" }));

    expect(within(drawer()).getByRole("heading", { name: "cy@example.com" })).toBeInTheDocument();
  });

  it("opens the row of an account a link names", () => {
    portalRouter.go(`/manage/identities/review/${encodePathValue(accountKey(ANN_GL))}`);
    render(<Workbench />);

    expect(within(drawer()).getByRole("heading", { name: "ann@example.com" })).toBeInTheDocument();
  });

  it("opens an account that is not in the loaded queue at its own path", async () => {
    portalRouter.go(`/manage/identities/review/${encodePathValue("github:s1:zz")}`);
    portalRouter.set({ find: "zz", kind: "no_match" });
    render(<Workbench />);

    await waitFor(() =>
      expect(portalRouter.navigations.at(-1)).toMatchObject({
        to: "/manage/identities/accounts/$",
        params: { _splat: "github:s1:zz" },
        replace: true,
      }),
    );
    expect(portalRouter.search).toEqual({ find: "zz" });
    expect(screen.queryByText("You cannot open this page.")).not.toBeInTheDocument();
  });

  it("closes after a decision in it and moves the focus to the row in its place", async () => {
    portalRouter.go(`/manage/identities/review/${encodePathValue(accountKey(CY))}`);
    render(<Workbench />);

    await userEvent.click(within(drawer()).getByRole("button", { name: "Confirm Dan Ito" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(workbench.bind).toHaveBeenCalledOnce();
    expect(portalRouter.pathname).toBe("/manage/identities");
    await waitFor(() => expect(action("ann@example.com")).toHaveFocus());
  });

  it("closes after a decision on part of its accounts, while the row stays", async () => {
    portalRouter.go(`/manage/identities/review/${encodePathValue(accountKey(ANN_GH))}`);
    render(<Workbench />);

    await userEvent.click(within(drawer()).getByRole("checkbox", { name: "Include github · ann-gh in the decision" }));
    const suggested = within(drawer()).getByRole("list", { name: "Suggested people" });
    await userEvent.click(within(suggested).getByRole("button", { name: "Assign" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(portalRouter.pathname).toBe("/manage/identities");
    expect(screen.getByRole("checkbox", { name: "Select ann@example.com" })).toBeInTheDocument();

    const search = screen.getByRole("searchbox");
    search.focus();
    act(() => publish([BO, CY, BOT]));
    expect(search).toHaveFocus();
  });

  it.each<[string, () => Promise<void> | void]>([
    ["the review filter", () => act(() => portalRouter.set({ kind: "confirm" }))],
    ["the sources filter", () => act(() => portalRouter.set({ src: "gitlab" }))],
  ])("closes when %s hides its row and stays in review", async (_case, change) => {
    portalRouter.go(`/manage/identities/review/${encodePathValue(accountKey(BO))}`);
    render(<Workbench />);
    expect(drawer()).toBeInTheDocument();

    await change();

    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(portalRouter.pathname).toBe("/manage/identities");
    expect(portalRouter.pathname).toBe("/manage/identities");
  });

  it("closes while a new sources filter loads and stays in review once its rows arrive", () => {
    portalRouter.go(`/manage/identities/review/${encodePathValue(accountKey(BO))}`);
    render(<Workbench />);

    workbench.waiting = "gitlab";
    act(() => portalRouter.set({ src: "gitlab" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

    workbench.waiting = null;
    act(() => publish([ANN_GH, ANN_GL, BO, CY, BOT]));
    expect(portalRouter.pathname).toBe("/manage/identities");
    expect(portalRouter.pathname).toBe("/manage/identities");
  });

  it("assigns the person picked in its search", async () => {
    portalRouter.go(`/manage/identities/review/${encodePathValue(accountKey(BOT))}`);
    render(<Workbench />);

    await userEvent.click(within(drawer()).getByRole("combobox", { name: "Assign to" }));
    await userEvent.type(await screen.findByRole("combobox", { name: /Search people/ }), "eve");
    await userEvent.click(await screen.findByRole("option", { name: /Eve Park/ }));
    await userEvent.click(within(drawer()).getByRole("button", { name: "Assign Eve Park" }));

    expect(workbench.bind).toHaveBeenCalledWith(expect.objectContaining({
      bindings: [{ account: expect.objectContaining({ id: "bot-1" }), person_id: EVE.person_id }],
    }));
  });
});
