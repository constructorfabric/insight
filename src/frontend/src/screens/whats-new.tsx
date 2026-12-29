import { ChevronDown } from "lucide-react";
import { Trans, useTranslation } from "react-i18next";

import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@gears-frontx/ui-kit";

const RELEASE_SECTIONS = [
  { id: "connectors", itemKeys: ["set_up_connectors_administrators"] },
  { id: "collaboration", itemKeys: ["calendar_meeting_hours"] },
  { id: "delivery", itemKeys: ["reopened_tasks"] },
] as const;

const OTHER_CHANGES = [
  "added_verification_return_rate",
  "changed_descriptions_git_ci",
  "changed_what_happens_removed",
] as const;

const PAST_RELEASES = [
  {
    id: "release_2026_12_22",
    sections: [
      {
        id: "identity",
        itemKeys: ["account_review_one_table", "gitlab_accounts"],
      },
      { id: "delivery", itemKeys: ["stale_progress"] },
      {
        id: "what_stops_working",
        itemKeys: [
          "shared_api_tokens",
          "old_custom_metrics_api",
          "personal_ai_keys_portal",
        ],
      },
    ],
    otherChanges: [
      "added_choice_columns_records",
      "added_records_combined_widgets",
      "changed_sync_history_put",
      "fixed_youtrack_statuses_had",
    ],
  },
  {
    id: "release_2026_12_15",
    sections: [
      { id: "people", itemKeys: ["metrics_view_everyone"] },
      { id: "identity", itemKeys: ["matches_stay"] },
    ],
    otherChanges: [
      "added_choice_access_api",
      "changed_documentation_files_test",
      "fixed_records_behind_lines",
    ],
  },
  {
    id: "release_2026_12_08",
    sections: [
      {
        id: "dashboards",
        itemKeys: ["redrawn_dashboards", "records_behind_widget"],
      },
      { id: "collaboration", itemKeys: ["external_zoom_meetings"] },
    ],
    otherChanges: [
      "added_sync_now_connectors",
      "added_claude_team_chat",
      "added_personal_tokens_sql",
      "added_changing_widgets_width",
      "added_distinct_counts_percentiles",
      "added_description_metric_compare",
      "changed_code_lines_count",
      "changed_people_search_match",
      "moved_my_team_behind",
      "fixed_comparison_previous_month",
      "fixed_toggles_light_theme",
      "fixed_sidebar_phones_did",
    ],
  },
  {
    id: "release_2026_12_01",
    sections: [
      { id: "people", itemKeys: ["metrics_view", "team_over_time"] },
      { id: "connectors", itemKeys: ["pause_resume_administrators"] },
      { id: "what_stops_working", itemKeys: ["hubspot_deal_amounts"] },
    ],
    otherChanges: [
      "added_custom_metrics_as",
      "added_combining_two_four",
      "added_bitbucket_cloud_pipelines",
      "added_metric_pr_comments",
      "added_installed_insight_version",
      "changed_connectors_page_show",
      "fixed_hour_metrics_minutes",
      "fixed_sidebar_picking_section",
    ],
  },
  {
    id: "release_2026_11_24",
    sections: [
      { id: "collaboration", itemKeys: ["chat_active_days"] },
      { id: "new_ui", itemKeys: ["refreshed_look"] },
      { id: "identity", itemKeys: ["matching_by_employee_id"] },
    ],
    otherChanges: [
      "changed_schedule_states_connectors",
      "removed_people_using_ai",
      "fixed_cost_claude_team",
    ],
  },
  {
    id: "release_2026_11_17",
    sections: [
      { id: "people", itemKeys: ["metrics_view_download"] },
      {
        id: "connectors",
        itemKeys: ["connector_schedules_administrators", "slack_free_pro"],
      },
      { id: "what_stops_working", itemKeys: ["old_links_bookmarks"] },
    ],
    otherChanges: [
      "added_bars_split_by",
      "added_page_name_browser",
      "added_button_at_foot",
      "removed_pop_up_descriptions",
      "fixed_microsoft_365_meetings",
      "fixed_claude_code_usage",
      "fixed_slack_activity_split",
    ],
  },
  {
    id: "release_2026_11_10",
    sections: [
      { id: "people", itemKeys: ["metrics_view"] },
      { id: "development", itemKeys: ["merged_prs"] },
      { id: "delivery", itemKeys: ["unattributed"] },
      { id: "connectors", itemKeys: ["hubspot"] },
    ],
    otherChanges: [
      "drilldown_records",
      "reports_self",
      "worth_a_look",
      "folded_pages",
    ],
  },
  {
    id: "release_2026_11_08",
    sections: [
      { id: "dashboards", itemKeys: ["build_dashboards"] },
      { id: "collaboration", itemKeys: ["meetings_once"] },
      { id: "connectors", itemKeys: ["allure", "youtrack", "gitlab"] },
      { id: "ai_cost", itemKeys: ["codex_credits"] },
      { id: "new_ui", itemKeys: ["rail", "home"] },
    ],
    otherChanges: [
      "expand_widget",
      "dashboard_range",
      "collab_names",
      "meeting_kinds",
    ],
  },
  {
    id: "release_2026_08_31",
    sections: [
      { id: "new_ui", itemKeys: ["new_pages", "drilldown"] },
      { id: "git", itemKeys: ["git_proxy", "default_branch"] },
      {
        id: "connectors",
        itemKeys: ["bamboohr", "jira", "github", "bitbucket", "claude_team"],
      },
      { id: "identity", itemKeys: ["identity_resolution"] },
      { id: "data_health", itemKeys: ["data_health"] },
      { id: "reports", itemKeys: ["reports"] },
      { id: "sign_in", itemKeys: ["github_login"] },
    ],
  },
  {
    id: "release_2026_07_31",
    sections: [
      { id: "new_ui", itemKeys: ["new_interface"] },
      {
        id: "dashboards",
        itemKeys: ["activity_over_time", "metric_catalog", "honest_no_data"],
      },
      { id: "connectors", itemKeys: ["steadier_data"] },
    ],
  },
  {
    id: "release_2026_07_13",
    sections: [
      {
        id: "team_dashboards",
        itemKeys: ["direct_reports_toggle", "member_expand_full_metrics"],
      },
      {
        id: "git",
        itemKeys: [
          "bitbucket_prs",
          "consistent_git_metrics",
          "readable_git_charts",
        ],
      },
      { id: "task_delivery", itemKeys: ["jira_task_delivery"] },
      { id: "collaboration", itemKeys: ["zoom_data"] },
      {
        id: "ai_adoption",
        itemKeys: ["ai_adoption_graphs", "claude_code_cost"],
      },
    ],
  },
] as const;

