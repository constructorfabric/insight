import { http, HttpResponse } from "msw";

import type {
  AppliedSchedule,
  ConnectorHealth,
  ConnectorSchedule,
  ScheduleStatus,
  ScheduleSuspension,
} from "@/api/connector-health-client";
import { CONNECTORS_BASE } from "@/api/connectors-client";
import { nextScheduledRun } from "@/lib/portal/connector-schedule";
import { PEOPLE } from "./registry";

const CALLER = PEOPLE[0].person_id;
const OTHER_ADMIN = PEOPLE[1].person_id;
const INITIAL_SUSPENSION_ETAG = '"suspend-initial"';
const PATH = `${CONNECTORS_BASE}/connectors/:connector/:sourceId/schedule`;

type MockSchedule = ConnectorSchedule & { suspension: ScheduleSuspension };

function decision(
  manual: boolean,
  job: Pick<AppliedSchedule, "suspended"> | null
): Pick<ConnectorSchedule, "instance_status" | "actions"> {
  if (manual)
    return {
      instance_status: { state: "paused", cause: "admin" },
      actions: job ? ["resume"] : [],
    };
  if (job?.suspended)
    return {
      instance_status: { state: "paused", cause: "operator" },
      actions: ["pause"],
    };
  return {
    instance_status: { state: "working" },
    actions: job ? ["sync_now", "pause"] : [],
  };
}

function hasScheduledRun(crons: string[], now: Date): boolean {
  try {
    const starts = crons.map((cron) => nextScheduledRun(cron, "UTC", now));
    return starts.some((start) => start !== null);
  } catch {
    return false;
  }
}

