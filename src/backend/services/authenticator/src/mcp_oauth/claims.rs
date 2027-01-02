use uuid::Uuid;

use crate::identity::ADMIN_ROLE;
use crate::jwt::GatewayClaims;

#[derive(Debug)]
pub(crate) struct McpAccess<'a> {
    pub(crate) person_id: &'a str,
    pub(crate) tenant_id: Uuid,
    pub(crate) sub_type: &'static str,
    pub(crate) sid: &'a str,
    pub(crate) resource: &'a str,
    pub(crate) scope: &'a str,
}

pub(crate) fn mcp_access_claims(
    access: &McpAccess<'_>,
    issuer: &str,
    ttl_seconds: u64,
    iat: u64,
    until: u64,
) -> Option<GatewayClaims> {
    let expires_in = ttl_seconds.min(until.saturating_sub(iat));
    if expires_in == 0 {
        return None;
    }

    Some(GatewayClaims {
        sub: access.person_id.to_owned(),
        tenant_id: access.tenant_id,
        roles: vec![ADMIN_ROLE.to_owned()],
        sub_type: access.sub_type.to_owned(),
        sid: access.sid.to_owned(),
        iss: issuer.to_owned(),
        aud: access.resource.to_owned(),
        scope: Some(access.scope.to_owned()),
        iat,
        exp: iat + expires_in,
        jti: Uuid::now_v7().to_string(),
        act: None,
    })
}
