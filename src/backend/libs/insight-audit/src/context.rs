use toolkit_security::SecurityContext;

use crate::envelope::{Actor, MissingTenant, TenantId};

const SERVICE_SUBJECT_TYPE: &str = "service";

impl TryFrom<&SecurityContext> for TenantId {
    type Error = MissingTenant;

    /// The subject tenant. An anonymous context has the nil tenant and is refused.
    fn try_from(ctx: &SecurityContext) -> Result<Self, MissingTenant> {
        Self::try_from(ctx.subject_tenant_id())
    }
}

impl Actor {
    /// The authenticated subject of a request. A context without a subject type is anonymous.
    #[must_use]
    pub fn from_context(ctx: &SecurityContext) -> Self {
        match ctx.subject_type() {
            Some(SERVICE_SUBJECT_TYPE) => Self::service(ctx.subject_id().to_string()),
            Some(_) if !ctx.subject_id().is_nil() => Self::person(ctx.subject_id().to_string()),
            Some(_) | None => Self::anonymous(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use uuid::Uuid;

    use super::*;
    use crate::envelope::SubjectType;

    type R = Result<(), Box<dyn Error>>;

    fn ctx(subject_type: &str, tenant: Uuid) -> Result<SecurityContext, Box<dyn Error>> {
        Ok(SecurityContext::builder()
            .subject_id(Uuid::now_v7())
            .subject_type(subject_type)
            .subject_tenant_id(tenant)
            .build()?)
    }

    #[test]
    fn a_request_names_its_own_tenant_and_subject() -> R {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        let user_a = ctx("user", a)?;
        let service_b = ctx("service", b)?;

        assert_eq!(TenantId::try_from(&user_a)?.as_uuid(), a);
        assert_eq!(TenantId::try_from(&service_b)?.as_uuid(), b);

        let person = Actor::from_context(&user_a);
        assert_eq!(person.subject_type, SubjectType::Person);
        assert_eq!(person.id, user_a.subject_id().to_string());
        assert_eq!(
            Actor::from_context(&service_b).subject_type,
            SubjectType::Service
        );
        Ok(())
    }

    #[test]
    fn an_anonymous_request_has_no_tenant_and_no_subject() {
        let anonymous = SecurityContext::anonymous();
        assert_eq!(TenantId::try_from(&anonymous), Err(MissingTenant));
        assert_eq!(
            Actor::from_context(&anonymous).subject_type,
            SubjectType::Anonymous
        );
    }
}