export function createConnectorScheduleMocks(
  onSuspensionChanged?: (
    connector: string,
    sourceId: string,
    suspended: boolean
  ) => void,
  decide?: (
    connector: string,
    sourceId: string
  ) => Pick<ConnectorSchedule, "instance_status" | "actions"> | undefined
) {
  const states = new Map<string, MockSchedule>();
  const suspensionChanges = new Set<string>();
  const failures = new Map<string, 400 | 412 | 500 | 503>();
  const writeOutcomes = new Map<string, "applied" | "unconfirmed">();
  const key = (connector: string, sourceId: string) =>
    `${connector}/${sourceId}`;

  function read(connector: string, sourceId: string): MockSchedule {
    const id = key(connector, sourceId);
    let state = states.get(id);
    if (!state) {
      state = {
        connector,
        source_id: sourceId,
        revision: 0,
        requested: null,
        suspension: {
          manual: false,
          etag: INITIAL_SUSPENSION_ETAG,
          pending: false,
        },
        resources: {
          requested: {},
          live: {},
          inherited: {},
          status: "inherited",
          read_error: null,
        },
        live: {
          crons: ["0 3 * * *"],
          timezone: "UTC",
          origin: "default",
          suspended: false,
          suspension_etag: INITIAL_SUSPENSION_ETAG,
          observed_at: new Date().toISOString(),
        },
        inherited: { crons: ["0 3 * * *"], origin: "default" },
        status: "inherited",
        read_error: null,
        pending_reason: null,
        next_reconcile_at: null,
        reconcile_interval_secs: null,
      };
      states.set(id, state);
    }
    return state;
  }

  function reply(state: ConnectorSchedule) {
    if (state.live?.suspended && !state.read_error) state.status = "paused";
    Object.assign(
      state,
      decide?.(state.connector, state.source_id) ??
        decision(state.suspension?.manual === true, state.live ?? null)
    );
    state.resources = {
      requested: {},
      live: state.live ? {} : null,
      inherited: state.live ? {} : null,
      status: state.read_error
        ? null
        : state.live?.suspended
          ? "paused"
          : state.live
            ? "inherited"
            : "pending",
      read_error: state.read_error ?? null,
    };
    const reconcile = state.status === "pending";
    state.next_reconcile_at = reconcile
      ? new Date(Math.ceil((Date.now() + 1) / 900_000) * 900_000).toISOString()
      : null;
    state.reconcile_interval_secs = reconcile ? 900 : null;
    return HttpResponse.json(state, {
      headers: { ETag: `"${state.revision}"` },
    });
  }

  function problem(
    status: number,
    descriptions: string[] = [],
    revision?: number
  ) {
    return HttpResponse.json(
      {
        type: "urn:example:schedule-error",
        title: "Schedule request refused",
        detail: "Synthetic schedule refusal.",
        status,
        context: {
          ...(revision === undefined ? {} : { revision }),
          field_violations: descriptions.map((description) => ({
            field: "crons",
            description,
          })),
        },
      },
      {
        status,
        headers: {
          "Content-Type": "application/problem+json",
          ...(revision === undefined ? {} : { ETag: `"${revision}"` }),
        },
      }
    );
  }

  async function write(request: Request, connector: string, sourceId: string) {
    const state = read(connector, sourceId);
    const failure = failures.get(key(connector, sourceId));
    failures.delete(key(connector, sourceId));
    if (failure === 412) {
      state.revision++;
      state.requested = {
        crons: ["0 9 * * *"],
        updated_by: OTHER_ADMIN,
        updated_at: new Date().toISOString(),
      };
      state.status = "pending";
      state.pending_reason = "different_schedule";
    }
    if (!request.headers.has("If-Match")) return problem(428);
    if (request.headers.get("If-Match") !== `"${state.revision}"`)
      return problem(412, [], state.revision);
    if (failure === 503)
      return HttpResponse.json(
        {
          status: 503,
          detail:
            "The schedule was not changed: the cluster refused the change because the sync job is locked.",
        },
        { status: 503 }
      );
    if (request.method === "DELETE" && state.live && !state.inherited)
      return HttpResponse.json(
        {
          status: 409,
          detail:
            "Reset requires the deployment schedule annotation; run reconcile before resetting",
        },
        { status: 409 }
      );
    if (failure)
      return problem(failure, [
        "Cron minute field must be a number, range, list, step or *. Replay with a valid UTC expression.",
      ]);
    let crons: string[] = [];
    if (request.method === "PUT") {
      const body = (await request.json()) as { crons?: unknown };
      if (
        !Array.isArray(body.crons) ||
        body.crons.length === 0 ||
        body.crons.length > 10 ||
        body.crons.some((cron) => typeof cron !== "string")
      )
        return problem(400, ["Supply one to ten UTC cron expressions."]);
      crons = body.crons as string[];
      if (!hasScheduledRun(crons, new Date()))
        return problem(400, [
          "A cron expression cannot be read or never runs.",
        ]);
    }
    if (
      JSON.stringify(state.requested?.crons ?? []) !== JSON.stringify(crons)
    ) {
      state.revision++;
      state.requested = {
        crons,
        updated_by: CALLER,
        updated_at: new Date().toISOString(),
      };
      state.status = "pending";
      state.pending_reason = "different_schedule";
    }
    const outcome = writeOutcomes.get(key(connector, sourceId));
    if (outcome === "applied") {
      const effective = crons.length ? crons : state.inherited?.crons;
      if (effective) {
        state.live = {
          crons: effective,
          timezone: "UTC",
          origin: crons.length ? "api" : state.inherited?.origin,
          suspended: state.live?.suspended ?? false,
          suspension_etag: state.suspension.etag,
          observed_at: new Date().toISOString(),
        };
        state.status = crons.length ? "applied" : "inherited";
        state.read_error = null;
        state.pending_reason = null;
      }
    } else if (outcome === "unconfirmed") {
      state.live = null;
      state.status = null;
      state.pending_reason = null;
      state.read_error =
        "Could not confirm the schedule change in the cluster.";
    }
    return reply(state);
  }

  return {
    read,
    setWriteOutcome(
      connector: string,
      sourceId: string,
      outcome: "applied" | "unconfirmed"
    ) {
      writeOutcomes.set(key(connector, sourceId), outcome);
    },
    failNext(
      connector: string,
      sourceId: string,
      status: 400 | 412 | 500 | 503
    ) {
      failures.set(key(connector, sourceId), status);
    },
    setStatus(connector: string, sourceId: string, status: ScheduleStatus) {
      const state = read(connector, sourceId);
      state.status = status;
      state.suspension.manual = status === "paused";
      if (state.live) state.live.suspended = state.suspension.manual;
      state.pending_reason = status === "pending" ? "different_schedule" : null;
      if (status === "applied" && state.requested) {
        state.live = {
          crons: state.requested.crons,
          timezone: "UTC",
          origin: "api",
          suspended: false,
          suspension_etag: state.suspension.etag,
          observed_at: new Date().toISOString(),
        };
      }
      if (status === "inherited") {
        state.live = {
          crons: ["0 3 * * *"],
          timezone: "UTC",
          origin: "default",
          suspended: false,
          suspension_etag: state.suspension.etag,
          observed_at: new Date().toISOString(),
        };
      }
    },
    summary(
      connector: string,
      sourceId: string,
      live: AppliedSchedule | null,
      scenario = false
    ): Pick<
      ConnectorHealth,
      "schedule" | "schedule_request" | "status" | "actions"
    > {
      const state = read(connector, sourceId);
      const suspensionChanged = suspensionChanges.has(key(connector, sourceId));
      if (
        !suspensionChanged &&
        state.revision === 0 &&
        (!scenario || state.live !== live)
      ) {
        state.live = live
          ? {
              ...live,
              suspension_etag: state.suspension.etag,
              observed_at: new Date().toISOString(),
            }
          : null;
        if (live && !decide) state.suspension.manual = live.suspended;
        if (state.status === "paused" && !live?.suspended)
          state.status = "inherited";
        if (!scenario && live?.origin && live.origin !== "api")
          state.inherited = { crons: live.crons, origin: live.origin };
      }
      const schedule = suspensionChanged ? (state.live ?? null) : live;
      const { instance_status: status, actions } = decision(
        state.suspension.manual,
        schedule
      );
      return {
        status,
        actions,
        schedule,
        schedule_request:
          state.requested ||
          schedule?.suspended ||
          (scenario && (state.status === "pending" || state.read_error))
            ? {
                crons: state.requested?.crons ?? [],
                revision: state.revision,
                read_error: state.read_error ?? null,
                last_observation: state.status
                  ? {
                      status: state.live?.suspended ? "paused" : state.status,
                      observed_at:
                        (scenario
                          ? (state.live?.observed_at ??
                            state.requested?.updated_at)
                          : null) ?? new Date().toISOString(),
                    }
                  : null,
              }
            : null,
      };
    },
    handlers: [
      http.get(PATH, ({ params }) =>
        reply(read(String(params.connector), String(params.sourceId)))
      ),
      http.put(PATH, ({ request, params }) =>
        write(request, String(params.connector), String(params.sourceId))
      ),
      http.put(`${PATH}/suspension`, async ({ request, params }) => {
        const connector = String(params.connector);
        const sourceId = String(params.sourceId);
        const state = read(connector, sourceId);
        const { suspended } = (await request.json()) as { suspended?: unknown };
        if (typeof suspended !== "boolean") return problem(400);
        const expected = request.headers.get("If-Match");
        if (expected === null) return problem(428);
        if (!state.live) return problem(409);
        if (expected !== state.suspension.etag) return problem(412);
        if (state.suspension.manual !== suspended) {
          state.suspension.manual = suspended;
          state.suspension.etag = `"suspend-${crypto.randomUUID()}"`;
        }
        state.live.suspended = suspended;
        state.live.suspension_etag = state.suspension.etag;
        state.live.observed_at = new Date().toISOString();
        suspensionChanges.add(key(connector, sourceId));
        const crons = state.requested?.crons ?? [];
        const matches = (expected: string[] | undefined) =>
          JSON.stringify(state.live?.crons) === JSON.stringify(expected);
        state.status = state.live.suspended
          ? "paused"
          : crons.length && state.live.origin === "api" && matches(crons)
            ? "applied"
            : !crons.length &&
                state.live.origin === state.inherited?.origin &&
                matches(state.inherited?.crons)
              ? "inherited"
              : "pending";
        state.pending_reason =
          state.status === "pending" ? "different_schedule" : null;
        onSuspensionChanged?.(connector, sourceId, suspended);
        return reply(state);
      }),
      http.delete(PATH, ({ request, params }) =>
        write(request, String(params.connector), String(params.sourceId))
      ),
    ],
  };
}

export const connectorScheduleMocks = createConnectorScheduleMocks();
