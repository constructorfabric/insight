import { describe, expect, it } from "vitest";

import i18n from "@/i18n";
import { resolveText } from "@/i18n/localized-text";

import {
  defaultZoneItem,
  manageGroupsFor,
  manageLandingItem,
  orderByReadiness,
  partitionByReadiness,
  peopleItemsFor,
  resolveZoneItem,
  teamViewItem,
  ZONES,
  zoneItems,
} from "./nav-model";
import { EMPTY_NAV_PATHS, EMPTY_NAV_POLICY, parseNavPaths, parseNavPolicy } from "./nav-policy";

const defaults = ZONES.map((z) => [z.id, defaultZoneItem(z.id)] as const);

const openable = (zone: string) => partitionByReadiness(zoneItems(zone), false).live;

describe("zone item defaults", () => {
  it("open each zone on its first catalog entry", () => {
    expect(Object.fromEntries(defaults)).toEqual({
      overview: "at-a-glance",
      directions: null,
      person: null,
      people: "roster",
      aicost: "overview",
      reports: "report-builder",
      custom: null,
      manage: "whats-new",
    });
  });

  it("name an item the pane always renders", () => {
    for (const [zone, id] of defaults) {
      if (id == null) continue;
      expect(openable(zone).map((i) => i.id), zone).toContain(id);
    }
  });

  it("are null only where the zone lists nothing to open", () => {
    for (const [zone, id] of defaults) {
      expect(id === null, zone).toBe(openable(zone).length === 0);
    }
  });

  it("name an item every viewer can see, not an admin-only one", () => {
    for (const [zone, id] of defaults) {
      expect(zoneItems(zone).find((i) => i.id === id)?.adminOnly, zone).toBeFalsy();
    }
  });
});

describe("readiness", () => {
  const rows = [
    { id: "install-planned", readiness: "planned" as const },
    { id: "live" },
  ];
  const ids = (items: readonly { id: string }[]) => items.map((i) => i.id);

  it("orders live rows before install-planned ones", () => {
    expect(ids(orderByReadiness(rows, true))).toEqual(["live", "install-planned"]);
    expect(ids(orderByReadiness(rows, false))).toEqual(["live"]);
  });
});

describe("the retired zones", () => {
  it("no longer lists Scorecard", () => {
    expect(ZONES.map((z) => z.id)).not.toContain("scorecard");
  });
});

describe("resolveZoneItem", () => {
  it("keeps an item the zone lists", () => {
    expect(resolveZoneItem("overview", "by-direction")).toBe("by-direction");
  });

  it("sends a link to the dropped Overview Trend to At a glance", () => {
    expect(resolveZoneItem("overview", "trend")).toBe("at-a-glance");
  });

  it("sends a link to the dropped Contribution breakdown to At a glance", () => {
    expect(resolveZoneItem("overview", "contribution")).toBe("at-a-glance");
  });

  it("falls back for an item that belongs to another zone", () => {
    expect(resolveZoneItem("people", "by-direction")).toBe("roster");
  });

  it("falls back when the URL names none", () => {
    expect(resolveZoneItem("aicost", null)).toBe("overview");
  });

  it("keeps a Manage item the URL names, and falls back for one it does not", () => {
    expect(resolveZoneItem("manage", "connector-health")).toBe("connector-health");
    expect(resolveZoneItem("manage", "by-direction")).toBe("whats-new");
  });

  it("stays null for a zone with no catalog items", () => {
    expect(resolveZoneItem("person", null)).toBeNull();
  });
});

describe("manageGroupsFor", () => {
  const labelsOf = (isAdmin: boolean) =>
    Object.fromEntries(
      manageGroupsFor({ isAdmin }).map((g) => [
        resolveText(i18n.t, g.label!),
        g.items.map((i) => resolveText(i18n.t, i.label)),
      ]),
    );

  it("groups an admin's pane into Data, People & access and Platform", () => {
    expect(labelsOf(true)).toEqual({
      Data: ["Connectors"],
      "People & access": ["Identities · roles & taxonomy", "API tokens"],
      Platform: ["What's new", "Platform usage"],
    });
  });

  it("drops exactly the gated surfaces for everyone else", () => {
    expect(labelsOf(false)).toEqual({
      Platform: ["What's new"],
    });
  });
});

