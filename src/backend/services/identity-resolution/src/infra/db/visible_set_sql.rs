#[derive(Debug, Clone, Copy)]
pub(super) enum AsOf {
    Now,
    ValidAtOrNow,
}

impl AsOf {
    const fn instant(self) -> &'static str {
        match self {
            Self::Now => "UTC_TIMESTAMP(6)",
            Self::ValidAtOrNow => "COALESCE(@valid_at, UTC_TIMESTAMP(6))",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum WildcardArm {
    EveryTenantPerson,
    OnlyTheTarget,
}

pub(super) fn in_force(alias: &str, as_of: AsOf) -> String {
    let at = as_of.instant();
    format!("{alias}valid_from <= {at} AND ({alias}valid_to IS NULL OR {alias}valid_to > {at})")
}

pub(super) fn visible_set_cte(as_of: AsOf, wildcard: WildcardArm) -> String {
    let grant_in_force = in_force("", as_of);
    let edge_in_force = in_force("oc.", as_of);
    let wildcard_scope = match wildcard {
        WildcardArm::EveryTenantPerson => "",
        // SAFETY: scoped to the tenant's persons, not to the id asked about — an unscoped arm confirms any UUID a caller can type.
        WildcardArm::OnlyTheTarget => "\n              AND person_id         = @target_person_id",
    };

    format!(
        r"
        visible_set (person_id) AS (
            SELECT @viewer_person_id
            UNION
            SELECT viewed_person_id
            FROM visibility
            WHERE insight_tenant_id = @tenant_id
              AND viewer_person_id  = @viewer_person_id
              AND viewed_person_id  IS NOT NULL
              AND {grant_in_force}
            UNION
            SELECT DISTINCT person_id
            FROM persons
            WHERE insight_tenant_id = @tenant_id{wildcard_scope}
              AND (@flat_tenant OR EXISTS (
                  SELECT 1 FROM visibility
                  WHERE insight_tenant_id = @tenant_id
                    AND viewer_person_id  = @viewer_person_id
                    AND viewed_person_id  IS NULL
                    AND {grant_in_force}
              ))
            UNION
            SELECT oc.child_person_id
            FROM visible_set vs
            JOIN org_chart oc
              ON  oc.parent_person_id    = vs.person_id
              AND oc.insight_tenant_id   = @tenant_id
              AND oc.insight_source_type = @org_source_type
              AND {edge_in_force}
        )"
    )
}
