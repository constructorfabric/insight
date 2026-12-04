use std::fmt;

use toolkit_security::SecurityContext;
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
#[error("a tenant-scoped query needs a context with a tenant")]
pub struct NoTenant;

// INVARIANT: outside tests only `tenant_of` builds a `Tenant`,
// so a query runs in the tenant of its context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tenant(Uuid);

impl Tenant {
    pub(crate) fn as_bytes(&self) -> &[u8; 16] {
        self.0.as_bytes()
    }

    #[cfg(test)]
    pub(crate) fn for_test(tenant: Uuid) -> Self {
        Self(tenant)
    }
}

impl fmt::Display for Tenant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl From<Tenant> for sea_orm::Value {
    fn from(tenant: Tenant) -> Self {
        tenant.0.as_bytes().to_vec().into()
    }
}

pub(crate) fn tenant_of(ctx: &SecurityContext) -> Result<Tenant, NoTenant> {
    let tenant = ctx.subject_tenant_id();
    if tenant.is_nil() {
        return Err(NoTenant);
    }
    Ok(Tenant(tenant))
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

        assert_eq!(tenant_of(&ctx_in(tenant)?)?, Tenant(tenant));
        assert!(
            tenant_of(&ctx_in(Uuid::nil())?).is_err(),
            "a context without a tenant must not reach a query"
        );
        Ok(())
    }
}
