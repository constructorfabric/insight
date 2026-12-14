use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

// SAFETY: `git` treats the URL as a transport selector: `ext::` runs an
// arbitrary shell command, and a raw path reaches the local filesystem.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CloneUrl(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloneUrlPolicy<'a> {
    pub allow_file: bool,
    pub allowed_hosts: &'a [String],
}

impl CloneUrlPolicy<'_> {
    #[must_use]
    pub const fn http_only() -> Self {
        Self {
            allow_file: false,
            allowed_hosts: &[],
        }
    }

    #[must_use]
    pub const fn with_file_origins() -> Self {
        Self {
            allow_file: true,
            allowed_hosts: &[],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CloneUrlError {
    #[error("`repo` is empty")]
    Empty,
    #[error("`repo` starts with `-` and would be read as a git option")]
    LeadingDash,
    #[error("`repo` contains whitespace or a control character")]
    ControlCharacter,
    #[error("`repo` must be an http(s) URL, got scheme `{0}`")]
    UnsupportedScheme(String),
    #[error("`repo` has no host")]
    MissingAuthority,
    #[error("`repo` must not embed credentials")]
    Userinfo,
    #[error("`repo` host `{0}` is not an origin this service may reach")]
    ForbiddenHost(String),
}

const INTERNAL_SUFFIXES: [&str; 5] = [".local", ".internal", ".svc", ".localhost", ".home.arpa"];

const HTTP: &str = "http://";
const HTTPS: &str = "https://";
const FILE: &str = "file://";

impl CloneUrl {
    pub fn parse(raw: &str, policy: CloneUrlPolicy<'_>) -> Result<Self, CloneUrlError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(CloneUrlError::Empty);
        }
        if trimmed.starts_with('-') {
            return Err(CloneUrlError::LeadingDash);
        }
        if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(CloneUrlError::ControlCharacter);
        }

        let lower = trimmed.to_ascii_lowercase();
        let authority = if lower.starts_with(HTTP) {
            &trimmed[HTTP.len()..]
        } else if lower.starts_with(HTTPS) {
            &trimmed[HTTPS.len()..]
        } else if policy.allow_file && lower.starts_with(FILE) {
            if trimmed[FILE.len()..].is_empty() {
                return Err(CloneUrlError::MissingAuthority);
            }
            return Ok(Self(trimmed.to_owned()));
        } else {
            return Err(CloneUrlError::UnsupportedScheme(scheme_of(trimmed)));
        };

        let host = authority.split(['/', '?', '#']).next().unwrap_or("");
        if host.is_empty() {
            return Err(CloneUrlError::MissingAuthority);
        }
        if host.contains('@') {
            return Err(CloneUrlError::Userinfo);
        }

        let name = hostname_of(host);
        if !permitted_host(name, policy.allowed_hosts) {
            return Err(CloneUrlError::ForbiddenHost(name.to_owned()));
        }

        Ok(Self(trimmed.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn hostname_of(authority: &str) -> &str {
    if let Some(rest) = authority.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest);
    }
    authority.split(':').next().unwrap_or(authority)
}

pub(crate) fn permitted_host(host: &str, allowed: &[String]) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    if is_allowlisted(&host, allowed) {
        return true;
    }

    if let Ok(address) = host.parse::<IpAddr>() {
        return is_public_address(address);
    }
    if is_address_ipaddr_cannot_parse(&host) {
        return false;
    }

    // A name with no dot is a cluster-internal service; the reserved suffixes
    // are the ones Kubernetes and mDNS put on the pod's own resolver path.
    if !host.contains('.') {
        return false;
    }
    !INTERNAL_SUFFIXES
        .iter()
        .any(|suffix| host.ends_with(suffix))
}

pub(crate) fn is_allowlisted(host: &str, allowed: &[String]) -> bool {
    let host = host.trim_end_matches('.');
    if host.is_empty() {
        return false;
    }
    match host.parse::<IpAddr>() {
        Ok(address) => is_allowlisted_address(address, allowed),
        Err(_) => allowed.iter().any(|entry| entry.eq_ignore_ascii_case(host)),
    }
}

// SAFETY: only an IPv4-mapped address dials the IPv4 it carries; a 6to4 or NAT64
// one reaches it through a relay, so it never matches an IPv4 entry.
fn is_allowlisted_address(address: IpAddr, allowed: &[String]) -> bool {
    let address = address.to_canonical();
    allowed
        .iter()
        .filter_map(|entry| entry.parse::<IpAddr>().ok())
        .any(|entry| entry.to_canonical() == address)
}

// SAFETY: curl connects to an IPv6 literal with a zone id, to IPv4 shorthand
// (`127.1`, `0x7f.0.0.1`), to a percent-encoded host, and IDNA maps `１` to `1`.
fn is_address_ipaddr_cannot_parse(host: &str) -> bool {
    let last_label = host.rsplit('.').next().unwrap_or(host);
    !host.is_ascii()
        || host.contains([':', '%'])
        || last_label.starts_with(|c: char| c.is_ascii_digit())
}

const METADATA_OUTSIDE_LINK_LOCAL: [IpAddr; 3] = [
    IpAddr::V4(Ipv4Addr::new(100, 100, 100, 200)),
    IpAddr::V6(Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254)),
    IpAddr::V6(Ipv6Addr::new(0xfd20, 0xce, 0, 0, 0, 0, 0, 0x254)),
];

