use std::collections::HashMap;
use std::sync::Arc;

use secrecy::SecretString;

use crate::config::{AuthenticatorConfig, HostIdpConfig};
use crate::oidc::OidcClient;

pub struct IssuerSelector {
    by_host: HashMap<String, Arc<OidcClient>>,
    by_issuer: HashMap<String, Arc<OidcClient>>,
    any_host: Option<Arc<OidcClient>>,
}

impl IssuerSelector {
    pub fn build(cfg: &AuthenticatorConfig) -> anyhow::Result<Self> {
        Self::build_with_env(cfg, |name| std::env::var(name).ok())
    }

    fn build_with_env(
        cfg: &AuthenticatorConfig,
        env: impl Fn(&str) -> Option<String>,
    ) -> anyhow::Result<Self> {
        let idp = &cfg.idp;
        let http = crate::oidc::build_http(idp)?;

        if idp.hosts.is_empty() {
            let client = Arc::new(OidcClient::flat(idp, &cfg.redirect_uri, http));
            return Ok(Self {
                by_host: HashMap::new(),
                by_issuer: HashMap::from([(idp.issuer_url.clone(), client.clone())]),
                any_host: Some(client),
            });
        }

        let mut by_host = HashMap::new();
        let mut by_issuer: HashMap<String, Arc<OidcClient>> = HashMap::new();
        for (host, entry) in &idp.hosts {
            let tenant = entry
                .tenant_id
                .ok_or_else(|| anyhow::anyhow!("idp.hosts.{host}.tenant_id is required"))?;
            let client = Arc::new(OidcClient::for_host(
                idp,
                entry,
                host_client_secret(host, entry, &env)?,
                tenant,
                &cfg.redirect_uri,
                http.clone(),
            ));
            let key = normalize_host(host);
            anyhow::ensure!(
                by_host.insert(key.clone(), client.clone()).is_none(),
                "idp.hosts: two keys normalize to the same host {key:?}"
            );
            anyhow::ensure!(
                by_issuer.insert(entry.issuer_url.clone(), client).is_none(),
                "idp.hosts: issuer {:?} appears under two hosts — an issuer must map \
                 to exactly one client registration (sessions resolve by issuer alone)",
                entry.issuer_url
            );
        }
        Ok(Self {
            by_host,
            by_issuer,
            any_host: None,
        })
    }

    #[must_use]
    pub fn for_host(&self, host: &str) -> Option<Arc<OidcClient>> {
        if let Some(single) = &self.any_host {
            return Some(single.clone());
        }
        self.by_host.get(&normalize_host(host)).cloned()
    }

    #[must_use]
    pub fn for_issuer(&self, issuer: &str) -> Option<Arc<OidcClient>> {
        self.by_issuer.get(issuer).cloned()
    }

    #[must_use]
    pub fn for_stored_issuer(&self, issuer: &str) -> Option<Arc<OidcClient>> {
        if issuer.is_empty() {
            return self.any_host.clone();
        }
        self.for_issuer(issuer)
    }
}

fn host_client_secret(
    host: &str,
    entry: &HostIdpConfig,
    env: impl Fn(&str) -> Option<String>,
) -> anyhow::Result<Option<SecretString>> {
    let Some(name) = &entry.client_secret_env else {
        return Ok(entry.client_secret.clone());
    };
    let secret = env(name).filter(|value| !value.is_empty()).ok_or_else(|| {
        anyhow::anyhow!("idp.hosts.{host}.client_secret_env names {name:?}, which is not set")
    })?;
    Ok(Some(SecretString::from(secret)))
}

