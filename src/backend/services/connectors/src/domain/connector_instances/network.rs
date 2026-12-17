use url::Url;

use crate::domain::connector_catalog::Network;

const HTTPS: &str = "https://";

const NOT_HTTPS: &str = "Enter an https URL.";
const NO_HOST: &str = "Enter an address with a host name.";
const CREDENTIALS: &str = "Remove the user name and password from the address.";
const SPACES: &str = "Remove the spaces and control characters from the address.";
const BACKSLASH: &str = "Remove the backslash from the address.";
const HOST_ONLY: &str = "Enter only a host name, with no scheme and no path.";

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
        Network::Host => Url::parse(&format!("{HTTPS}{raw}")),
    };
    let url = url.map_err(|_| NO_HOST)?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(CREDENTIALS);
    }
    if url.host().is_none() {
        return Err(NO_HOST);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