type ReleaseSection = {
  id: string;
  itemKeys: readonly string[];
};

const EMPHASIS =
  "[&_strong]:font-semibold [&_strong]:text-foreground [&_i]:italic";

function ImprovementList({
  itemsKey,
  itemKeys,
}: {
  itemsKey: string;
  itemKeys: readonly string[];
}) {
  const { t } = useTranslation();

  return (
    <>
      {itemKeys.map((key) => (
        <article key={key}>
          <h4 className="text-sm leading-snug font-semibold">
            {t(`${itemsKey}.${key}.title`)}
          </h4>
          <p
            className={`mt-1 text-sm leading-relaxed text-muted-foreground ${EMPHASIS}`}
          >
            <Trans i18nKey={`${itemsKey}.${key}.description_html`} />
          </p>
        </article>
      ))}
    </>
  );
}

function ReleaseSections({
  baseKey,
  sections,
}: {
  baseKey: string;
  sections: readonly ReleaseSection[];
}) {
  const { t } = useTranslation();

  return (
    <>
      {sections.map((section) => (
        <div
          key={section.id}
          className="grid gap-x-5 gap-y-3 p-4 sm:grid-cols-[10rem_1fr] sm:p-5"
        >
          <h4 className="pt-0.5 text-xs font-semibold tracking-wide text-muted-foreground uppercase">
            {t(`${baseKey}.sections.${section.id}.title`)}
          </h4>
          <div className="flex flex-col gap-4">
            <ImprovementList
              itemsKey={`${baseKey}.items`}
              itemKeys={section.itemKeys}
            />
          </div>
        </div>
      ))}
    </>
  );
}

function OtherChangesList({
  itemsKey,
  keys,
}: {
  itemsKey: string;
  keys: readonly string[];
}) {
  const { t } = useTranslation();

  return (
    <ul className="flex list-disc flex-col gap-1.5 pl-4 text-sm leading-relaxed text-muted-foreground sm:col-start-2">
      {keys.map((key) => (
        <li key={key}>{t(`${itemsKey}.${key}`)}</li>
      ))}
    </ul>
  );
}

