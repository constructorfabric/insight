# The compose-stand suite

Deployed-stand tests for Insight: a real Keycloak login, browser journeys
against the SPA, and an API-contract suite — all run against a local
`docker-compose` stand seeded deterministically for tests
(`src/ingestion/tools/seed`).

This suite assumes an **already-running stand described by a manifest**. API
and persona journeys need the seed fixtures they declare; the portal page smoke
also accepts the minimal, runner-supplied manifest below without a seed. It never
starts compose, applies migrations, or spawns service processes itself —
see `conftest.py`'s module docstring for why that split matters. The shared
library it imports (`insight_stand`, session handling, the manifest reader,
persona resolution) lives in `../lib`; both are one uv project
(`tests/pyproject.toml`).

## Layout

| Path | Contents |
|---|---|
| `conftest.py` | Session wiring: manifest loading, `--stand-manifest`, the `session_for` persona factory, `requires_seed` / capability-marker enforcement. |
| `api/` | HTTP contract tests — no browser. Shared fixtures, the operation catalogue, the scratch policy and the response models live here. |
| `api/analytics/` | The `/api/analytics` prefix, one module per path group. |
| `api/identity/` | The `/api/identity` prefix, one module per concern. |
| `api/test_gateway.py` | Neither service — the edge, sweeping 401 over every catalogued operation at once. |
| `ui/` | The browser journeys, plus `ui/pages/` (page objects). |

Split by service because that is the axis along which a test's setup
differs: identity's answers depend on **who is asking** (the org chart, the
admin row, the kind of principal), analytics' mostly on **what was
created**.

## Running it locally

The stand and the suite are both driven through `./dev-compose.sh
test-stand`, from the repository root:

```bash
./dev-compose.sh test-stand up              # build this tree, bring the stand up, seed it, wait for dbt
./dev-compose.sh test-stand test             # run the whole suite (uv, on the host)
./dev-compose.sh test-stand test tests/stand/api/    # a subset — args pass through to pytest
./dev-compose.sh test-stand down             # stop the stand and drop its volumes
```

`up` compiles the Rust services and builds the SPA from the checkout, so the
suite runs the code you changed. `up --pinned` pulls the published images at
each chart's `appVersion` instead; that is CI's mode, and the fast path when
nothing under `src/backend/` or `src/frontend/` differs from the release the charts pin.

`up` turns on the MCP endpoints, as the CI stand does. The scoring tests
read the MCP discovery path, so they fail on a stand without MCP. Set
`MCP_ENABLED=false` on `up` only to raise a stand without MCP.

`test-stand test` requires [`uv`](https://docs.astral.sh/uv/) on the host
and runs `uv run --project tests --frozen pytest tests/stand <args>`. Run
pytest directly the same way if you prefer:

```bash
uv sync --project tests
uv run --project tests playwright install chromium   # first time only, for ui/
uv run --project tests pytest tests/stand
```

This host-side run is also exactly what CI's `ui-journeys` lane does. The
verb also accepts `--image <ref>` to run the checkout's tests in a Playwright
base image joined to the gateway's network namespace. The published suite
image below runs its bundled tests directly against a deployed stand. See
`dev-compose.sh`'s `cmd_test_stand_help` for the full verb reference.

## Running from the published image

`ghcr.io/constructorfabric/insight-ui-tests:<tag>` includes the suite, its
locked Python dependencies and browsers for `linux/amd64` only. On an arm64 host,
add `--platform linux/amd64` to run it under emulation.
Use the build tag reported by the image workflow, or `latest` for the most
recent image published from main. No checkout or Python installation is needed.

Set `INSIGHT_STAND_BASE_URL` to the stand's HTTPS origin (for example,
`https://stand.example.com`) and `INSIGHT_STAND_PERSONA_PASSWORD` to its persona
password. Save the seed manifest as `stand-manifest.json` (see below), then run:

```bash
mkdir -p test-results
chmod a+rwx test-results
docker run --rm --init --ipc=host --platform linux/amd64 \
  -e INSIGHT_STAND_BASE_URL \
  -e INSIGHT_STAND_PERSONA_PASSWORD \
  -e INSIGHT_STAND_ARTIFACT_DIR=/results \
  -v "$PWD/stand-manifest.json:/stand/manifest.json:ro" \
  -v "$PWD/test-results:/results" \
  ghcr.io/constructorfabric/insight-ui-tests:<tag> \
  /tests/stand -m stand_smoke --stand-manifest /stand/manifest.json \
  --junitxml=/results/junit.xml \
  --tracing retain-on-failure --screenshot only-on-failure \
  --output=/results/playwright
```

