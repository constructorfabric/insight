# github-directory

Collects the GitHub organization member roster and feeds it into
`identity.identity_inputs`, so a person who signs in through a GitHub-brokered
IdP resolves to an Insight person.

This connector carries **no** repository, pull-request or commit data — that is
the separate `github` connector. The split is deliberate: identity is a
prerequisite for logging in at all, and it should not wait on a connector with
a much larger surface and its own dependencies.

The two connectors are one identity space. An account is keyed on (source type,
source id, member id). This roster binds the immutable numeric GitHub id of a
member to a person. The `github` connector claims the e-mails committed under
that account. The two halves meet because both connectors have one source id.

## Credentials

The connector needs no Secret of its own. Its descriptor sets
`secret.from_connector: github`, so reconcile makes one instance for each
`github` Secret, with the same credentials and source id. Remove the `github`
Secret to remove both connectors. If a separate `github-directory` Secret with
the same source id exists, delete it too.

Both connectors use one token. The token needs the permissions `repo`,
`read:org`, `read:project` and `user:email`.

A `github-directory` Secret with the same source id wins over the `github`
Secret. While it exists, `github-directory` runs on it. Delete it to run
`github-directory` on the `github` Secret. See
[the deploy guide](../../../../../deploy/CONNECTORS.md) for the steps.

## Stream

| Stream | Mode | Source |
|---|---|---|
| `org_members` | full refresh | GraphQL `organization.membersWithRole`, one query per configured org |

The roster is current state and the API offers no change filter, so each sync
re-reads it. Bronze is append-only and collapses by `unique_key` under
ReplacingMergeTree, so re-delivery is free.

## Why this makes login work

The authenticator resolves a session by calling identity-resolution with
`GET /internal/persons/by-external-id?source_type=<idp.source_type>&external_id=<claim>`.
Those `persons` rows are seeded from `identity.identity_inputs`. With no GitHub
contributor there, every GitHub login resolves to nothing and the callback
returns 403 — indistinguishable from a permissions problem.

The dbt chain here closes that gap:

```text
bronze_github_directory.org_members
  → github_directory__org_members_snapshot      SCD2 versions
  → github_directory__org_members_fields_history  per-field changes
  → github_directory__identity_inputs           tagged silver:identity_inputs
  → silver.identity_inputs                      (union_by_tag)
```

`insight_source_type` is stamped **`github`**, not `github-directory`: it names
the vendor a person authenticated against, not the connector package that
supplied the roster.

## The join key

`identity_inputs` emits a `value_type='id'` row whose value is the member's
**numeric GitHub id** (GraphQL `databaseId`), stringified — and that is what
the login lookup matches.

The id, not the login, on purpose. A login can be renamed by its owner, and a
freed login can be re-registered by someone else; either silently re-keys the
account — at best breaking that member's sign-in, at worst handing one
person's identity to another. The numeric id never changes and is never
reused. It also sidesteps letter-case entirely: logins are case-preserving on
GitHub while the person lookup compares byte-exact, a mismatch that surfaces
as a 403 indistinguishable from missing data.

The login is kept alongside as `login` and emitted as a `username`
observation, so the identity console still shows and searches the handle.

There is no migration between the two keyings: an instance that ever ran the
login-keyed versions of this connector must wipe its identity data
(`identity_inputs` and the persons journal) and re-sync from scratch.

## Deployment

The connector is necessary but not sufficient. The instance must also point the
authenticator at a claim that carries the GitHub numeric user id:

```yaml
authenticator:
  oidc:
    sourceType: github          # must equal insight_source_type above
    externalIdClaim: <claim>    # must carry the GitHub numeric user id
```

GitHub is OAuth2, not OIDC — it issues no id_token for user login — so the
claim is minted by the broker. In Keycloak: an **Attribute Importer**
identity-provider mapper copying GitHub's `id` profile field into a user
attribute, plus a **User Attribute** protocol mapper exposing it on the ID
token. (`preferred_username` will not do — it carries the login.)

Set **Claim JSON Type = String** on the protocol mapper. The authenticator
extracts the claim as a JSON string and drops a numeric one, failing the
login closed. Keycloak stores user attributes as strings, so the id survives
the trip as `"12345678"` — exactly the form the binding stores.

Set the Attribute Importer's **Sync Mode = force**. Importer mappers otherwise
run only at the FIRST broker login, so users federated before the mapper
existed never receive the attribute, the claim stays absent, and their sign-in
fails closed.

## Configuration

| Field | Required | Notes |
|---|---|---|
| `github_token` | yes | this connector uses `read:org` **and** `user:email` (or `read:user`) — both required |
| `github_organizations` | yes | JSON array of org logins |
| `insight_tenant_id` / `insight_source_id` | yes | injected by the reconcile loop |

`user:email` (or `read:user`) is not optional. GitHub validates the whole GraphQL document
before executing it and rejects it outright when the token cannot read the
`email` field, so a `read:org`-only token collects nothing at all rather than
returning members with null emails. The connector fails the check with GitHub's
own message in that case.

With the scope granted, `email` carries a member's org email wherever one is
verified and visible to the token. Where it is absent, identity resolution
leans on the id binding and display name instead — the member id is the join
key either way, so a missing email degrades merging with other sources rather
than breaking login.

A member of two configured orgs produces one bronze row per org and a single
identity entity — both rows carry the same member id. The duplicate
observations are harmless; the latest wins.

## Limitation: removal is not observed

Removing someone from the organization does **not** deactivate their binding.
GitHub exposes no per-member disabled flag — a removed member simply stops
appearing in the roster — and the identity macro's deactivation branch fires on
field *changes*, so an absence produces nothing to match on. Detecting it needs
a roster diff across syncs, which is a separate model.

Treat this connector as an account *directory*, not an authorization source.
Revocation belongs at the IdP: a directory synced on a schedule cannot be an
access-revocation mechanism at any fidelity, because even a perfect roster diff
would leave access standing until the next sync. Restrict membership at the
broker rather than relying on this pipeline to withdraw it.

## Development

```bash
src/ingestion/tools/declarative-connector/source.sh validate-strict git/github-directory
```

```bash
cd src/ingestion/tests/connectors && pytest ../../connectors/git/github-directory/tests -q
```
