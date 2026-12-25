import type { ToOptions } from "@tanstack/react-router";

import { DIRECTIONS, lensBySlug, lensSlug } from "@/lib/portal/nav-model";
import { encodePathValue } from "@/lib/portal/path-value";

type SlugTable = readonly (readonly [slug: string, item: string])[];

export const HOME_VIEWS: SlugTable = [
  ["directions", "by-direction"],
  ["attention", "attention"],
];
const HOME_DEFAULT = "at-a-glance";

export const AI_VIEWS: SlugTable = [
  ["funnel", "adoption-funnel"],
  ["units", "by-unit-role"],
  ["tools", "per-tool"],
  ["autofix", "autofix"],
  ["audit", "ai-audit"],
  ["spend", "spend-by-tool"],
  ["costs", "cost-by-unit"],
  ["seats", "idle-seats"],
  ["credits", "credits"],
  ["pricing", "ai-pricing"],
];
const AI_DEFAULT = "overview";

export const REPORT_VIEWS: SlugTable = [
  ["builder", "report-builder"],
];

export const MANAGE_SURFACES: SlugTable = [
  ["connectors", "connector-health"],
  ["identities", "identities"],
  ["api-tokens", "api-tokens"],
  ["news", "whats-new"],
  ["usage", "platform-usage"],
];

export const TEAM_VIEWS: SlugTable = [
  ["roster", "employees"],
  ["metrics", "metrics"],
  ["over-time", "over-time"],
  ["score", "scoring"],
];
const TEAM_DEFAULT = "roster";

function itemOf(table: SlugTable, slug: string): string | undefined {
  return table.find(([candidate]) => candidate === slug)?.[1];
}

function slugOf(table: SlugTable, item: string): string | undefined {
  return table.find(([, candidate]) => candidate === item)?.[0];
}

export const homeItem = (slug: string) => itemOf(HOME_VIEWS, slug);
export const aiItem = (slug: string) => itemOf(AI_VIEWS, slug);
export const reportItem = (slug: string) => itemOf(REPORT_VIEWS, slug);
export const manageItem = (slug: string) => itemOf(MANAGE_SURFACES, slug);
export const teamItem = (slug: string) => itemOf(TEAM_VIEWS, slug);

export const sectionSlug = (section: string) => section.replaceAll("_", "-");
export const sectionOf = (slug: string) => slug.replaceAll("-", "_");

export function directionLens(
  dir: string,
  slug: string,
): { dir: string; lens: string } | undefined {
  const direction = DIRECTIONS.find((candidate) => candidate.id === dir);
  if (!direction) return undefined;
  const lens = lensBySlug(direction, slug);
  return lens ? { dir, lens } : undefined;
}

export type NavTarget =
  | { zone: "overview"; item?: string }
  | { zone: "directions"; dir?: string; lens?: string; repo?: string }
  | { zone: "aicost"; item?: string }
  | { zone: "person"; person: string; section?: string }
  | { zone: "people"; person?: string; item?: string }
  | { zone: "reports"; item?: string }
  | {
      zone: "manage";
      item?: string;
      account?: string;
      person?: string;
      review?: string;
    }
  | { zone: "custom"; folder?: string };

export interface NavLink {
  to: string;
  params: Record<string, string>;
}

function withView(base: string, table: SlugTable, item?: string, bare?: string): NavLink {
  const slug = item && item !== bare ? slugOf(table, item) : undefined;
  return slug
    ? { to: `${base}/$view`, params: { view: slug } }
    : { to: base, params: {} };
}

export function linkTo(target: NavTarget): ToOptions {
  // WORKAROUND: the router's literal route types cannot follow a path built at runtime.
  return pathOf(target) as ToOptions;
}

export function filledPath(target: NavTarget): string {
  const { to, params } = pathOf(target);
  const filled = Object.entries(params).reduce(
    (path, [key, value]) => (key === "_splat" ? path : path.replace(`$${key}`, value)),
    to,
  );
  return params._splat ? filled.replace(/\$$/, params._splat) : filled;
}