export function WhatsNewBody() {
  const { t } = useTranslation();

  return (
    <main
      data-testid="page-manage-whats-new"
      className="flex flex-1 flex-col p-4 md:p-6"
    >
      <div className="mx-auto flex w-full max-w-3xl flex-col gap-8 pb-12">
        <section>
          <p className="text-xs font-semibold tracking-widest text-muted-foreground uppercase">
            {t("whats_new.eyebrow")}
          </p>
          <h2 className="mt-3 text-lg font-semibold tracking-tight text-balance">
            {t("whats_new.title")}
          </h2>
          <div className="mt-4 flex flex-wrap gap-x-6 gap-y-2 font-mono text-xs text-muted-foreground">
            <span>
              <span className="font-semibold text-foreground">
                {t("whats_new.stamp.release_label")}
              </span>{" "}
              {t("whats_new.stamp.release")}
            </span>
          </div>
        </section>

        <section>
          <h3 className="text-xs font-semibold tracking-widest text-muted-foreground uppercase">
            {t("whats_new.improvements_label")}
          </h3>
          <div className="mt-3 divide-y overflow-hidden rounded-lg border bg-card">
            <ReleaseSections baseKey="whats_new" sections={RELEASE_SECTIONS} />
            <Collapsible>
              <CollapsibleTrigger
                render={
                  <button
                    type="button"
                    className="group flex w-full cursor-pointer items-center gap-1.5 px-4 py-3 text-left text-xs font-semibold tracking-wide text-muted-foreground uppercase transition-colors hover:bg-muted sm:px-5"
                  />
                }
              >
                {t("whats_new.other_changes.label")}
                <ChevronDown className="size-3.5 shrink-0 transition-transform group-data-[panel-open]:rotate-180" />
              </CollapsibleTrigger>
              <CollapsibleContent>
                <div className="grid gap-x-5 px-4 pb-4 sm:grid-cols-[10rem_1fr] sm:px-5 sm:pb-5">
                  <OtherChangesList
                    itemsKey="whats_new.other_changes.items"
                    keys={OTHER_CHANGES}
                  />
                </div>
              </CollapsibleContent>
            </Collapsible>
          </div>
        </section>

        <section>
          <h3 className="text-xs font-semibold tracking-widest text-muted-foreground uppercase">
            {t("whats_new.history_label")}
          </h3>
          <div className="mt-3 flex flex-col gap-2.5">
            {PAST_RELEASES.map((release) => (
              <Collapsible
                key={release.id}
                className="overflow-hidden rounded-lg border bg-card"
              >
                <CollapsibleTrigger
                  render={
                    <button
                      type="button"
                      className="group flex w-full cursor-pointer items-center justify-between gap-3 px-4 py-3 text-left transition-colors hover:bg-muted"
                    />
                  }
                >
                  <span className="flex flex-col">
                    <span className="flex flex-wrap items-baseline gap-x-2">
                      <span className="text-sm font-semibold">
                        {t(`whats_new.history.${release.id}.title`)}
                      </span>
                      <span className="font-mono text-xs text-muted-foreground">
                        {t(`whats_new.history.${release.id}.release`)}
                      </span>
                    </span>
                    <span className="mt-0.5 text-xs text-muted-foreground">
                      {t(`whats_new.history.${release.id}.summary`)}
                    </span>
                  </span>
                  <ChevronDown className="size-4 shrink-0 text-muted-foreground transition-transform group-data-[panel-open]:rotate-180" />
                </CollapsibleTrigger>
                <CollapsibleContent className="border-t">
                  <div className="divide-y">
                    <ReleaseSections
                      baseKey={`whats_new.history.${release.id}`}
                      sections={release.sections}
                    />
                    {"otherChanges" in release ? (
                      <div className="grid gap-x-5 gap-y-3 p-4 sm:grid-cols-[10rem_1fr] sm:p-5">
                        <h4 className="pt-0.5 text-xs font-semibold tracking-wide text-muted-foreground uppercase">
                          {t("whats_new.other_changes.label")}
                        </h4>
                        <OtherChangesList
                          itemsKey={`whats_new.history.${release.id}.other_changes.items`}
                          keys={release.otherChanges}
                        />
                      </div>
                    ) : null}
                  </div>
                </CollapsibleContent>
              </Collapsible>
            ))}
          </div>
        </section>

        <footer className="border-t pt-4 font-mono text-xs text-muted-foreground">
          {t("whats_new.footer")}
        </footer>
      </div>
    </main>
  );
}
