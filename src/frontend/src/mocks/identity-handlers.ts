import { http, HttpResponse } from "msw";

import type { WireAccountRef, WireBinding } from "@/api/identity-client";

import {
  accountBinding,
  accountMatches,
  attention,
  bind,
  detach,
  exclude,
  merge,
  personAccounts,
  rates,
} from "./identity-accounts";
import { pageOf } from "./paging";

const BASE = "/api/identity/v1/resolution";

const listParam = (params: URLSearchParams, name: string) =>
  (params.get(name) ?? "").split(",").filter(Boolean);

async function bodyOf<T>(request: Request): Promise<Partial<T>> {
  return ((await request.json().catch(() => null)) as Partial<T> | null) ?? {};
}

export const identityHandlers = [
  http.get(`${BASE}/attention`, ({ request }) => {
    const params = new URL(request.url).searchParams;
    const limit = Number(params.get("limit") ?? 200);
    const items = attention(listParam(params, "source"), listParam(params, "kind"));
    return HttpResponse.json({
      items: items.slice(0, limit),
      rates: rates(),
      truncated: false,
      items_truncated: items.length > limit,
    });
  }),

  http.get(`${BASE}/accounts`, ({ request }) => {
    const params = new URL(request.url).searchParams;
    const q = params.get("q")?.trim() ?? "";
    const needle = q.toLowerCase();
    const picked = listParam(params, "source");
    const items = accountMatches()
      .filter(
        (item) =>
          !needle ||
          [item.display_name, item.email, item.username, item.account_id].some((value) =>
            value?.toLowerCase().includes(needle),
          ),
      )
      .filter((item) => picked.length === 0 || picked.includes(item.source))
      .sort((left, right) =>
        (left.email ?? left.account_id).localeCompare(right.email ?? right.account_id),
      );
    return HttpResponse.json(pageOf(items, params, q));
  }),

  http.get(`${BASE}/accounts/:source/:sourceId/:accountId`, ({ params }) =>
    HttpResponse.json(
      accountBinding({
        source: String(params.source),
        source_id: String(params.sourceId),
        id: String(params.accountId),
      }),
    ),
  ),

  http.get(`${BASE}/sources`, () =>
    HttpResponse.json({ items: ["github", "gitlab", "gitlab-commit-email", "hr"] }),
  ),

  http.get(`${BASE}/persons/:personId/accounts`, ({ params }) =>
    HttpResponse.json({
      person_id: params.personId,
      accounts: personAccounts(String(params.personId)),
    }),
  ),

  http.post(`${BASE}/bind`, async ({ request }) => {
    const body = await bodyOf<{ bindings: WireBinding[] }>(request);
    return HttpResponse.json(bind(body.bindings ?? []));
  }),

  http.post(`${BASE}/exclude`, async ({ request }) => {
    const body = await bodyOf<{ account: WireAccountRef }>(request);
    if (!body.account) return HttpResponse.json({ message: "account is missing" }, { status: 400 });
    return HttpResponse.json(exclude(body.account));
  }),

  http.post(`${BASE}/detach`, async ({ request }) => {
    const body = await bodyOf<{ account: WireAccountRef }>(request);
    if (!body.account) return HttpResponse.json({ message: "account is missing" }, { status: 400 });
    return HttpResponse.json(detach(body.account));
  }),

  http.post(`${BASE}/merge`, async ({ request }) => {
    const body = await bodyOf<{ source_person_id: string; target_person_id: string }>(request);
    if (!body.source_person_id || !body.target_person_id) {
      return HttpResponse.json({ message: "person ids are missing" }, { status: 400 });
    }
    return HttpResponse.json(merge(body.source_person_id, body.target_person_id));
  }),
];
