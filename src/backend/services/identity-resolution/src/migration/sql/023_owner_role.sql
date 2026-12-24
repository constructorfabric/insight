-- INVARIANT: no tenant role has the name of a built-in role.
UPDATE roles
SET name = CONCAT('owner-', LOWER(HEX(role_id)))
WHERE name = 'owner'
  AND insight_tenant_id IS NOT NULL;

INSERT INTO roles (role_id, insight_tenant_id, name)
VALUES (UNHEX('a4d11000000040008000000000000003'), NULL, 'owner')
ON DUPLICATE KEY UPDATE name = name