Arguments after the image name are pytest arguments. Replace `/tests/stand`
with a test file or node ID, or add `-k` / `-m` to select tests; omitting all
arguments runs `/tests/stand`. The output directory must be writable by the
image's non-root user. JUnit, retained failure traces, screenshots and the
coverage ledger remain in the mounted `test-results` directory after exit.

## Running it against a deployed stand

The verb is compose-only: it reads `.env.compose.test-stand` and refuses
unless a gateway answers on `http://localhost:<GATEWAY_PORT>/`. Aiming at a
deployed stand means calling pytest directly with the three values that
locate one — where it is, what it was seeded with, and the credential its
personas share:

```bash
export INSIGHT_STAND_BASE_URL=https://<stand host>
export INSIGHT_STAND_PERSONA_PASSWORD=<the realm's persona password>
uv run --project tests --frozen pytest tests/stand -ra \
  --stand-manifest /path/to/stand-manifest.json
```

### Token sign-in

A stand whose tenant realm has no password form needs a personal API token:

1. Enable `authenticator.tokenLoginEnabled` on the stand. On compose, set
   `AUTHENTICATOR_TOKEN_LOGIN_ENABLED=true`.
2. Create a personal API token for an admin persona.
3. Export it as `INSIGHT_STAND_LOGIN_TOKEN`.

The API and UI suites then sign in at `/auth/token-login`. The endpoint accepts
only an admin token, so the suites run only the tests of the token owner. Tests
of other personas skip with the reason. Run them on a stand with a password form.

The manifest is the seed's own record of what it wrote. A completed
`--step all` publishes it to a ConfigMap that outlives the seed Job, so read it
from there:

```bash
kubectl -n <namespace> get configmap seed-stand-manifest \
  -o 'go-template={{index .data "manifest"}}' > stand-manifest.json
```

On a stand seeded before that existed, recover it from the Job log instead —
only while the Job survives its one-hour TTL:

```bash
kubectl -n <namespace> logs job/<the seed job> --tail=-1 \
  | src/ingestion/tools/seed/manifest-from-log.sh \
  | cut -d' ' -f2- > stand-manifest.json
```

It names personas and in-cluster addresses, so it stays on the machine that
read it. Browser journeys need `playwright install chromium` as above; they
work against any `https://` origin, which is trustworthy enough to store the
session cookie.

## Portal page smoke

The six zone modules `ui/test_portal_{home,dashboards,explore,people,reports,manage}.py`
contain 43 explicit page test functions. Adding a page means writing a function
with its navigation steps and expected page id. Each requests `ceo_portal` or
`admin_operator_portal`, signed in through the manifest persona's Keycloak
password form, or with a token (see "Token sign-in"). Capability markers skip pages a stand lacks, with a reason.
All page tests and `ui/test_portal_navigation.py` carry `stand_smoke` and
`reliability`; run them with `-m stand_smoke`.

Page checks cover rendering, loading completion, visible errors and failed
requests. With a `data_window` in the manifest, the portal opens on at most 30
seeded days, ending on the window's last day or today (UTC), whichever is
earlier. With an empty one, it opens on its default period. Navigation keeps its expected zones and entries in the test and
reports additional entries without failing. Planned display mode is enabled
before page scripts run; the Planned group, New actions, WorkChart and the org
tree are excluded from visits and discovery. Dashboard folders are excluded,
and rendered page ids suppress aliases in the report. Usage events receive a
local 204. `INSIGHT_FORCE_500` enables local fault injection. Tests save nothing.

Set `INSIGHT_STAND_BASE_URL` and `INSIGHT_STAND_PERSONA_PASSWORD` as above.
Each test gets a fresh context; sign-in state is cached and renewed after five
minutes. Steps use Allure when installed and are no-ops otherwise:

```bash
uv run --project tests --frozen --with "allure-pytest>=2.15" \
  pytest tests/stand -m stand_smoke \
  --stand-manifest /path/to/stand-manifest.json --alluredir /path/to/allure-results
```

