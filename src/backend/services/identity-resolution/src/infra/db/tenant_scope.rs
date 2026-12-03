use toolkit_security::SecurityContext;
use uuid::Uuid;

pub(crate) fn tenant_of(ctx: &SecurityContext) -> anyhow::Result<Uuid> {
    let tenant = ctx.subject_tenant_id();
    anyhow::ensure!(
        !tenant.is_nil(),
        "a tenant-scoped query needs a context with a tenant"
    );
    Ok(tenant)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_in(tenant: Uuid) -> anyhow::Result<SecurityContext> {
        SecurityContext::builder()
            .subject_id(Uuid::from_u128(1))
            .subject_type("service")
            .subject_tenant_id(tenant)
            .build()
            .map_err(|e| anyhow::anyhow!("build security context: {e:?}"))
    }

    #[test]
    fn a_query_runs_in_the_tenant_of_the_context_and_needs_one() -> anyhow::Result<()> {
        let tenant = Uuid::from_u128(9);

        assert_eq!(tenant_of(&ctx_in(tenant)?)?, tenant);
        assert!(
            tenant_of(&ctx_in(Uuid::nil())?).is_err(),
            "a context without a tenant must not reach a query"
        );
        Ok(())
    }
}
