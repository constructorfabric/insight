-- INVARIANT: a NULL tenant marks a built-in role. Every tenant reads it and no tenant changes it.
ALTER TABLE roles ADD COLUMN IF NOT EXISTS insight_tenant_id BINARY(16) NULL AFTER role_id;

UPDATE roles r
JOIN (
    SELECT role_id, MIN(insight_tenant_id) AS insight_tenant_id
    FROM person_roles
    GROUP BY role_id
) owner ON owner.role_id = r.role_id
SET r.insight_tenant_id = owner.insight_tenant_id
WHERE r.insight_tenant_id IS NULL
  AND r.role_id <> UNHEX('a4d11000000040008000000000000001');

UPDATE roles
SET insight_tenant_id = (
    SELECT MIN(insight_tenant_id)
    FROM person_roles
    HAVING COUNT(DISTINCT insight_tenant_id) = 1
)
WHERE insight_tenant_id IS NULL
  AND role_id <> UNHEX('a4d11000000040008000000000000001');

-- INVARIANT: the nil tenant parks a custom role with no owner. No request context has the nil tenant.
UPDATE roles
SET insight_tenant_id = UNHEX('00000000000000000000000000000000')
WHERE insight_tenant_id IS NULL
  AND role_id <> UNHEX('a4d11000000040008000000000000001');

ALTER TABLE roles DROP INDEX IF EXISTS uk_name;
ALTER TABLE roles ADD UNIQUE KEY IF NOT EXISTS uk_tenant_name (insight_tenant_id, name)
