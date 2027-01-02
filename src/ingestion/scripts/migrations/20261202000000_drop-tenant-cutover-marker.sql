-- INVARIANT: every statement stays IF EXISTS: this channel re-runs on every deploy.
DROP TABLE IF EXISTS config.tenant_cutover_done;
