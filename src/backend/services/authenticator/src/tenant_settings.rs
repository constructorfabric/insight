use serde::{Deserialize, Serialize};

use crate::config::{HostIdpConfig, IdpConfig};

/// The `frontend` group of `tenants[].settings`, which the SPA reads from
/// `/auth/me`. Analytics owns the other groups. A key that is not set keeps
/// the install value of `/config.js`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TenantFrontendSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frontend: Option<FrontendSettings>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct FrontendSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nav: Option<NavSettings>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct NavSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hide: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub planned: Option<Vec<String>>,
}

impl IdpConfig {
    /// The host entry of `tenant`; `None` for an install without a host map
    /// or a tenant that is not a UUID.
    pub fn host_of_tenant(&self, tenant: &str) -> Option<&HostIdpConfig> {
        let tenant = uuid::Uuid::parse_str(tenant).ok()?;
        self.hosts
            .values()
            .find(|host| host.tenant_id == Some(tenant))
    }
}

/// The `/auth/me` fields of the session tenant: `tenant_display_name` and
/// `tenant_settings`, each only when the chart sets it.
pub(crate) fn me_fields(
    idp: &IdpConfig,
    tenant: &str,
) -> serde_json::Map<String, serde_json::Value> {
    let mut fields = serde_json::Map::new();
    let Some(host) = idp.host_of_tenant(tenant) else {
        return fields;
    };

    if let Some(name) = &host.display_name {
        fields.insert("tenant_display_name".to_owned(), name.clone().into());
    }
    if let Some(settings) = &host.settings
        && let Ok(value) = serde_json::to_value(settings)
    {
        fields.insert("tenant_settings".to_owned(), value);
    }
    fields
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    type R = Result<(), Box<dyn Error>>;

    const A: &str = "00000000-0000-4000-8000-00000000000a";
    const B: &str = "00000000-0000-4000-8000-00000000000b";

    fn idp(hosts: &str) -> Result<IdpConfig, serde_yaml::Error> {
        serde_yaml::from_str(&format!("hosts: '{hosts}'"))
    }

    #[test]
    fn each_tenant_gets_only_its_own_name_and_nav() -> R {
        let idp = idp(&format!(
            r#"{{"a.example": {{"issuer_url": "https://kc.example/realms/a", "tenant_id": "{A}", "display_name": "Example A", "settings": {{"frontend": {{"nav": {{"hide": ["zone:reports"]}}}}}}}},
               "b.example": {{"issuer_url": "https://kc.example/realms/b", "tenant_id": "{B}", "display_name": "Example B", "settings": {{"frontend": {{"nav": {{"planned": [], "hide": ["zone:aicost"]}}}}}}}}}}"#
        ))?;

        assert_eq!(
            serde_json::Value::Object(me_fields(&idp, A)),
            serde_json::json!({
                "tenant_display_name": "Example A",
                "tenant_settings": {"frontend": {"nav": {"hide": ["zone:reports"]}}},
            })
        );
        assert_eq!(
            serde_json::Value::Object(me_fields(&idp, B)),
            serde_json::json!({
                "tenant_display_name": "Example B",
                "tenant_settings": {"frontend": {"nav": {"hide": ["zone:aicost"], "planned": []}}},
            })
        );
        Ok(())
    }

    #[test]
    fn a_tenant_without_a_host_entry_gets_no_fields() -> R {
        let idp = idp(&format!(
            r#"{{"a.example": {{"issuer_url": "https://kc.example/realms/a", "tenant_id": "{A}", "display_name": "Example A"}}}}"#
        ))?;

        assert!(
            me_fields(&idp, B).is_empty(),
            "tenant B must not get the name of tenant A"
        );
        assert!(me_fields(&idp, "not-a-uuid").is_empty());
        assert!(me_fields(&IdpConfig::default(), A).is_empty());
        assert_eq!(
            me_fields(&idp, A).len(),
            1,
            "no settings set: only the name"
        );
        Ok(())
    }

    #[test]
    fn an_unknown_settings_key_is_refused() {
        let refused = idp(&format!(
            r#"{{"a.example": {{"tenant_id": "{A}", "settings": {{"frontend": {{"nav": {{"order": []}}}}}}}}}}"#
        ));
        assert!(refused.is_err());
    }
}