describe("manageLandingItem", () => {
  const plannedOnly = (...paths: string[]) => ({
    hide: EMPTY_NAV_PATHS,
    planned: parseNavPaths(paths, "planned"),
  });

  it("opens Connectors for an admin", () => {
    expect(
      manageLandingItem({ isAdmin: true }, EMPTY_NAV_POLICY),
    ).toBe("connector-health");
  });

  it("opens the first surface a non-admin can see", () => {
    expect(
      manageLandingItem({ isAdmin: false }, EMPTY_NAV_POLICY),
    ).toBe("whats-new");
  });

  it("skips a surface the instance marks planned, as the pane does", () => {
    expect(
      manageLandingItem(
        { isAdmin: true },
        plannedOnly("zone:manage/item:connector-health"),
      ),
    ).toBe("identities");
  });

  it("is null when the viewer's pane lists nothing to open", () => {
    expect(
      manageLandingItem(
        { isAdmin: false },
        plannedOnly("zone:manage/item:whats-new"),
      ),
    ).toBeNull();
  });
});

describe("peopleItemsFor", () => {
  it("names the team views for an organisation with reporting lines", () => {
    const items = peopleItemsFor(false);

    expect(items.map((item) => item.id)).toEqual(["roster", "employees", "metrics", "scoring"]);
    expect(items.map((item) => resolveText(i18n.t, item.label))).toEqual(["My team", "Roster · by role", "Metrics view", "Work profiles"]);
  });

  it("names the same views for an organisation with no reporting lines", () => {
    const items = peopleItemsFor(true);

    expect(items.map((item) => item.id)).toEqual(["roster", "employees", "metrics", "scoring"]);
    expect(items.map((item) => resolveText(i18n.t, item.label))).toEqual(["Overview", "Roster", "Metrics view", "Work profiles"]);
  });

  it.each([false, true])(
    "keeps Metrics view and the own Work profile when the viewer cannot see other people (flat: %s)",
    (flat) => {
      const items = peopleItemsFor(flat, EMPTY_NAV_POLICY, { canSeeOthers: false, hasReports: false });

      expect(items.map((item) => item.id), `flat=${flat}`).toEqual(["metrics", "scoring"]);
      expect(items.map((item) => resolveText(i18n.t, item.label)), `flat=${flat}`).toEqual(["Metrics view", "Work profile"]);
    },
  );

  it.each([false, true])(
    "names Work profile for a viewer with no reports who can see other people (flat: %s)",
    (flat) => {
      const scoring = peopleItemsFor(flat, EMPTY_NAV_POLICY, { canSeeOthers: true, hasReports: false })
        .find((item) => item.id === "scoring");

      expect(resolveText(i18n.t, scoring!.label)).toBe("Work profile");
    },
  );

  it.each([false, true])("lists a planned Scoring only while planned sections are on (flat: %s)", (flat) => {
    const policy = parseNavPolicy({ planned: ["zone:people/item:scoring"] });
    const ids = (showPlanned: boolean) =>
      orderByReadiness(peopleItemsFor(flat, policy), showPlanned).map((item) => item.id);

    expect(ids(false)).toEqual(["roster", "employees", "metrics"]);
    expect(ids(true)).toEqual(["roster", "employees", "metrics", "scoring"]);
  });
});

describe("teamViewItem", () => {
  const myTeamPlanned = parseNavPolicy({ planned: ["zone:people/item:roster"] });

  it("opens My team while the install leaves it live", () => {
    expect(teamViewItem("roster", false, EMPTY_NAV_POLICY)).toBe("roster");
  });

  it("opens My team while the install plans it and planned sections are on", () => {
    expect(teamViewItem("roster", true, myTeamPlanned)).toBe("roster");
  });

  it("opens the first live team view on a planned My team while planned sections are off", () => {
    expect(teamViewItem("roster", false, myTeamPlanned)).toBe("employees");
  });

  it.each([
    ["planned, with planned sections off", { planned: ["zone:people/item:metrics"] }, false, "roster"],
    ["planned, with planned sections on", { planned: ["zone:people/item:metrics"] }, true, "over-time"],
    ["hidden", { hide: ["zone:people/item:metrics"] }, true, "roster"],
    ["live", {}, false, "over-time"],
  ])("opens Team over time as Metrics view allows: %s", (_state, policy, showPlanned, opened) => {
    expect(teamViewItem("over-time", showPlanned, parseNavPolicy(policy))).toBe(opened);
  });

  it.each(["roster", "employees", "over-time"])("opens My team for %s when no team view is live", (item) => {
    const planned = ["roster", "employees", "metrics", "median-by-role", "scoring"];
    const policy = parseNavPolicy({ planned: planned.map((id) => `zone:people/item:${id}`) });

    expect(teamViewItem(item, false, policy)).toBe("roster");
  });

  it("keeps a live team view the URL names", () => {
    expect(teamViewItem("metrics", false, myTeamPlanned)).toBe("metrics");
  });
});
