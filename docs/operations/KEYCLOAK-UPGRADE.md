# Keycloak upgrade

Keycloak migrates its database schema when a new minor version starts (for
example 26.7 -> 26.8). The schema migration cannot be undone.

The `insight-keycloak` Deployment uses the `Recreate` strategy: the old pod
stops before the new pod starts, so no pod of the old version serves logins
during the schema migration. Sign-in is not available until the new pod is
ready.

## Before the upgrade

Back up the Keycloak database. Use the MariaDB server and the database from
[Prepare the Keycloak database](../../deploy/HELM_DEPLOY.md#prepare-the-keycloak-database):

```sh
mariadb-dump --single-transaction --routines --triggers \
  -h <mariadb-host> -u keycloak -p keycloak > keycloak-<date>.sql
```

Keep the dump until the new version runs and users can sign in.
