import {
  CHART_SLOTS,
  type ChartSlot,
  type HueFamily,
} from "@/lib/chart-palette";

export const BRAND_BY_SEED: ReadonlyMap<string, ChartSlot> = new Map<
  string,
  ChartSlot
>([
  ["slack", { color: "var(--brand-slack)", family: "purple" }],
  ["m365", { color: "var(--brand-m365)", family: "orange" }],
  ["zoom", { color: "var(--brand-zoom)", family: "blue" }],
  ["zulip", { color: "var(--brand-zulip)", family: "green" }],
  ["zulip_proxy", { color: "var(--brand-zulip)", family: "green" }],
  ["github", { color: "var(--brand-github)", family: "neutral" }],
  ["gitlab", { color: "var(--brand-gitlab)", family: "orange" }],
  ["bitbucket_cloud", { color: "var(--brand-bitbucket)", family: "blue" }],
  [
    "bitbucket_server",
    { color: "var(--brand-bitbucket-server)", family: "blue" },
  ],
  ["cursor", { color: "var(--brand-cursor)", family: "neutral" }],
  ["claude", { color: "var(--brand-claude)", family: "orange" }],
  ["claude_code", { color: "var(--brand-claude-code)", family: "orange" }],
  ["chatgpt", { color: "var(--brand-chatgpt)", family: "green" }],
  ["codex", { color: "var(--brand-codex)", family: "green" }],
  ["openai", { color: "var(--brand-openai)", family: "green" }],
  ["copilot", { color: "var(--brand-copilot)", family: "purple" }],
  ["jetbrains", { color: "var(--brand-jetbrains)", family: "pink" }],
  ["windsurf", { color: "var(--brand-windsurf)", family: "green" }],
  ["jira", { color: "var(--brand-jira)", family: "blue" }],
  ["youtrack", { color: "var(--brand-youtrack)", family: "pink" }],
  ["hubspot", { color: "var(--brand-hubspot)", family: "orange" }],
  ["salesforce", { color: "var(--brand-salesforce)", family: "cyan" }],
  ["jsm", { color: "var(--brand-jsm)", family: "blue" }],
  ["zendesk", { color: "var(--brand-zendesk)", family: "cyan" }],
  ["confluence", { color: "var(--brand-confluence)", family: "blue" }],
  ["outline", { color: "var(--brand-outline)", family: "neutral" }],
  ["allure", { color: "var(--brand-allure)", family: "lime" }],
  ["figma", { color: "var(--brand-figma)", family: "orange" }],
  ["bamboohr", { color: "var(--brand-bamboohr)", family: "lime" }],
  ["workday", { color: "var(--brand-workday)", family: "amber" }],
  ["ms_entra", { color: "var(--brand-ms-entra)", family: "cyan" }],
  ["ldap", { color: "var(--brand-ldap)", family: "neutral" }],
]);

const FILE_CATEGORY_BY_SEED: ReadonlyMap<string, ChartSlot> = new Map<
  string,
  ChartSlot
>([["vendored", { color: "var(--muted-foreground)", family: "neutral" }]]);

export function slotsClearOf(
  taken: ReadonlySet<HueFamily>
): readonly ChartSlot[] {
  const clear = CHART_SLOTS.filter((slot) => !taken.has(slot.family));
  return clear.length > 0 ? clear : CHART_SLOTS;
}

// INVARIANT: an unknown seed's color depends on the other seeds and on the brand
// families in the same call, so one seed can differ between two charts.
export function seriesColors(seeds: string[]): Record<string, string> {
  // SAFETY: null prototype, so a "__proto__" seed becomes an own key instead of hitting the prototype setter.
  const palette: Record<string, string> = Object.create(null) as Record<
    string,
    string
  >;
  const unknown: string[] = [];
  const taken = new Set<HueFamily>();
  for (const seed of new Set(seeds)) {
    const known = BRAND_BY_SEED.get(seed) ?? FILE_CATEGORY_BY_SEED.get(seed);
    if (known) {
      palette[seed] = known.color;
      taken.add(known.family);
    } else {
      unknown.push(seed);
    }
  }

  const slots = slotsClearOf(taken);
  unknown.sort();
  unknown.forEach((seed, index) => {
    palette[seed] = slots[index % slots.length]!.color;
  });
  return palette;
}