### Minimal page-smoke manifest

This synthetic version-2 example names one person with org visibility and the
active identity admin grant under both fixture aliases. Both entries describe
the same actual realm roles; a seeded manifest instead names separate personas.
`email` carries the login name; unused metadata may stay empty. The smoke uses
neither seed steps nor service URLs. When `seeded` is empty, seed-dependent
smoke tests skip with a reason naming the missing fixtures.

```json
{
  "manifest_version": 2,
  "tenant": "",
  "realm": {"name": "example", "issuer": ""},
  "personas": [],
  "service_urls": {},
  "fixtures": {
    "ceo": {
      "uuid": "", "email": "user@example.com", "display_name": "",
      "team": null, "org_unit": "", "role": "ceo",
      "realm_roles": ["insight-admin", "insight-lead"]
    },
    "admin_operator": {
      "uuid": "", "email": "user@example.com", "display_name": "",
      "team": null, "org_unit": "", "role": "ceo",
      "realm_roles": ["insight-admin", "insight-lead"]
    }
  },
  "capabilities": {
    "idp": "keycloak", "ingestion": false,
    "v3_core": false, "custom_catalogue": false,
    "files_sharing": false, "sql_api": false,
    "portal_dashboards": false, "portal_metrics": false,
    "portal_widgets": false, "portal_datasets": false
  },
  "seed_revision": "", "data_window": "", "anchor_date": "", "seeded": []
}
```

`v3_core` states that the stand runs insight-v3-core. A test that needs only
the service carries `requires_v3_core`, and the gateway coverage reads the same
capability. A test that also reads the seeded boards carries
`requires_v3_core` and `requires_custom_catalogue`, as `api/v3/test_seeded_catalogue.py` and
`ui/test_frontx_dashboards.py` do. The catalogue capabilities below require
`v3_core`, and the reader refuses a manifest that breaks this rule.

Any `portal_*` definition capability implies `custom_catalogue` and promises an
existing definition readable by the test's persona. The seed writes the custom
catalogue when `MARIADB_V3_DB` names the insight-v3-core database, and the
compose stack sets it. The manifest then declares all five capabilities and
lists the seeded boards under `custom_catalogue`, by a stable key. A stand
without that variable declares none of them, and the tests for those pages skip.
[`PROFILE.md`](../../src/ingestion/tools/seed/PROFILE.md) lists the boards.
To collect without a stand, supply a synthetic manifest and
`--base-url https://example.com`.

## CI required gate

`.github/workflows/e2e-stand.yml` runs the suite only on a schedule or on a
manual dispatch. The workflow also starts on every pull request and in the
merge queue, so the required `api-smoke` and `ui-journeys` contexts exist
there. On those events both lanes are skipped, and a skipped check passes.
A green lane check on a pull request or in the queue does not prove this suite.

## Reading PROFILE.md before writing a test

[`src/ingestion/tools/seed/PROFILE.md`](../../src/ingestion/tools/seed/PROFILE.md) is generated from
the same builder that writes the stand's `manifest.json`, so the two cannot
disagree. Before adding a test, read it for:

- **the roster and fixtures** — the `fixtures{}` table is the set of stable,
  role-shaped names (`dev_lead`, `admin_operator`, …) a test may declare
  against; a raw email or UUID is never a stable target.
- **capabilities** — e.g. `ingestion`, which this stand does not have
  (compose seeds silver/gold directly). A test that needs a capability the
  stand may lack should carry the matching marker (below), not assume it.

What it does not describe is an expected value for any metric: the seed
publishes none, and no test here asserts one. An admissible expectation would
have to be computable from the seed inputs rather than read back out of the
gold layer; reading a number off a running stand and asserting it back only
proves that the code which produced it produced it.

What `api/analytics/test_drilldown.py` does is a different thing and is
allowed: it asks two independent serving relations the same question — the
evidence rows behind a metric, and the metric's own value — and requires them
to agree. Neither side is a number typed into the test, so the seed can change
underneath it, and a disagreement is a real defect rather than a stale
expectation. `drilldown_matrix.py` states what "agree" means per metric.

Regenerate it with `python3 -m insight_seed.render_profile` (from
`src/ingestion/tools/seed`) after changing
the roster or the manifest builder; `--check` verifies it without a
database.

## Declaring required seed data

