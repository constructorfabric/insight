use std::net::{Ipv4Addr, Ipv6Addr};

use url::{Host, Url};

use crate::domain::connector_catalog::Network;

const HTTPS: &str = "https://";
const INTERNAL_SUFFIXES: [&str; 5] = [".local", ".internal", ".svc", ".localhost", ".home.arpa"];

const NOT_HTTPS: &str = "Enter an https URL.";
const NO_HOST: &str = "Enter an address with a host name.";
const CREDENTIALS: &str = "Remove the user name and password from the address.";
const SPACES: &str = "Remove the spaces and control characters from the address.";
const BACKSLASH: &str = "Remove the backslash from the address.";
const HOST_ONLY: &str = "Enter only a host name, with no scheme and no path.";
const INTERNAL: &str =
    "Enter a public host name. The connector cannot reach a private, loopback or cluster address.";
const NOT_AS_WRITTEN: &str = "Enter the host name or IP address in its usual written form.";

// SAFETY: a text check only. A public name can still resolve to an internal
// address; the egress NetworkPolicy (#4388) is the control.
pub(crate) fn check(kind: Network, raw: &str) -> Result<(), &'static str> {
    if raw.is_empty() {
        return Err(NO_HOST);
    }
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(SPACES);
    }
    // SAFETY: a WHATWG parser reads `\` as `/`, so the host ends before it.
    if raw.contains('\\') {
        return Err(BACKSLASH);
    }
    let (url, after_scheme) = match kind {
        Network::Url if !raw.to_ascii_lowercase().starts_with(HTTPS) => return Err(NOT_HTTPS),
        Network::Url => (Url::parse(raw), &raw[HTTPS.len()..]),
        Network::Host if raw.contains(['/', '?', '#']) => return Err(HOST_ONLY),
        Network::Host => (Url::parse(&format!("{HTTPS}{raw}")), raw),
    };
    let url = url.map_err(|_| NO_HOST)?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(CREDENTIALS);
    }
    let Some(host) = url.host() else {
        return Err(NO_HOST);
    };
    // SAFETY: a client that is not WHATWG can read IPv4 shorthand, percent
    // encoding or IDNA differently, so a name or IPv4 host must be written as read.
    let (public, written_as_read) = match host {
        Host::Domain(name) => (permitted_name(name), written_as(after_scheme, name)),
        Host::Ipv4(v4) => (is_public_v4(v4), written_as(after_scheme, &v4.to_string())),
        Host::Ipv6(v6) => (is_public_v6(v6), true),
    };
    if !public {
        return Err(INTERNAL);
    }
    if !written_as_read {
        return Err(NOT_AS_WRITTEN);
    }
    Ok(())
}

fn written_as(after_scheme: &str, host: &str) -> bool {
    let Some((written, rest)) = after_scheme.split_at_checked(host.len()) else {
        return false;
    };
    written.eq_ignore_ascii_case(host)
        && (rest.is_empty() || rest.starts_with([':', '/', '?', '#']))
}

fn permitted_name(name: &str) -> bool {
    let name = name.trim_end_matches('.');
    let last_label = name.rsplit('.').next().unwrap_or(name);
    name.contains('.')
        && !last_label.starts_with(|c: char| c.is_ascii_digit())
        && !INTERNAL_SUFFIXES
            .iter()
            .any(|suffix| name.ends_with(suffix))
}

fn is_public_v6(v6: Ipv6Addr) -> bool {
    let internal = v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_multicast()
        || v6.is_unicast_link_local()
        || (v6.segments()[0] & 0xfe00) == 0xfc00
        || is_local_use_nat64(v6);
    !internal && embedded_ipv4(v6).is_none_or(is_public_v4)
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

#[cfg(test)]
mod tests;
