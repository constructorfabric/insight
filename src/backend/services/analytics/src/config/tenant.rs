use std::collections::HashMap;

use serde::Deserialize;
use uuid::Uuid;

use super::GearConfig;

pub type TenantSettingsMap = HashMap<Uuid, TenantSettings>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TenantSettings {
    pub metric_catalog: TenantMetricCatalog,
    pub ai_assist: TenantAiAssist,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TenantMetricCatalog {
    pub tenant_metrics_enabled: Option<bool>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TenantAiAssist {
    pub enabled: Option<bool>,
    pub admin_only: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveSettings {
    pub tenant_metrics_enabled: bool,
    pub ai_enabled: bool,
    pub ai_admin_only: bool,
}

impl GearConfig {
    #[must_use]
    pub fn effective(&self, tenant: Uuid) -> EffectiveSettings {
        let entry = self
            .tenant_settings
            .get(&tenant)
            .copied()
            .unwrap_or_default();

        EffectiveSettings {
            tenant_metrics_enabled: entry
                .metric_catalog
                .tenant_metrics_enabled
                .unwrap_or(self.metric_catalog.tenant_metrics_enabled),
            ai_enabled: entry.ai_assist.enabled.unwrap_or(self.ai_assist.enabled),
            ai_admin_only: entry
                .ai_assist
                .admin_only
                .unwrap_or(self.ai_assist.admin_only),
        }
    }

    #[must_use]
    pub fn ai_enabled_anywhere(&self) -> bool {
        self.ai_assist.enabled
            || self
                .tenant_settings
                .values()
                .any(|entry| entry.ai_assist.enabled == Some(true))
    }
}

pub(super) fn de_tenant_settings<'de, D>(d: D) -> Result<TenantSettingsMap, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum MapOrStr {
        Map(TenantSettingsMap),
        Str(String),
    }

    match MapOrStr::deserialize(d)? {
        MapOrStr::Map(map) => Ok(map),
        MapOrStr::Str(raw) if raw.trim().is_empty() => Ok(HashMap::new()),
        MapOrStr::Str(raw) => serde_json::from_str(&raw)
            .map_err(|e| serde::de::Error::custom(format!("tenant_settings JSON object: {e}"))),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    type R = Result<(), Box<dyn std::error::Error>>;

    const TENANT_A: Uuid = Uuid::from_u128(0xaaaa_aaaa_0000_4000_8000_0000_0000_000a);
    const TENANT_B: Uuid = Uuid::from_u128(0xbbbb_bbbb_0000_4000_8000_0000_0000_000b);
    const TENANT_C: Uuid = Uuid::from_u128(0xcccc_cccc_0000_4000_8000_0000_0000_000c);

    fn config(gear: serde_json::Value) -> Result<GearConfig, serde_json::Error> {
        serde_json::from_value(gear)
    }

    #[test]
    fn a_tenant_entry_overrides_the_install_default_for_that_tenant_only() -> R {
        let settings = json!({
            TENANT_A.to_string(): {
                "metric_catalog": { "tenant_metrics_enabled": true },
                "ai_assist": { "enabled": true, "admin_only": false }
            },
            TENANT_B.to_string(): { "ai_assist": { "enabled": false } }
        });
        let gear = config(json!({
            "metric_catalog": { "tenant_metrics_enabled": false },
            "ai_assist": { "enabled": true, "admin_only": true },
            "tenant_settings": settings.to_string()
        }))?;

        let cases = [
            (TENANT_A, (true, true, false)),
            (TENANT_B, (false, false, true)),
            (TENANT_C, (false, true, true)),
            (Uuid::nil(), (false, true, true)),
        ];
        for (tenant, (metrics, ai, admin_only)) in cases {
            assert_eq!(
                gear.effective(tenant),
                EffectiveSettings {
                    tenant_metrics_enabled: metrics,
                    ai_enabled: ai,
                    ai_admin_only: admin_only,
                },
                "tenant {tenant}"
            );
        }
        Ok(())
    }

    #[test]
    fn tenant_settings_accept_a_map_or_an_empty_string() -> R {
        let as_map = config(json!({
            "tenant_settings": { TENANT_A.to_string(): { "ai_assist": { "enabled": true } } }
        }))?;
        assert_eq!(
            as_map.tenant_settings[&TENANT_A].ai_assist.enabled,
            Some(true)
        );

        for empty in ["", "  "] {
            let gear = config(json!({ "tenant_settings": empty }))?;
            assert!(
                gear.tenant_settings.is_empty(),
                "should be empty: {empty:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn an_unknown_tenant_setting_stops_the_config_load() {
        for settings in [
            json!({ TENANT_A.to_string(): { "branding": {} } }),
            json!({ TENANT_A.to_string(): { "ai_assist": { "model": "x" } } }),
            json!({ "not-a-uuid": {} }),
        ] {
            let parsed = config(json!({ "tenant_settings": settings.to_string() }));
            assert!(parsed.is_err(), "should reject: {settings}");
        }
    }

    #[test]
    fn ai_is_on_somewhere_when_the_install_or_one_tenant_turns_it_on() -> R {
        let off = config(json!({}))?;
        assert!(!off.ai_enabled_anywhere());

        let install = config(json!({ "ai_assist": { "enabled": true } }))?;
        assert!(install.ai_enabled_anywhere());

        let one_tenant = config(json!({
            "tenant_settings": { TENANT_B.to_string(): { "ai_assist": { "enabled": true } } }
        }))?;
        assert!(one_tenant.ai_enabled_anywhere());
        assert!(!one_tenant.effective(TENANT_A).ai_enabled);
        Ok(())
    }
}
