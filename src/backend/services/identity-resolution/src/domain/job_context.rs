use toolkit_security::SecurityContext;
use uuid::Uuid;

const JOB_SUBJECT: Uuid = Uuid::from_u128(0xa4d1_2000_0000_4000_8000_0000_0000_0001);

pub fn job_ctx(tenant: Uuid) -> anyhow::Result<SecurityContext> {
    anyhow::ensure!(!tenant.is_nil(), "a background job needs a tenant");
    SecurityContext::builder()
        .subject_id(JOB_SUBJECT)
        .subject_type("service")
        .subject_tenant_id(tenant)
        .build()
        .map_err(|e| anyhow::anyhow!("build the job security context: {e:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_runs_as_a_service_in_one_tenant_and_needs_one() -> anyhow::Result<()> {
        let tenant = Uuid::from_u128(9);
        let ctx = job_ctx(tenant)?;

        assert_eq!(ctx.subject_tenant_id(), tenant);
        assert_eq!(ctx.subject_type(), Some("service"));
        assert!(
            job_ctx(Uuid::nil()).is_err(),
            "a job without a tenant must not run"
        );
        Ok(())
    }
}
