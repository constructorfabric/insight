// @vitest-environment jsdom
import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";
import { QUEUE_FIRST_PAGE } from "@/api/identity-client";
import type { PortalSearch } from "@/lib/portal/portal-search";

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
vi.mock("@/components/portal/person-picker", () => ({
  PersonPicker: () => <div>person search</div>,
}));
vi.mock("@/components/portal/identities/find-scope", () => ({
  FindScope: ({ query, sources }: { query: string; sources: readonly string[] }) => (
    <div>
      find scope {query} {sources.join(",")}
    </div>
  ),
}));

import { ANN_GH, BO, BOT, CY, EVERY_ITEM, publish, resetWorkbench, workbench } from "@/test/identity-workbench";
import { portalRouter } from "@/test/portal-router";

import { Workbench } from "./workbench";

const labels = () =>
  screen
    .queryAllByRole("checkbox", { name: /^Select (?!every)/ })
    .map((box) => box.getAttribute("aria-label")?.replace(/^Select /, ""));
const chip = (name: RegExp) => screen.getByRole("button", { name });

beforeEach(() => {
  resetWorkbench();
});

describe("Workbench", () => {
  it("counts the rows to review on the scope control", () => {
    render(<Workbench />);

    expect(screen.getByRole("tab", { name: "To review 4" })).toHaveAttribute("aria-selected", "true");
  });

  it("says how many accounts have a person or are not a person, and leaves the review count to the tab", () => {
    render(<Workbench />);

    expect(screen.getByText("55 of 60 accounts have a person · 4 not a person")).toBeInTheDocument();
    expect(screen.queryByText(/accounts to review/)).not.toBeInTheDocument();
  });

  it("labels the counts that cover every source while a sources filter is on", () => {
    portalRouter.set({ src: "github" });
    render(<Workbench />);

    expect(
      screen.getByText("All sources: 55 of 60 accounts have a person, 4 not a person"),
    ).toBeInTheDocument();
  });

  it("lists every picked source, so the count on Sources counts only sources the admin can untick", async () => {
    portalRouter.set({ src: "github,jira" });
    render(<Workbench />);

    await userEvent.click(screen.getByRole("button", { name: "Sources · 2: github, jira" }));

    const ticked = screen.getAllByRole("checkbox", { checked: true }).map((box) => box.closest("label")?.textContent);
    expect(ticked).toEqual(["github", "jira"]);
  });

  it("marks a count the server cut short", () => {
    publish([ANN_GH, BO], { items_truncated: true });
    render(<Workbench />);

    expect(screen.getByRole("tab", { name: "To review 2+" })).toBeInTheDocument();
  });

  it("offers two scopes: the review table and find", () => {
    render(<Workbench />);

    expect(screen.getAllByRole("tab").map((tab) => tab.textContent?.trim())).toEqual(["To review 4", "Find"]);
  });

  it("opens find and keeps the search and sources", async () => {
    portalRouter.set({ find: "ann", src: "github", kind: "confirm" });
    const view = render(<Workbench />);

    await userEvent.click(screen.getByRole("tab", { name: "Find" }));

    expect(portalRouter.pathname).toBe("/manage/identities/find");
    expect(portalRouter.search).toEqual({ find: "ann", src: "github" });
    view.rerender(<Workbench scope="find" />);
    expect(screen.getByText("find scope ann github")).toBeInTheDocument();
  });

  it("searches people and accounts in find, with the sources filter and no review filter", () => {
    render(<Workbench scope="find" />);

    expect(
      screen.getByRole("searchbox", { name: "Search people and accounts by name, email or account" }),
    ).toHaveAttribute("placeholder", "Find people, accounts");
    expect(screen.getByRole("button", { name: /sources/i })).toBeInTheDocument();
    expect(screen.queryByRole("group", { name: "Filter by reason" })).not.toBeInTheDocument();
  });

  it("reads the find text from the URL after the page is open", () => {
    portalRouter.set({ find: "Alice" });
    render(<Workbench scope="find" />);

    expect(
      screen.getByRole("searchbox", { name: "Search people and accounts by name, email or account" }),
    ).toHaveValue("Alice");
    expect(screen.getByText("find scope Alice")).toBeInTheDocument();

    act(() => portalRouter.set({ find: "Bob" }));

    expect(
      screen.getByRole("searchbox", { name: "Search people and accounts by name, email or account" }),
    ).toHaveValue("Bob");
    expect(screen.getByText("find scope Bob")).toBeInTheDocument();
  });

  describe("the review filter", () => {
    it("counts the rows of each reason and keeps a reason with no rows on screen, disabled", () => {
      publish([ANN_GH, BO, BOT]);
      render(<Workbench />);

      const chips = within(screen.getByRole("group", { name: "Filter by reason" }));
      expect(chips.getAllByRole("button").map((each) => each.textContent)).toEqual([
        "All3",
        "Email conflict1",
        "To confirm0",
        "No match2",
      ]);
      expect(chip(/^All/)).toHaveAttribute("aria-pressed", "true");
      expect(chip(/^To confirm/)).toBeDisabled();
    });

    it("shows only the rows of the chosen reason and keeps it in the URL", async () => {
      render(<Workbench />);

      await userEvent.click(chip(/^No match/));

      expect(labels()).toEqual(["ann@example.com", "bot-1"]);
      expect(portalRouter.search.kind).toBe("no_match");
      expect(portalRouter.navigations.at(-1)).toMatchObject({ replace: true });

      await userEvent.click(chip(/^All/));
      expect(labels()).toHaveLength(4);
      expect(portalRouter.search.kind).toBeUndefined();
    });

    it("reads the chosen reason from a link", () => {
      portalRouter.set({ kind: "confirm" });
      render(<Workbench />);

      expect(labels()).toEqual(["cy@example.com"]);
    });

    it("keeps the chosen reason on screen when the search leaves it no rows", async () => {
      portalRouter.set({ kind: "confirm" });
      render(<Workbench />);

      await userEvent.type(screen.getByRole("searchbox"), "bo@");

      expect(chip(/^To confirm/)).toHaveTextContent("To confirm0");
      expect(screen.getByText("No accounts match")).toBeInTheDocument();

      await userEvent.click(screen.getByRole("button", { name: "Clear search" }));
      expect(screen.getByRole("searchbox")).toHaveValue("");
      expect(screen.getByRole("searchbox")).toHaveFocus();
      expect(labels()).toEqual(["cy@example.com"]);
    });

    it.each<[string, Partial<PortalSearch>, string, string, string]>([
      ["the search alone", {}, "zzz", "No account to review matches the search.", "Clear search"],
      ["the search and the reason", { kind: "confirm" }, "zzz", "No account to review matches the search and the reason.", "Clear search"],
      ["the reason alone", { kind: "confirm" }, "", "No account to review has this reason.", "Show all reasons"],
    ])("names only %s when nothing matches", async (_case, search, typed, description, action) => {
      portalRouter.set(search);
      publish([ANN_GH, BO]);
      render(<Workbench />);
      if (typed) await userEvent.type(screen.getByRole("searchbox"), typed);

      expect(screen.getByText(description)).toBeInTheDocument();
      expect(screen.getByRole("button", { name: action })).toBeInTheDocument();
    });

    it("offers to clear the sources, not to say nothing waits, when the chosen sources have no row", async () => {
      portalRouter.set({ src: "gitlab" });
      publish([]);
      render(<Workbench />);

      expect(screen.queryByText("Nothing to review")).not.toBeInTheDocument();
      expect(screen.getByText("No account from the chosen sources needs review.")).toBeInTheDocument();
      await userEvent.click(screen.getByRole("button", { name: "Clear filter" }));
      expect(portalRouter.search.src).toBeUndefined();
      expect(screen.getByRole("searchbox")).toHaveFocus();
    });

    it("offers every reason when the chosen reason has no rows left", async () => {
      portalRouter.set({ kind: "confirm" });
      publish([ANN_GH, BO]);
      render(<Workbench />);

      expect(screen.getByText("No accounts match")).toBeInTheDocument();
      await userEvent.click(screen.getByRole("button", { name: "Show all reasons" }));
      expect(portalRouter.search.kind).toBeUndefined();
      expect(screen.getByRole("searchbox")).toHaveFocus();
    });

    it("counts only the rows the search leaves", async () => {
      render(<Workbench />);

      await userEvent.type(screen.getByRole("searchbox"), "example.com");

      expect(chip(/^All/)).toHaveTextContent("All3");
      expect(screen.queryByRole("button", { name: /^No match/ })).toHaveTextContent("No match1");
      expect(portalRouter.search.find).toBe("example.com");
    });
  });

  describe("loading and errors", () => {
    it("shows no row of the old sources filter while the new one loads", () => {
      render(<Workbench />);
      expect(labels()).toHaveLength(4);

      workbench.waiting = "gitlab";
      act(() => portalRouter.set({ src: "gitlab" }));
      expect(screen.queryByRole("table")).not.toBeInTheDocument();

      workbench.waiting = null;
      act(() => publish(EVERY_ITEM));
      expect(labels()).toEqual(["ann@example.com"]);
    });

    it("shows the error with a retry and no row when a read fails", async () => {
      const view = render(<Workbench />);

      workbench.isError = true;
      view.rerender(<Workbench />);

      expect(screen.getByText("The list of accounts to review did not load.")).toBeInTheDocument();
      expect(screen.queryByRole("table")).not.toBeInTheDocument();
      await userEvent.click(screen.getByRole("button", { name: /retry/i }));
      expect(workbench.refetch).toHaveBeenCalledOnce();
    });

    it("asks for a longer list while the server holds more rows", async () => {
      publish([ANN_GH], { items_truncated: true });
      render(<Workbench />);
      expect(workbench.read).toHaveBeenLastCalledWith(QUEUE_FIRST_PAGE);

      await userEvent.click(screen.getByRole("button", { name: "Show more" }));

      expect(workbench.read).toHaveBeenLastCalledWith(QUEUE_FIRST_PAGE * 2);
    });

    it("goes back to the first rows when the longer list does not load", async () => {
      publish([ANN_GH], { items_truncated: true });
      const view = render(<Workbench />);
      await userEvent.click(screen.getByRole("button", { name: "Show more" }));

      workbench.isError = true;
      view.rerender(<Workbench />);
      expect(screen.getByText(/the longer list did not load/i)).toBeInTheDocument();
      await userEvent.click(screen.getByRole("button", { name: /retry/i }));

      expect(workbench.read).toHaveBeenLastCalledWith(QUEUE_FIRST_PAGE);
      expect(workbench.refetch).not.toHaveBeenCalled();
    });

    it("warns when the server read only part of the accounts", () => {
      publish([ANN_GH], { truncated: true });
      render(<Workbench />);

      expect(screen.getByText(/these counts do not cover all accounts/i)).toBeInTheDocument();
    });

    it("says when nothing waits for review", () => {
      publish([]);
      render(<Workbench />);

      expect(screen.getByText("Nothing to review")).toBeInTheDocument();
      expect(screen.queryByRole("table")).not.toBeInTheDocument();
    });
  });

  it("keeps the order of reasons by priority in one table", () => {
    publish([BOT, ANN_GH, CY, BO]);
    render(<Workbench />);

    expect(labels()).toEqual(["bo@example.com", "cy@example.com", "ann@example.com", "bot-1"]);
  });
});