// SAFETY: a name may resolve into a private network, where self-hosted git
// servers live. Loopback, link-local and the cloud metadata services reach the
// pod or its cloud credentials, which no git origin is.
pub(crate) fn is_pod_or_metadata_address(address: IpAddr) -> bool {
    if METADATA_OUTSIDE_LINK_LOCAL.contains(&address) {
        return true;
    }
    match address {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unicast_link_local()
                || is_local_use_nat64(v6)
                || embedded_ipv4(v6).is_some_and(|v4| is_pod_or_metadata_address(IpAddr::V4(v4)))
        }
    }
}

pub(crate) fn is_public_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => {
            let internal = v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.is_unicast_link_local()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || is_local_use_nat64(v6);
            !internal && embedded_ipv4(v6).is_none_or(is_public_v4)
        }
    }
}

fn is_public_v4(v4: Ipv4Addr) -> bool {
    let special_purpose = matches!(
        v4.octets(),
        [0 | 240..=255, ..] | [100, 64..=127, ..] | [192, 0, 0, _] | [198, 18 | 19, ..]
    );
    !(special_purpose
        || v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_documentation()
        || v4.is_multicast())
}

fn embedded_ipv4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    let octets = v6.octets();
    let six_to_four = Ipv4Addr::new(octets[2], octets[3], octets[4], octets[5]);
    let low_32_bits = Ipv4Addr::new(octets[12], octets[13], octets[14], octets[15]);
    match v6.segments() {
        [0x2002, ..] => Some(six_to_four),
        [0, 0, 0, 0, 0, 0 | 0xffff, ..] | [0x64, 0xff9b, 0, 0, 0, 0, ..] => Some(low_32_bits),
        _ => None,
    }
}

fn is_local_use_nat64(v6: Ipv6Addr) -> bool {
    matches!(v6.segments(), [0x64, 0xff9b, 1, ..])
}

