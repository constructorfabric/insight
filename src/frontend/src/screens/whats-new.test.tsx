import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";

import "@/i18n";

import { TooltipProvider } from "@gears-frontx/ui-kit";
import { WhatsNewBody } from "@/screens/whats-new";

function sectionFor(label: string): HTMLElement {
  const section = screen.getByText(label).closest("section");
  if (!section) throw new Error(`no section headed "${label}"`);
  return section;
}

function renderScreen() {
  return render(
    <TooltipProvider>
      <WhatsNewBody />
    </TooltipProvider>
  );
}

describe("WhatsNewBody", () => {
  it("renders the release header and stamp", () => {
    renderScreen();
    expect(
      screen.getByRole("heading", { name: "What's new · 29 December 2026" })
    ).toBeInTheDocument();
    expect(screen.getByText("26.12.5")).toBeInTheDocument();
    expect(screen.queryByText("Highlights")).not.toBeInTheDocument();
    expect(screen.queryByText("Focus")).not.toBeInTheDocument();
  });

  it("groups the release into sections, as the written notes do", () => {
    renderScreen();
    const release = within(sectionFor("Improvements you'll notice"));
    for (const title of ["Connectors", "Collaboration"]) {
      expect(release.getByRole("heading", { name: title })).toBeInTheDocument();
    }
    for (const title of [
      "Set up connectors (administrators)",
      "Calendar Meeting Hours",
    ]) {
      expect(release.getByRole("heading", { name: title })).toBeInTheDocument();
    }
    expect(screen.queryByText("Git output")).not.toBeInTheDocument();
  });

  it("says why merged PRs lead over commits", async () => {
    const user = userEvent.setup();
    renderScreen();
    await user.click(
      screen.getByRole("button", { name: /What's new — 10 November 2026/ })
    );
    const entry = screen
      .getByRole("heading", { name: "Merged PRs over commits" })
      .closest("article");
    expect(entry).toHaveTextContent(
      /^Merged PRs over commitsCommit counts carry less weight/
    );
    expect(entry).toHaveTextContent("AI-assisted work");
    expect(entry).toHaveTextContent("PRs merged and PR size");
  });

  it("keeps smaller changes in a closed Other changes and fixes block", async () => {
    const user = userEvent.setup();
    renderScreen();

    const release = within(sectionFor("Improvements you'll notice"));
    const toggle = release.getByRole("button", {
      name: /Other changes and fixes/,
    });
    expect(screen.queryByRole("listitem")).not.toBeInTheDocument();

    await user.click(toggle);

    expect(
      release.getAllByRole("listitem").map((bullet) => bullet.textContent)
    ).toEqual([
      "Added Verification return rate: how often a check sends an issue back to work. It appears once your verification statuses are set up.",
      "Changed the descriptions of Git, CI, task, collaboration, wiki and AI metrics to say exactly what they count.",
      "Changed what happens to a removed connector: built-in pages drop its data, but some custom metrics can still count it.",
      "Fixed Reopen rate: a task counts as reopened only when finished work comes back within 14 days. Quick corrections and bulk moves do not count.",
    ]);
  });

  it("shows only the Connectors and Collaboration sections, in this order", () => {
    renderScreen();
    const order = within(sectionFor("Improvements you'll notice"))
      .getAllByRole("heading", { level: 4 })
      .map((heading) => heading.textContent);
    expect(order).toEqual([
      "Connectors",
      "Set up connectors (administrators)",
      "Collaboration",
      "Calendar Meeting Hours",
    ]);
  });

  it("leaves out alerts, which not every installation ships", () => {
    renderScreen();
    expect(screen.queryByText(/alert/i)).not.toBeInTheDocument();
  });

  it("carries no forward-looking section", () => {
    renderScreen();
    expect(screen.queryByText("Coming next")).not.toBeInTheDocument();
    expect(screen.queryByText("Still on our list")).not.toBeInTheDocument();
  });

  it("keeps earlier releases on the page, collapsed", async () => {
    const user = userEvent.setup();
    renderScreen();

    expect(screen.getByText("Earlier releases")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: /What's new — 8 November 2026/ })
    ).toHaveTextContent("26.11.3");
    const august = screen.getByRole("button", {
      name: /What's new — 31 August 2026/,
    });
    expect(august).toHaveTextContent("26.08");
    expect(august).toHaveTextContent("13 improvements");
    expect(
      screen.getByRole("button", { name: /What's new — 31 July 2026/ })
    ).toHaveTextContent("0.4.69");
    const entry = screen.getByRole("button", {
      name: /What's new — 13 July 2026/,
    });
    expect(entry).toHaveTextContent("0.3.42");
    expect(entry).toHaveTextContent("9 improvements");
    expect(
      screen.queryByRole("heading", { name: "Zoom meeting data restored" })
    ).not.toBeInTheDocument();

    await user.click(entry);

    expect(
      screen.getByRole("heading", { name: "Zoom meeting data restored" })
    ).toBeInTheDocument();
    expect(
      screen.getByRole("heading", {
        name: "Bitbucket pull requests now counted",
      })
    ).toBeInTheDocument();
  });

  it("groups an archived release into sections, like the current one", async () => {
    const user = userEvent.setup();
    renderScreen();

    const entry = screen.getByRole("button", {
      name: /What's new — 13 July 2026/,
    });
    await user.click(entry);

    const archived = within(entry.parentElement as HTMLElement);
    for (const title of [
      "Team dashboards",
      "Git & code reviews",
      "Task delivery",
      "Collaboration",
      "AI adoption",
    ]) {
      expect(
        archived.getByRole("heading", { name: title })
      ).toBeInTheDocument();
    }
  });

  it.each([
    ["22 December 2026", "26.12.4", "Old custom metrics API"],
    ["15 December 2026", "26.12.3", "Metrics view for everyone"],
    ["8 December 2026", "26.12.2", "Redrawn dashboards"],
    ["1 December 2026", "26.12.1", "Team over time"],
    ["24 November 2026", "26.11.12", "Chat active days"],
    ["17 November 2026", "26.11.11", "Old links and bookmarks"],
  ])("carries the %s release", async (date, release, highlight) => {
    const user = userEvent.setup();
    renderScreen();

    const entry = screen.getByRole("button", {
      name: (name) => name.startsWith(`What's new — ${date}`),
    });
    expect(entry).toHaveTextContent(release);
    await user.click(entry);

    const archived = within(entry.parentElement as HTMLElement);
    expect(
      archived.getByRole("heading", { name: highlight })
    ).toBeInTheDocument();
    expect(archived.getAllByRole("listitem").length).toBeGreaterThan(0);
    expect(entry.parentElement).not.toHaveTextContent("whats_new.");
  });

  it("carries the November 10 release's sections, entries and other changes", async () => {
    const user = userEvent.setup();
    renderScreen();

    const entry = screen.getByRole("button", {
      name: /What's new — 10 November 2026/,
    });
    expect(entry).toHaveTextContent("26.11.10");
    await user.click(entry);

    const archived = within(entry.parentElement as HTMLElement);
    const sections = ["People", "Development", "Delivery", "Connectors"];
    expect(
      archived
        .getAllByRole("heading")
        .map((heading) => heading.textContent)
        .filter((title) => sections.includes(title ?? ""))
    ).toEqual(sections);
    for (const title of [
      "Metrics view",
      "Merged PRs over commits",
      "Unattributed work",
      "HubSpot",
    ]) {
      expect(
        archived.getByRole("heading", { name: title })
      ).toBeInTheDocument();
    }
    expect(
      archived.getAllByRole("listitem").map((bullet) => bullet.textContent)
    ).toEqual([
      "Changed drill-downs for line, active-day, task and ratio metrics to list the commit, pull request or issue behind each value.",
      "Let employees with no reports build reports on themselves.",
      "Renamed “Needs attention” to “Worth a look”.",
      "Folded the Contribution breakdown and Data coverage pages into other pages. Git output shows each person's share of merged PRs, and each section names the sources that feed it.",
    ]);
  });

  it("carries the November 8 release's sections, entries and other changes", async () => {
    const user = userEvent.setup();
    renderScreen();

    const entry = screen.getByRole("button", {
      name: /What's new — 8 November 2026/,
    });
    expect(
      screen.queryByRole("heading", { name: "Custom dashboards" })
    ).not.toBeInTheDocument();

    await user.click(entry);

    const archived = within(entry.parentElement as HTMLElement);
    for (const title of [
      "Dashboards",
      "Collaboration",
      "Connectors",
      "AI & Cost",
      "New UI",
      "Custom dashboards",
      "Meeting counts",
      "Allure TestOps",
      "Codex spend",
      "Home",
    ]) {
      expect(
        archived.getByRole("heading", { name: title })
      ).toBeInTheDocument();
    }
    expect(
      archived.getAllByRole("listitem").map((bullet) => bullet.textContent)
    ).toEqual([
      "Added an expanded view for widgets.",
      "Added a time range picker to each custom dashboard.",
      "Gave Collaboration metrics clearer names: Focus Time is now Time Outside Meetings, and Email Read Actions is now Email Read Events.",
      "Split Meetings by kind and removed the Scheduled and Ad-hoc Meetings cards.",
    ]);
  });

  it("carries the August 31 release's own sections and entries", async () => {
    const user = userEvent.setup();
    renderScreen();

    const entry = screen.getByRole("button", {
      name: /What's new — 31 August 2026/,
    });
    expect(
      screen.queryByRole("heading", { name: "The pages the portal has now" })
    ).not.toBeInTheDocument();

    await user.click(entry);

    const archived = within(entry.parentElement as HTMLElement);
    for (const title of [
      "New UI",
      "Git",
      "Connectors",
      "Identity",
      "Data health",
      "Reports",
      "Sign-in",
    ]) {
      expect(
        archived.getByRole("heading", { name: title })
      ).toBeInTheDocument();
    }
    for (const title of [
      "The pages the portal has now",
      "Git data comes through our own proxy",
      "Jira: the whole data set, not just open issues",
      "Claude Team: seats and spend collected",
    ]) {
      expect(
        archived.getByRole("heading", { name: title })
      ).toBeInTheDocument();
    }
  });

  it("carries the July 31 release's own sections and entries", async () => {
    const user = userEvent.setup();
    renderScreen();

    const entry = screen.getByRole("button", {
      name: /What's new — 31 July 2026/,
    });
    await user.click(entry);

    const archived = within(entry.parentElement as HTMLElement);
    for (const title of ["New UI", "Dashboards", "Platform"]) {
      expect(
        archived.getByRole("heading", { name: title })
      ).toBeInTheDocument();
    }
    for (const title of [
      "We've moved to the new interface for good",
      "Activity over time, by repository",
      "Metric catalog",
      "“No data” instead of a misleading zero",
      "Steadier data across your connectors",
    ]) {
      expect(
        archived.getByRole("heading", { name: title })
      ).toBeInTheDocument();
    }
  });
});
