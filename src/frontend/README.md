# Insight Frontend

Frontend application for **Insight** — a decision intelligence platform for engineering analytics, productivity insights, bottleneck detection, AI adoption tracking, and team health visibility.

Single-page application built on React 19 + TanStack Router + TanStack Query + `@gears-frontx/ui-kit`. Uses MSW for offline / demo mocking; talks to the Insight backend in production.

Part of the [Insight](https://github.com/constructorfabric/insight) monorepo — the backend, ingestion
and Helm charts live alongside this directory. Connector specs and API contracts are in
[insight-spec](https://github.com/constructorfabric/insight-spec).


## Tech Stack

| Layer | Technology |
|---|---|
| Routing | TanStack Router (file-based, auto-generated route tree) |
| Data | TanStack Query (per-query hooks under `src/queries/`) |
| Build | Vite 8 |
| Language | TypeScript 6 (strict) |
| Styling | Tailwind CSS 4 + `@gears-frontx/ui-kit` (CSS variables) |
| Charts | Recharts 3 |
| Auth | Server-side session (cookie/BFF through the gateway) |
| i18n | `i18next` + `react-i18next` (English only today) |
| Mocks | MSW (Mock Service Worker) |
| Linting | ESLint (flat config) |
| Package manager | pnpm 10 |
| Node | 24 (see `.nvmrc`) |

## Prerequisites

- Node.js 24 (`nvm use` picks up `.nvmrc`)
- pnpm 10+
- Docker (for container builds)

## Quick Start

```bash
git clone https://github.com/constructorfabric/insight.git
cd insight/src/frontend
pnpm install
pnpm dev
```

Open http://localhost:5173.

### Mock API

**Mocks are OFF by default** — `pnpm dev` talks to the Vite proxy (see `VITE_API_PROXY_TARGET`).

To enable synthetic data for an offline / demo session, copy `.env.example` to `.env.local` and set:

```
VITE_ENABLE_MOCKS=true
```

Prod builds (`pnpm build`) drop the mock subtree entirely.

Seeded mock people: `bob.park@example.com`, `carol.chen@example.com`, `alice.kim@example.com`, `frank.moss@example.com` (see [src/mocks/registry.ts](src/mocks/registry.ts)).

### Running against a deployed backend

`pnpm dev` proxies `/api` and `/auth` to `VITE_API_PROXY_TARGET` (default: the compose gateway). Pointing that at a deployed stand gets you its data, but **not** its login: the stand registers its OIDC `redirect_uri` on its own origin, so the IdP posts the code back to the stand and the dev server never receives a session.

Hand it a session instead:

1. Sign in to the stand in a browser.
2. Copy the `__Host-sid` value from DevTools → Application → Cookies (it is `HttpOnly`, so DevTools is the only way).
3. In `.env.local`:

```
VITE_API_PROXY_TARGET=https://<stand-host>
VITE_API_PROXY_SESSION=<the __Host-sid value>
```

The dev server holds the token and attaches it to every proxied request; the browser never stores it. `/auth/refresh` rotation is absorbed automatically, so the session stays alive as long as the SPA keeps refreshing it — no re-paste. Add `VITE_API_PROXY_INSECURE=true` for a self-signed upstream certificate.

Once the token is expired or revoked the SPA takes a `401` and heads for `/auth/login`, which the dev server answers with a `503` explaining how to refresh it rather than bouncing you onto the stand.

`VITE_API_PROXY_SESSION` is a live session on a real stand. `.env.local` is gitignored — keep it there.

## Scripts

| Script | Description |
|---|---|
| `pnpm dev` | Start Vite dev server |
| `pnpm build` | Production build (`tsc -b && vite build`) |
| `pnpm preview` | Serve production build locally |
| `pnpm typecheck` | TypeScript strict check (`tsc --noEmit`) |
| `pnpm lint` | ESLint (zero warnings) |
| `pnpm format` | Prettier write |

## Project Structure

```
src/
  auth/                  # Session probe + refresh driver, useAuth / useViewer hooks
  api/                   # Fetch clients (analytics, identity) + fetchWithAuth wrapper
  queries/               # React Query hooks (metric-results, member-grid, metric-definitions)
  routes/                # TanStack Router file-based routes (auto-discovered)
  routeTree.gen.ts       #   ← auto-generated, do not edit
  screens/               # Page components composed by routes
  components/
    widgets/             #   Feature widgets (dashboard/, metric-views/, …)
    app-sidebar.tsx      #   Org-tree sidebar (recursive nav)
    theme-provider.tsx   #   Light/dark/system theme (localStorage-backed)
    app-error-boundary.tsx
    error-fallback.tsx
  hooks/                 # Shared hooks (use-portal-period, use-tag-picks, …)
  lib/                   # Domain helpers (format, status, scoring, peers, …)
  mocks/                 # MSW handlers, factories, registry (dev-only, tree-shaken in prod)
  locales/en/            # i18next translation files
  i18n/                  # i18next setup
  types/                 # Shared TypeScript types
  index.css              # Tailwind v4 inline config + theme tokens (light + dark)
  main.tsx               # Entry: consumeOverrideParam → enableMocking → loadSession → render
  router.ts              # createRouter(routeTree)
```

## Authentication

Server-side cookie/BFF flow — the SPA holds no tokens.

1. The browser hits `/auth/login`; the gateway and authenticator run the provider handshake and set a `__Host-sid` session cookie.
2. [src/main.tsx](src/main.tsx) probes `/auth/me` via `loadSession()` before the router mounts, so the root route reads a resolved auth store.
3. [src/api/fetch-with-auth.ts](src/api/fetch-with-auth.ts) sends `credentials: "include"` on every request — no `Authorization` header, no tenant header. The gateway injects the downstream JWT.
4. A 401 bounces the whole page into `/auth/login?return_to=…` ([src/auth/use-auth.ts](src/auth/use-auth.ts)); there is no client-side token to refresh.
5. The session is non-sliding: [src/auth/refresh.ts](src/auth/refresh.ts) drives `POST /auth/refresh` on the server-supplied `refresh_at`.

## Per-Install Navigation Policy

A deployment can hide navigation entries — at any nesting level — or mark
them as still in development, with the `nav` chart value rendered into
`/config.js` next to the Sentry DSN. Both lists take the same typed paths:

```yaml
nav:
  hide:
    - "zone:reports"
    - "zone:aicost/item:idle-seats"
    - "zone:directions/dir:sales"
    - "zone:directions/dir:dev/lens:git-output"
    - "zone:person/section:git_output"
  planned:
    - "zone:manage/item:platform-usage"
    - "zone:custom/item:alerts"
```

A hidden entry disappears from every menu and from default/deep-link
resolution. A `planned` entry is demoted to the "Planned" menu group and
toggled by the viewer's "Show planned sections" switch. Planning is entirely
deployment-owned: entries absent from `nav.planned` are treated as live. A path
in both lists is hidden; a path that matches nothing is ignored (malformed ones
warn in the browser console). The Dashboards catalogues (`metrics`, `widgets`,
`datasets`, `alerts`) are items of the `custom` zone. A planned catalogue stays
in place, muted, rather than moving to a "Planned" group; one the reader is not
shown also sends its pages and editors back to the dashboard list. An install
that runs without metric alerts lists `zone:custom/item:alerts` under
`nav.planned`, since the SPA cannot read the backend's switch. One control is
planned in code rather than by path: the topbar Cohort select renders only
while the switch is on, and with it off the `?slice=` parameter is ignored so
no view compares against a cohort the reader cannot see or change.
This is presentation, not authorization — the API refuses on its own
regardless of what the menu shows. Parsing and semantics live in
[src/lib/portal/nav-policy.ts](src/lib/portal/nav-policy.ts).

### Per-Tenant Navigation and Title

On an install with many tenants, each tenant can replace the install lists.
Set `tenants[].settings.frontend.nav.hide` or `.planned` in the umbrella chart.
The authenticator returns them from `/auth/me` for the tenant of the session.
A list that the tenant sets replaces the install list from `/config.js`. An
empty list is a value: the tenant then hides or plans nothing. A list that the
tenant does not set keeps the install list.

The document title ends with `tenants[].displayName`, which `/auth/me` returns
as `tenant_display_name`. Without it, the title ends with "Insight". The AI
switch comes from `/v1/ai/config`, which analytics answers per tenant.

## Environment Variables

Build-time (Vite, `.env.local`):

| Variable | Description |
|---|---|
| `VITE_ENABLE_MOCKS` | `"true"` to enable MSW (dev only; stripped from prod). |
| `VITE_API_PROXY_TARGET` | Dev-only `/api` proxy target (e.g. `http://localhost:8080`). |
| `VITE_API_BASE` | Override analytics API base URL (default `/api/analytics/v1`). |
| `VITE_CONNECTORS_BASE` | Override connector health and syncs API base URL (default `/api/connectors/v1`). |
| `VITE_IDENTITY_BASE` | Override identity API base URL (default `/api/identity/v1`). |
| `VITE_SENTRY_DSN` | Sentry DSN for local runs only; a deployed stand uses `sentry.dsn`. Unset means Sentry never initializes. |
| `VITE_APP_RELEASE` | Release attached to events. Defaults to `local-<git sha>`; CI passes the image tag. |

## Error Reporting and Tracing

[src/sentry.ts](src/sentry.ts) initializes Sentry as the first statement in
[src/main.tsx](src/main.tsx). The module imports above it — i18n, the query
client, the router — have already run by then, so a throw while they initialize
goes unreported.

What leaves the browser:

- Render errors, via `onError` on [app-error-boundary.tsx](src/components/app-error-boundary.tsx).
- Unhandled exceptions and rejections, from the SDK's own handlers.
- Performance transactions for 10% of page loads and navigations. Browser
  tracing also instruments `fetch`/XHR and adds `sentry-trace` and `baggage`
  headers to same-origin requests.

Events carry the hostname as their `environment` (`local` on localhost) — one
image serves every stand, so nothing else tells them apart.

The image carries no DSN. A deployed stand takes two chart values, and they
must agree:

1. `sentry.dsn` — rendered into a ConfigMap that mounts over `/config.js`,
   which the SPA reads before it boots.
2. `sentry.connectSrc`, set to the same origin. The container's CSP is
   rendered from it at start; without it the browser blocks every event and
   nothing arrives.

Locally there is no chart, so `VITE_SENTRY_DSN` stands in for the first and
the CSP does not apply.

The SDK attaches no cookies, IP or headers to events. Session Replay is not
enabled.

The build emits no sourcemaps and uploads none, so a stack trace names the
minified bundle rather than your code.

## Routes

Every page sits under one shell route (`routes/_shell.tsx`), so the rail, the
pane and the top bar stay mounted while the page changes. The path names the
page and the thing on it. The query holds only the keys that the page reads.
`scope` stays on Explore, AI & Cost and Reports. It names a team that is not
the team of the reader.

The browser stores the choices that a reader makes on a page. The menu, `/`, the
dashboard, metric, widget and dataset lists, and the Compare picker put them into
the URL that they open. A page reads only its URL.

| Path | Screen |
|---|---|
| `/` | Redirects to `/home`, or to the viewer's own page where the install hides Home |
| `/home`, `/home/directions`, `/home/attention` | Home |
| `/explore`, `/explore/$dir/$lens`, `/explore/$dir/$lens/$` | Directions, their lenses, and one repository. The splat holds the repository name |
| `/explore/ai`, `/explore/ai/$view` | AI & Cost |
| `/people` | Redirects to the viewer's own page |
| `/people/work-profiles` | The list of Work profiles |
| `/people/$person/work-profile` | One Work profile |
| `/people/$person`, `/people/$person/$section` | One person, and one of their sections |
| `/people/$person/team`, `/people/$person/team/roster`, `/people/$person/team/metrics`, `/people/$person/team/over-time` | That person's team. My team reads `period`, `direct`, `sort` and `members`. Metrics view reads `period`, `sort`, `metrics` and `compare`. Team over time reads `metrics`, `weeks` and `change` |
| `/people/team`, `/people/team/roster`, `/people/team/metrics` | Team pages with the `flat` policy. They read the same keys |
| `/reports/$view` | Reports |
| `/manage/$surface`, `/manage/identities/$mode` | Manage |
| `/manage/identities/accounts/$`, `/manage/identities/people/$person`, `/manage/identities/review/$` | One identity account, person, or review row. The splat holds the account key |
| `/dashboards/folders/$folder` | One dashboard folder |
| `/dashboards/...` | Dashboards, metrics, widgets, datasets and alerts |

While "Show planned sections" is off, a team page that the install plans
redirects to the first team page that is ready. If only Work profiles is ready,
it redirects to the Work profile of that person. The team of the reader, and each team with the `flat` policy, redirects
to `/people/work-profiles`. If the install plans all of them, My team opens.

Paths use short names; the zone and item ids the install's `frontend.nav`
policy is written against are mapped in `src/lib/portal/portal-routes.ts`.

`sort` holds a column name. `-` before the name sorts that column descending.
On a metric or widget page, `c0` is the first column and `c1` the second. The
page writes this form when it cannot use the column name. Examples are a name
with a space, a name that starts with `-`, and the second of two equal names.

`members` holds the people that My team shows. `-` before the list removes
those people instead.

A repository name can contain `/`. The path keeps that slash as `/`, because
the authenticator rejects `%2F` in `return_to` (`sanitize_return_to`). An
account key is already encoded, and its `/` becomes `%252F` in the path.

## Theming

`light` / `dark` / `system`. Theme tokens are CSS variables defined in [src/index.css](src/index.css); use the semantic Tailwind utilities (`bg-background`, `text-muted-foreground`, `border-border`, `text-destructive`, `bg-warning/10`, etc.).

## i18n

`i18next` + `react-i18next`. English-only today (`supportedLngs: ["en"]`). Translations live in [src/locales/en/translation.json](src/locales/en/translation.json); component code uses `const { t } = useTranslation()` + `t("key")`.

## Docker

### Build

```bash
docker build -t insight-frontend:local .
```

### Run without a backend (mock mode)

```bash
VITE_ENABLE_MOCKS=true pnpm build
docker run -d -p 8080:80 insight-frontend:local
```

All screens render synthetic data and the warning strip stays visible.

### Docker Compose

```bash
cp docker-compose.yml docker-compose.override.yml
docker compose up -d --build
```

#### After changing a dependency

`insight-front-dev` keeps `node_modules` in a named volume
(`insight_frontend-node-modules`), not in the bind-mounted checkout, so a
`pnpm install` on the host does not reach it. Bumping a dependency needs both:

```bash
pnpm install                                  # the host, for tsc/eslint/vitest
docker exec insight-front sh -c 'cd /app && pnpm install'
docker exec insight-front rm -rf /app/node_modules/.vite   # Vite's pre-bundle
docker restart insight-front
```

Without the second install the page fails on an export the older package does
not have, and without clearing `.vite` it fails the same way from the
pre-bundled copy.

The container also serves whichever checkout last ran `./dev-compose.sh up` —
with several worktrees sharing one stack, `docker inspect insight-front` says
whose source is on `localhost:3000`. Vite's watcher can miss edits made
through the bind mount; `docker restart insight-front` re-reads from disk.

### With Insight Backend (Kind cluster)

From the repository root:

```bash
./up.sh frontend    # builds image + deploys to Kind via Helm
./up.sh app         # backend + frontend together
./up.sh             # full stack (ingestion + backend + frontend)
```

## License

See [LICENSE](LICENSE) and [NOTICE](NOTICE).
