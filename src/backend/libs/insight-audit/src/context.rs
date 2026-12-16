use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use secrecy::ExposeSecret as _;
use serde::Deserialize;
use toolkit_security::SecurityContext;

use crate::envelope::{
    Action, Actor, Event, Impersonator, MissingTenant, Outcome, Target, TenantId,
};
use crate::producer::Emitter;

const SERVICE_SUBJECT_TYPE: &str = "service";

/// The RFC 8693 `act` claim of a gateway JWT: the real person behind a view-as session.
#[derive(Debug, Deserialize)]
struct ActClaim {
    sub: String,
}

#[derive(Debug, Deserialize)]
struct DelegationClaims {
    #[serde(default)]
    act: Option<ActClaim>,
}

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

impl Impersonator {
    /// The real person of a view-as request, from the `act.sub` claim of its bearer token.
    /// A token without the claim, or a context without a token, has none.
    #[must_use]
    pub fn from_context(ctx: &SecurityContext) -> Option<Self> {
        // SAFETY: the context exists only after the authn plugin verified this token's signature.
        let token = ctx.bearer_token()?.expose_secret();
        let payload = token.split('.').nth(1)?;
        let raw = URL_SAFE_NO_PAD.decode(payload).ok()?;
        let claims: DelegationClaims = serde_json::from_slice(&raw).ok()?;
        let person_id = claims.act?.sub;
        (!person_id.is_empty()).then_some(Self { person_id })
    }
}

impl Emitter {
    /// Emits a successful `action` of the caller of `ctx` in the caller's own tenant.
    /// The actor and the impersonator come from the request token.
    /// An empty `request_id` falls back to the event id.
    pub fn emit_request(
        &self,
        ctx: &SecurityContext,
        request_id: &str,
        action: Action,
        target: Target,
        details: serde_json::Value,
    ) {
        self.emit_request_outcome(ctx, request_id, action, Outcome::Success, target, details);
    }

    /// [`Self::emit_request`] with an explicit outcome.
    pub fn emit_request_outcome(
        &self,
        ctx: &SecurityContext,
        request_id: &str,
        action: Action,
        outcome: Outcome,
        target: Target,
        details: serde_json::Value,
    ) {
        self.emit_for(ctx, |tenant| {
            Event::new(tenant, action, outcome, Actor::from_context(ctx), target)
                .impersonator(Impersonator::from_context(ctx))
                .request_id(request_id)
                .details(details)
        });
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

    fn token(claims: &serde_json::Value) -> String {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"ES256"}"#);
        let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
        format!("{header}.{payload}.signature")
    }

    fn request(
        tenant: Uuid,
        claims: &serde_json::Value,
    ) -> Result<SecurityContext, Box<dyn Error>> {
        Ok(SecurityContext::builder()
            .subject_id(Uuid::now_v7())
            .subject_type("user")
            .subject_tenant_id(tenant)
            .bearer_token(token(claims))
            .build()?)
    }

    #[test]
    fn the_impersonator_is_the_act_subject_of_the_request_token() -> R {
        let tenant = Uuid::now_v7();
        for (case, claims, expected) in [
            (
                "view-as",
                serde_json::json!({"act": {"sub": "admin-1"}}),
                Some("admin-1"),
            ),
            ("own session", serde_json::json!({"sub": "person-1"}), None),
            ("null act", serde_json::json!({"act": null}), None),
            (
                "empty act subject",
                serde_json::json!({"act": {"sub": ""}}),
                None,
            ),
        ] {
            let got = Impersonator::from_context(&request(tenant, &claims)?);
            assert_eq!(got.map(|i| i.person_id).as_deref(), expected, "{case}");
        }

        let no_token = ctx("user", tenant)?;
        assert_eq!(Impersonator::from_context(&no_token), None);
        let malformed = SecurityContext::builder()
            .subject_id(Uuid::now_v7())
            .subject_tenant_id(tenant)
            .bearer_token("not-a-jwt".to_owned())
            .build()?;
        assert_eq!(Impersonator::from_context(&malformed), None);
        Ok(())
    }

    #[tokio::test]
    async fn a_request_event_names_the_caller_tenant_actor_and_impersonator() -> R {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        let (emitter, mut rx) = Emitter::recording("test");
        let view_as_a = request(a, &serde_json::json!({"act": {"sub": "admin-a"}}))?;
        let own_b = request(b, &serde_json::json!({}))?;

        emitter.emit_request(
            &view_as_a,
            "corr-a",
            Action::RoleCreated,
            Target::new("role", "r-a"),
            serde_json::json!({}),
        );
        emitter.emit_request_outcome(
            &own_b,
            "",
            Action::RoleDeleted,
            Outcome::Failure,
            Target::new("role", "r-b"),
            serde_json::json!({}),
        );
        emitter.emit_request(
            &SecurityContext::anonymous(),
            "",
            Action::RoleDeleted,
            Target::new("role", "r-x"),
            serde_json::json!({}),
        );
        drop(emitter);

        let first = rx.recv().await.ok_or("no event for tenant A")?;
        let second = rx.recv().await.ok_or("no event for tenant B")?;
        assert!(
            rx.recv().await.is_none(),
            "the anonymous request must not reach the topic"
        );

        let event_a = first.envelope()?;
        assert_eq!(first.key, a.to_string());
        assert_eq!(event_a.tenant_id.as_uuid(), a);
        assert_eq!(event_a.actor.id, view_as_a.subject_id().to_string());
        assert_eq!(
            event_a.impersonator.map(|i| i.person_id).as_deref(),
            Some("admin-a")
        );
        assert_eq!(event_a.target.id, "r-a");
        assert_eq!(event_a.request_id, "corr-a");
        assert_eq!(event_a.outcome, Outcome::Success);

        let event_b = second.envelope()?;
        assert_eq!(second.key, b.to_string());
        assert_eq!(event_b.tenant_id.as_uuid(), b);
        assert_eq!(event_b.impersonator, None);
        assert_eq!(event_b.target.id, "r-b");
        assert_eq!(event_b.outcome, Outcome::Failure);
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
