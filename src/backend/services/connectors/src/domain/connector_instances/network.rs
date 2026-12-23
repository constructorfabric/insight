use std::net::Ipv6Addr;

use url::{Host, Url};

use crate::domain::connector_catalog::Network;

const HTTPS: &str = "https://";

const NOT_HTTPS: &str = "Enter an https URL.";
const NO_HOST: &str = "Enter an address with a host name.";
const CREDENTIALS: &str = "Remove the user name and password from the address.";
const SPACES: &str = "Remove the spaces and control characters from the address.";
const BACKSLASH: &str = "Remove the backslash from the address.";
const HOST_ONLY: &str = "Enter only a host name, with no scheme and no path.";
const PORT: &str = "Remove the port. Enter only a host name or an IP address.";
const HOST_FORM: &str =
    "Enter the host name in ASCII: letters, digits, hyphens and underscores between dots.";

pub(crate) fn check(kind: Network, raw: &str) -> Result<(), &'static str> {
    if raw.is_empty() {
        return Err(NO_HOST);
    }
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(SPACES);
    }
    // SAFETY: a WHATWG parser reads `\` as `/` and other clients do not, so
    // the two can send the request to different hosts.
    if raw.contains('\\') {
        return Err(BACKSLASH);
    }
    let url = match kind {
        Network::Url if !raw.to_ascii_lowercase().starts_with(HTTPS) => return Err(NOT_HTTPS),
        Network::Url if raw[HTTPS.len()..].starts_with('/') => return Err(NO_HOST),
        Network::Url => Url::parse(raw),
        Network::Host if raw.contains(['/', '?', '#']) => return Err(HOST_ONLY),
        Network::Host if raw.starts_with('[') && !raw.contains(']') => return Err(HOST_FORM),
        Network::Host if raw.contains(':') && !(raw.starts_with('[') && raw.ends_with(']')) => {
            return Err(PORT);
        }
        Network::Host => Url::parse(&format!("{HTTPS}{raw}")),
    };
    let url = url.map_err(|_| NO_HOST)?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(CREDENTIALS);
    }
    // SAFETY: the URL parser normalises the host. A client that reads the host as
    // written can connect to a different host.
    let written = written_host(kind, raw);
    let kept = match url.host() {
        None => return Err(NO_HOST),
        Some(Host::Ipv6(address)) => written_ipv6(written) == Some(address),
        Some(Host::Ipv4(_) | Host::Domain(_)) => url
            .host_str()
            .is_some_and(|host| host.eq_ignore_ascii_case(written)),
    };
    if !kept || !plain_host(written) {
        return Err(HOST_FORM);
    }
    Ok(())
}

fn written_host(kind: Network, raw: &str) -> &str {
    let authority = match kind {
        Network::Url => raw[HTTPS.len()..]
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default(),
        Network::Host => raw,
    };
    let host = authority.rsplit('@').next().unwrap_or(authority);
    match host.find(']') {
        Some(end) if host.starts_with('[') => &host[..=end],
        _ => host.split(':').next().unwrap_or(host),
    }
}

fn written_ipv6(host: &str) -> Option<Ipv6Addr> {
    host.strip_prefix('[')?.strip_suffix(']')?.parse().ok()
}

fn plain_host(host: &str) -> bool {
    host.starts_with('[')
        || host.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
}

#[cfg(test)]
mod tests;
