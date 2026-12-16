use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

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

// SAFETY: a text check only. A public name can still resolve to an internal
// address; the egress NetworkPolicy (#4388) is the control.
pub(crate) fn check(kind: Network, raw: &str) -> Result<(), &'static str> {
    if raw.is_empty() {
        return Err(NO_HOST);
    }
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(SPACES);
    }
    // SAFETY: a WHATWG parser reads `\` as `/`, so the host would end before it.
    if raw.contains('\\') {
        return Err(BACKSLASH);
    }
    let authority = match kind {
        Network::Url => url_authority(raw)?,
        Network::Host if raw.contains(['/', '?', '#']) => return Err(HOST_ONLY),
        Network::Host => raw,
    };
    if authority.is_empty() {
        return Err(NO_HOST);
    }
    if authority.contains('@') {
        return Err(CREDENTIALS);
    }
    if !permitted_host(hostname_of(authority)) {
        return Err(INTERNAL);
    }
    Ok(())
}

fn url_authority(raw: &str) -> Result<&str, &'static str> {
    if !raw.to_ascii_lowercase().starts_with(HTTPS) {
        return Err(NOT_HTTPS);
    }
    let rest = &raw[HTTPS.len()..];
    Ok(rest.split(['/', '?', '#']).next().unwrap_or(""))
}

fn hostname_of(authority: &str) -> &str {
    if let Some(rest) = authority.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest);
    }
    authority.split(':').next().unwrap_or(authority)
}

fn permitted_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    if let Ok(address) = host.parse::<IpAddr>() {
        return is_public_address(address);
    }
    if is_address_ipaddr_cannot_parse(&host) {
        return false;
    }
    host.contains('.')
        && !INTERNAL_SUFFIXES
            .iter()
            .any(|suffix| host.ends_with(suffix))
}

// SAFETY: a client connects to an IPv6 literal with a zone id, to IPv4 shorthand
// (`127.1`, `0x7f.0.0.1`), to a percent-encoded host, and IDNA maps `１` to `1`.
fn is_address_ipaddr_cannot_parse(host: &str) -> bool {
    let last_label = host.rsplit('.').next().unwrap_or(host);
    !host.is_ascii()
        || host.contains([':', '%'])
        || last_label.starts_with(|c: char| c.is_ascii_digit())
}

fn is_public_address(address: IpAddr) -> bool {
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

#[cfg(test)]
mod tests;