export function pathOf(target: NavTarget): NavLink {
  switch (target.zone) {
    case "overview":
      return withView("/home", HOME_VIEWS, target.item, HOME_DEFAULT);
    case "aicost":
      return withView("/explore/ai", AI_VIEWS, target.item, AI_DEFAULT);
    case "reports":
      return withView("/reports", REPORT_VIEWS, target.item);
    case "manage":
      return manageLink(target);
    case "custom":
      return target.folder
        ? { to: "/dashboards/folders/$folder", params: { folder: encodePathValue(target.folder) } }
        : { to: "/dashboards", params: {} };
    case "directions":
      return directionLink(target.dir, target.lens, target.repo);
    case "person":
      return target.section
        ? {
            to: "/people/$person/$section",
            params: { person: target.person, section: sectionSlug(target.section) },
          }
        : { to: "/people/$person", params: { person: target.person } };
    case "people": {
      if (target.item === "scoring") {
        return target.person
          ? { to: "/people/$person/work-profile", params: { person: target.person } }
          : { to: "/people/work-profiles", params: {} };
      }
      const slug =
        target.item && target.item !== TEAM_DEFAULT
          ? slugOf(TEAM_VIEWS, target.item)
          : undefined;
      if (!target.person) {
        return slug
          ? { to: "/people/team/$view", params: { view: slug } }
          : { to: "/people/team", params: {} };
      }
      return slug
        ? { to: "/people/$person/team/$view", params: { person: target.person, view: slug } }
        : { to: "/people/$person/team", params: { person: target.person } };
    }
  }
}

export interface NavLocation {
  zone: string;
  item: string | null;
  person: string | null;
  dir: string;
  lens: string;
}

export function locationOf(
  zone: string,
  fixedItem: string | undefined,
  params: Partial<Record<string, string>>,
): NavLocation {
  const base: NavLocation = { zone, item: fixedItem ?? null, person: null, dir: "", lens: "" };
  const { view, surface, section, person, dir, lens } = params;

  switch (zone) {
    case "overview":
      return { ...base, item: view ? (homeItem(view) ?? null) : HOME_DEFAULT };
    case "aicost":
      return { ...base, item: view ? (aiItem(view) ?? null) : AI_DEFAULT };
    case "reports":
      return { ...base, item: view ? (reportItem(view) ?? null) : base.item };
    case "manage":
      return { ...base, item: surface ? (manageItem(surface) ?? null) : base.item };
    case "directions":
      return {
        ...base,
        dir: dir ?? "",
        lens: (dir && lens && directionLens(dir, lens)?.lens) || "",
      };
    case "person":
      return { ...base, person: person ?? null, item: section ? sectionOf(section) : null };
    case "people":
      if (fixedItem === "scoring") {
        return { ...base, person: person ?? null, item: "scoring" };
      }
      return {
        ...base,
        person: person ?? null,
        item: view ? (teamItem(view) ?? null) : TEAM_DEFAULT,
      };
    default:
      return base;
  }
}

function manageLink(target: Extract<NavTarget, { zone: "manage" }>): NavLink {
  if (target.account) {
    return {
      to: "/manage/identities/accounts/$",
      params: { _splat: encodePathValue(target.account) },
    };
  }
  if (target.person) {
    return {
      to: "/manage/identities/people/$person",
      params: { person: target.person },
    };
  }
  if (target.review) {
    return {
      to: "/manage/identities/review/$",
      params: { _splat: encodePathValue(target.review) },
    };
  }
  const slug = target.item ? slugOf(MANAGE_SURFACES, target.item) : undefined;
  if (slug === "identities") return { to: "/manage/identities", params: {} };
  return slug
    ? { to: "/manage/$surface", params: { surface: slug } }
    : { to: "/manage", params: {} };
}

function directionLink(dir?: string, lens?: string, repo?: string): NavLink {
  if (!dir) return { to: "/explore", params: {} };
  if (lens && repo) {
    return {
      to: "/explore/$dir/$lens/$",
      params: { dir, lens: lensSlug(lens), _splat: encodePathValue(repo) },
    };
  }
  return lens
    ? { to: "/explore/$dir/$lens", params: { dir, lens: lensSlug(lens) } }
    : { to: "/explore/$dir", params: { dir } };
}