fn scheme_of(raw: &str) -> String {
    match raw.split_once("://") {
        Some((scheme, _)) => scheme.to_ascii_lowercase(),
        None => raw.split_once(':').map_or_else(
            || "none".to_owned(),
            |(scheme, _)| scheme.to_ascii_lowercase(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_every_destination_inside_the_deployment() {
        let cases = [
            ("cloud metadata", "http://169.254.169.254/latest/meta-data/"),
            ("loopback v4", "http://127.0.0.1:8080/a.git"),
            ("loopback name", "https://localhost/a.git"),
            ("loopback v6", "http://[::1]:8080/a.git"),
            ("private 10/8", "https://10.1.2.3/a.git"),
            ("private 172.16/12", "https://172.20.0.5/a.git"),
            ("private 192.168/16", "https://192.168.1.10/a.git"),
            ("carrier-grade NAT", "https://100.64.0.1/a.git"),
            ("unique-local v6", "http://[fc00::1]/a.git"),
            ("link-local v6", "http://[fe80::1]/a.git"),
            ("unspecified", "http://0.0.0.0/a.git"),
            ("this network 0/8", "http://0.10.0.1/a.git"),
            ("IETF protocol assignments", "http://192.0.0.8/a.git"),
            ("benchmarking 198.18/15", "http://198.19.0.1/a.git"),
            ("reserved 240/4", "http://240.0.0.1/a.git"),
            ("cluster service", "http://clickhouse/a.git"),
            (
                "cluster DNS",
                "http://svc.namespace.svc.cluster.local/a.git",
            ),
            ("mDNS", "http://printer.local/a.git"),
        ];
        let accepted: Vec<_> = cases
            .iter()
            .filter(|(_, raw)| {
                !matches!(
                    CloneUrl::parse(raw, CloneUrlPolicy::http_only()),
                    Err(CloneUrlError::ForbiddenHost(_))
                )
            })
            .collect();
        assert!(accepted.is_empty(), "must be refused: {accepted:?}");
    }

    #[test]
    fn refuses_an_internal_ipv4_address_written_as_ipv6() {
        let cases = [
            ("v4-mapped private", "http://[::ffff:10.0.0.1]/a.git"),
            (
                "v4-mapped metadata",
                "http://[::ffff:169.254.169.254]/a.git",
            ),
            ("v4-mapped loopback, hex", "http://[::ffff:7f00:1]/a.git"),
            ("v4-compatible private", "http://[::10.0.0.1]/a.git"),
            ("NAT64 private", "http://[64:ff9b::10.0.0.1]/a.git"),
            ("NAT64 metadata", "http://[64:ff9b::a9fe:a9fe]/a.git"),
            ("local-use NAT64", "http://[64:ff9b:1::808:808]/a.git"),
            ("6to4 private", "http://[2002:a00:1::1]/a.git"),
            ("6to4 metadata", "http://[2002:a9fe:a9fe::1]/a.git"),
        ];
        let accepted: Vec<_> = cases
            .iter()
            .filter(|(_, raw)| {
                !matches!(
                    CloneUrl::parse(raw, CloneUrlPolicy::http_only()),
                    Err(CloneUrlError::ForbiddenHost(_))
                )
            })
            .collect();
        assert!(accepted.is_empty(), "must be refused: {accepted:?}");
    }

    #[test]
    fn refuses_an_address_spelled_in_a_form_only_curl_reads() {
        let cases = [
            ("zone id", "http://[::ffff:127.0.0.1%250]/a.git"),
            (
                "zone id with a dot",
                "http://[::ffff:169.254.169.254%25a.b]/a.git",
            ),
            ("IPv4 shorthand", "http://127.1/a.git"),
            ("IPv4 hex", "http://0x7f.0.0.1/a.git"),
            ("IPv4 octal", "http://0177.0.0.1/a.git"),
            ("metadata shorthand", "http://169.254.43518/a.git"),
            ("percent-encoded dot", "http://127.0.0%2E1/a.git"),
            (
                "percent-encoded suffix",
                "http://a.svc%2Ecluster%2Elocal/a.git",
            ),
            ("fullwidth digit", "http://127.0.0.\u{ff11}/a.git"),
        ];
        let accepted: Vec<_> = cases
            .iter()
            .filter(|(_, raw)| {
                !matches!(
                    CloneUrl::parse(raw, CloneUrlPolicy::http_only()),
                    Err(CloneUrlError::ForbiddenHost(_))
                )
            })
            .collect();
        assert!(accepted.is_empty(), "must be refused: {accepted:?}");
    }

    #[test]
    fn a_name_with_digits_before_its_last_label_stays_reachable() {
        for raw in [
            "https://123.example.com/a.git",
            "https://git.example.com:8443/a.git",
        ] {
            assert!(
                CloneUrl::parse(raw, CloneUrlPolicy::http_only()).is_ok(),
                "should accept: {raw:?}"
            );
        }
    }

    #[test]
    fn a_public_ipv4_address_written_as_ipv6_stays_reachable() {
        for raw in [
            "http://[::ffff:8.8.8.8]/a.git",
            "http://[64:ff9b::808:808]/a.git",
            "http://[2002:808:808::1]/a.git",
            "http://[2606:4700::1111]/a.git",
        ] {
            assert!(
                CloneUrl::parse(raw, CloneUrlPolicy::http_only()).is_ok(),
                "should accept: {raw:?}"
            );
        }
    }

    #[test]
    fn the_public_neighbours_of_each_refused_ipv4_range_stay_reachable() {
        let cases = [
            "http://1.0.0.1/a.git",
            "http://100.63.255.254/a.git",
            "http://100.128.0.1/a.git",
            "http://191.255.255.254/a.git",
            "http://192.0.1.1/a.git",
            "http://198.17.255.254/a.git",
            "http://198.20.0.1/a.git",
        ];
        let refused: Vec<_> = cases
            .iter()
            .filter(|raw| CloneUrl::parse(raw, CloneUrlPolicy::http_only()).is_err())
            .collect();
        assert!(refused.is_empty(), "must stay reachable: {refused:?}");
    }

    #[test]
    fn the_allowlist_only_ever_widens() {
        let allowed = vec!["gitlab.internal".to_owned(), "10.1.2.3".to_owned()];
        let policy = CloneUrlPolicy {
            allow_file: false,
            allowed_hosts: &allowed,
        };

        for raw in [
            "https://gitlab.internal/g/a.git",
            "https://10.1.2.3/g/a.git",
        ] {
            assert!(
                CloneUrl::parse(raw, policy).is_ok(),
                "an allowlisted host must be reachable: {raw}"
            );
        }

        for raw in [
            "https://github.com/o/a.git",
            "https://gitlab.com/g/a.git",
            "https://bitbucket.org/w/a.git",
        ] {
            assert!(
                CloneUrl::parse(raw, policy).is_ok(),
                "a public vendor must need no configuration: {raw}"
            );
        }

        match CloneUrl::parse("http://169.254.169.254/latest.git", policy) {
            Err(CloneUrlError::ForbiddenHost(_)) => {}
            other => panic!("metadata must stay refused, got {other:?}"),
        }
    }

    #[test]
    fn accepts_http_and_https_case_insensitively() {
        let cases = [
            "http://example.com/a.git",
            "https://example.com/a.git",
            "HTTPS://Example.COM/a.git",
            "https://example.com:8443/group/sub/a.git",
        ];
        for raw in cases {
            let parsed = CloneUrl::parse(raw, CloneUrlPolicy::http_only());
            assert!(parsed.is_ok(), "should accept: {raw:?} ({parsed:?})");
        }
    }

    #[test]
    fn preserves_the_url_verbatim_so_cache_entries_keep_their_names() {
        let raw = "https://example.com/a.git";
        let Ok(parsed) = CloneUrl::parse(raw, CloneUrlPolicy::http_only()) else {
            panic!("should accept")
        };
        assert_eq!(parsed.as_str(), raw);
    }

    #[test]
    fn rejects_every_non_http_transport() {
        let cases = [
            "ext::sh -c id",
            "file:///tmp/x",
            "git://example.com/a.git",
            "ssh://example.com/a.git",
            "git@example.com:group/a.git",
            "/etc/passwd",
            "./relative",
            "example.com/a.git",
        ];
        for raw in cases {
            let parsed = CloneUrl::parse(raw, CloneUrlPolicy::http_only());
            assert!(parsed.is_err(), "should reject: {raw:?}");
        }
    }

    #[test]
    fn rejects_leading_dash_and_control_characters() {
        let cases = [
            "-u/tmp/payload",
            "--upload-pack=id",
            "https://example.com/a.git\nhttps://evil/b.git",
            "https://example.com/a b.git",
        ];
        for raw in cases {
            let parsed = CloneUrl::parse(raw, CloneUrlPolicy::http_only());
            assert!(parsed.is_err(), "should reject: {raw:?}");
        }
    }

    #[test]
    fn rejects_userinfo() {
        let cases = [
            "https://user:token@example.com/a.git",
            "http://user@example.com/a.git",
        ];
        for raw in cases {
            assert_eq!(
                CloneUrl::parse(raw, CloneUrlPolicy::http_only()),
                Err(CloneUrlError::Userinfo),
                "should reject: {raw:?}"
            );
        }
    }

    #[test]
    fn rejects_a_missing_host() {
        for raw in ["https://", "https:///a.git", "https://?x=1"] {
            assert_eq!(
                CloneUrl::parse(raw, CloneUrlPolicy::http_only()),
                Err(CloneUrlError::MissingAuthority),
                "should reject: {raw:?}"
            );
        }
    }

    #[test]
    fn file_url_allowed_only_under_the_escape_hatch() {
        let raw = "file:///tmp/fixture.git";
        assert_eq!(
            CloneUrl::parse(raw, CloneUrlPolicy::http_only()),
            Err(CloneUrlError::UnsupportedScheme("file".to_owned()))
        );
        assert!(CloneUrl::parse(raw, CloneUrlPolicy::with_file_origins()).is_ok());
    }

    #[test]
    fn the_escape_hatch_does_not_widen_anything_else() {
        for raw in ["ext::sh -c id", "ssh://example.com/a.git", "/etc/passwd"] {
            let parsed = CloneUrl::parse(raw, CloneUrlPolicy::with_file_origins());
            assert!(parsed.is_err(), "should still reject: {raw:?}");
        }
    }

    #[test]
    fn empty_is_its_own_error() {
        for raw in ["", "   "] {
            assert_eq!(
                CloneUrl::parse(raw, CloneUrlPolicy::http_only()),
                Err(CloneUrlError::Empty)
            );
        }
    }
}