A test that depends on a specific person or role being present declares it
with `@pytest.mark.requires_seed(*fixture_names)`:

```python
@pytest.mark.requires_seed("dev_lead", "development_ic")
def test_something(session_for):
    lead = session_for("dev_lead")
    ...
```

Every name is checked against the manifest's `fixtures{}` catalog at
**collection time** — before any test runs. A stand seeded without a name a
collected test needs aborts the whole run once, listing every missing name
and every test that needed it, rather than failing tests one at a time as
they happen to run. `requires_ingestion` works the same way for a
capability rather than a person: a test carrying it is **skipped** (not
failed) with a reason, on a stand whose manifest does not declare that
capability.

Tests with `requires_sql_api` need the manifest's `sql_api` capability.
They call the SQL API with a personal API token that the admin operator creates.

These markers are registered in `tests/pyproject.toml`
(`[tool.pytest.ini_options] markers`, with `--strict-markers`) — that is the
one place to look if a new capability marker needs adding.

`connector_secrets` states that the connectors service has a Kubernetes Secret
store. `.github/workflows/scripts/stand-suite-in-image.sh` sets it from the
deployed connectors config. A compose manifest does not declare it.

## UI vs API: the governing rule

**A new UI test must state, in writing, why it cannot instead be an API
test.** A browser is slow, flaky relative to an HTTP call, and exercises
more surface than most assertions need — so the suite would rather have one
more API test than one more browser test whenever the two would prove the
same thing.

State the reason as a paragraph in the test module's docstring, in the
shape the shipped journeys already use — for example
`ui/test_logged_out_access_refused.py`:

> Why this is a browser test and not an API test, measured rather than
> asserted: every SPA route answers 200 text/html to an anonymous HTTP
> client... Refusal exists only inside the browser: the SPA boots, asks
> `/auth/me` (401), and the root route's `beforeLoad` sends the window to
> `/auth/login`...

A justification backed by something you measured (a cookie only a real
browser can set, a client-side route change no HTTP call performs, a
redirect chain that only exists post-render) is what this rule is asking
for — not an assertion that the UI "should" be covered too.

## What this suite does not cover

As of this writing: no metric value is asserted (the golden set is empty by
design, above); no accessibility or contrast checking; cross-tenant
isolation and the service-principal route are left to the in-process
`bronze-to-api` rig.

Four gaps worth naming separately, because none of them is "nobody got to
it":

- **No metrics harness.** There is no suite here that asserts a served metric
  against a declared expectation. One was written and is being migrated
  separately, so this directory has `api/` and `ui/` and nothing else — do not
  read the absence as "metric values are not worth testing".
- **This suite measures its own coverage.** `lib/insight_stand/coverage.py` records
  every response and gates the ledger against the committed OpenAPI document, so a
  route that gains a status code no test exercises is reported. `api/operations.py`
  remains the catalogue of the surface and is kept honest by hand.
- **Cross-tenant isolation.** Covered on compose, and only there. The seed
  writes the second tenant when `SEED_CROSS_TENANT_FIXTURE` is on, which
  `docker-compose.yml` sets. The second tenant holds:
  - `other_tenant_lead`, a caller with no role that the product must refuse;
  - twins of the demo leads and of one IC per team, with the same emails and
    connector sources, but their own person IDs and activity;
  - `other_tenant_reader`, the lead above every twin;
  - `other_tenant_operator`, which holds the `admin` grant of the second
    tenant only, outside the org chart and with no activity.

  `api/tenancy/` asserts that each tenant resolves, sees and counts only its
  own persons. It also asserts that each tenant reads and writes only its own
  insight-v3-core objects and warehouse rows through `/api/v3` and `/mcp/v3`. A cluster stand has one tenant (`tenants[]` of the chart), so
  the second-tenant personas have no realm to sign in to, and `seed-stand.sh`
  refuses `--cross-tenant`. The manifest then omits these fixtures, and the
  tests that declare them skip.
- **JWT verification** — an expired token, a wrong audience, an untrusted
  issuer, a signature from a key the JWKS never published. Minting tokens is
  ruled out here by design (see `../lib/insight_stand/session.py`): this suite
  proves the *session*, won by a real login or a personal API token at
  `/auth/token-login`, and the rig proves the token.
  The refusal itself is covered — `api/test_gateway.py` sweeps 401 over every
  operation.
