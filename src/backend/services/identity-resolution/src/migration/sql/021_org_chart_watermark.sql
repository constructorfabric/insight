CREATE TABLE IF NOT EXISTS org_chart_watermark (
    insight_tenant_id BINARY(16) NOT NULL,
    persons_rows BIGINT UNSIGNED NOT NULL,
    persons_max_id BIGINT UNSIGNED NOT NULL,
    rebuild_sha256 CHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    rebuilt_at DATETIME(6) NOT NULL DEFAULT (UTC_TIMESTAMP(6)),

    PRIMARY KEY (insight_tenant_id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