#[must_use]
pub fn normalize_host(raw: &str) -> String {
    let host = raw.trim().to_ascii_lowercase();
    let host = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or(rest).to_owned(),
        None => match host.rsplit_once(':') {
            Some((name, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => {
                name.to_owned()
            }
            _ => host,
        },
    };
    host.trim_end_matches('.').to_owned()
}

#[must_use]
pub fn unverified_issuer(jwt: &str) -> Option<String> {
    crate::oidc::payload_string(jwt, "iss")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use secrecy::ExposeSecret as _;

    use super::*;
    use crate::config::IdpConfig;

    fn cfg_with_hosts(hosts: &[(&str, &str)]) -> AuthenticatorConfig {
        AuthenticatorConfig {
            redirect_uri: "https://gw.example/auth/callback".to_owned(),
            idp: IdpConfig {
                issuer_url: "https://idp.example".to_owned(),
                client_id: "flat-client".to_owned(),
                hosts: hosts
                    .iter()
                    .map(|(host, issuer)| {
                        (
                            (*host).to_owned(),
                            HostIdpConfig {
                                issuer_url: (*issuer).to_owned(),
                                client_id: format!("client-{issuer}"),
                                tenant_id: Some(uuid::Uuid::new_v5(
                                    &uuid::Uuid::NAMESPACE_DNS,
                                    host.as_bytes(),
                                )),
                                ..HostIdpConfig::default()
                            },
                        )
                    })
                    .collect(),
                ..IdpConfig::default()
            },
            ..AuthenticatorConfig::default()
        }
    }

    #[test]
    fn empty_map_is_single_issuer_mode_matching_any_host() {
        let selector = IssuerSelector::build(&cfg_with_hosts(&[])).unwrap();
        for host in ["a.example", "b.example:8443", "ANYTHING", ""] {
            let client = selector.for_host(host).expect("degenerate matches all");
            assert_eq!(client.issuer(), "https://idp.example", "host {host:?}");
            assert_eq!(
                client.host_tenant(),
                None,
                "the flat config binds no tenant"
            );
        }
        assert!(selector.for_issuer("https://idp.example").is_some());
        assert!(selector.for_stored_issuer("").is_some());
    }

    #[test]
    fn multi_entry_map_selects_by_exact_host_and_fails_closed() {
        let selector = IssuerSelector::build(&cfg_with_hosts(&[
            ("a.example", "https://kc.example/realms/a"),
            ("b.example", "https://kc.example/realms/b"),
        ]))
        .unwrap();

        let a = selector
            .for_host("a.example")
            .expect("a.example configured");
        assert_eq!(a.issuer(), "https://kc.example/realms/a");
        let b = selector
            .for_host("b.example")
            .expect("b.example configured");
        assert_eq!(b.issuer(), "https://kc.example/realms/b");

        for unknown in ["c.example", "a.example.evil", "example", ""] {
            assert!(
                selector.for_host(unknown).is_none(),
                "should fail closed: {unknown:?}"
            );
        }
        assert_ne!(a.host_tenant(), None, "a host client carries its tenant");
        assert_ne!(
            a.host_tenant(),
            b.host_tenant(),
            "each host has its own tenant"
        );

        assert!(selector.for_issuer("https://idp.example").is_none());
        assert!(selector.for_stored_issuer("").is_none());
        assert!(
            selector
                .for_stored_issuer("https://kc.example/realms/a")
                .is_some()
        );
    }

    #[test]
    fn host_matching_normalizes_case_and_port() {
        let selector = IssuerSelector::build(&cfg_with_hosts(&[(
            "a.example",
            "https://kc.example/realms/a",
        )]))
        .unwrap();
        for host in ["A.Example", "a.example:443", "a.example.", "A.EXAMPLE:8443"] {
            assert!(selector.for_host(host).is_some(), "should match: {host:?}");
        }
    }

    #[test]
    fn duplicate_issuer_across_hosts_is_rejected() {
        let cfg = cfg_with_hosts(&[
            ("a.example", "https://kc.example/realms/shared"),
            ("b.example", "https://kc.example/realms/shared"),
        ]);
        assert!(IssuerSelector::build(&cfg).is_err());
    }

    #[test]
    fn a_host_reads_its_client_secret_from_the_named_env_var() {
        let env = |name: &str| (name == "TENANT_A_SECRET").then(|| "from-env".to_owned());
        let cases = [
            ("no secret: the flat one applies", None, None, Ok(None)),
            ("inline secret", Some("inline"), None, Ok(Some("inline"))),
            (
                "secret from the env var",
                None,
                Some("TENANT_A_SECRET"),
                Ok(Some("from-env")),
            ),
            ("env var not set", None, Some("MISSING"), Err(())),
        ];
        for (case, inline, env_name, expected) in cases {
            let entry = HostIdpConfig {
                client_secret: inline.map(|s| SecretString::from(s.to_owned())),
                client_secret_env: env_name.map(str::to_owned),
                ..HostIdpConfig::default()
            };
            let secret = host_client_secret("a.example", &entry, env)
                .map(|secret| secret.map(|s| s.expose_secret().to_owned()))
                .map_err(|_| ());
            assert_eq!(
                secret,
                expected.map(|s| s.map(str::to_owned)),
                "case: {case}"
            );
        }
    }

    #[test]
    fn a_missing_client_secret_env_var_stops_the_start() {
        let mut cfg = cfg_with_hosts(&[("a.example", "https://kc.example/realms/a")]);
        cfg.idp
            .hosts
            .get_mut("a.example")
            .unwrap()
            .client_secret_env = Some("TENANT_A_SECRET".to_owned());

        assert!(IssuerSelector::build_with_env(&cfg, |_| None).is_err());
        assert!(IssuerSelector::build_with_env(&cfg, |_| Some("s".to_owned())).is_ok());
    }

    #[test]
    fn normalize_host_strips_port_case_and_trailing_dot() {
        let cases = [
            ("Portal.Example", "portal.example"),
            ("portal.example:8443", "portal.example"),
            ("portal.example.", "portal.example"),
            ("  portal.example  ", "portal.example"),
            ("[::1]:8443", "::1"),
            ("[2001:db8::1]", "2001:db8::1"),
            ("portal.example:x", "portal.example:x"),
        ];
        for (raw, expected) in cases {
            assert_eq!(normalize_host(raw), expected, "for {raw:?}");
        }
    }
}
