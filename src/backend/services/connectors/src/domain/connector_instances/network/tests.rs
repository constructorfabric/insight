use super::check;
use crate::domain::connector_catalog::Network;

fn accepted(kind: Network, values: &[&str]) -> Vec<String> {
    values
        .iter()
        .filter(|raw| check(kind, raw).is_ok())
        .map(|raw| (*raw).to_owned())
        .collect()
}

#[test]
fn a_url_field_needs_https_a_host_and_no_credentials() {
    let accepted = accepted(
        Network::Url,
        &[
            "http://jira.example.com",
            "ftp://jira.example.com",
            "jira.example.com",
            "https://",
            "https:///path",
            "https://user:token@jira.example.com/",
            "https://x:443@10.0.0.1/",
            "https://jira.example.com/a b",
            "https://jira.example.com\t/",
            "https://jira.example.com:99999/",
            " https://jira.example.com",
            "",
        ],
    );
    assert!(accepted.is_empty(), "must be refused: {accepted:?}");
}

#[test]
fn a_url_field_accepts_any_well_formed_https_address() {
    for raw in [
        "https://example.atlassian.net",
        "HTTPS://Example.COM/rest/api",
        "https://jira.example.com:8443/",
        "https://123.example.com/",
        "https://8.8.8.8/",
        "https://[2606:4700::1111]/",
        "https://10.1.2.3/",
        "https://127.0.0.1:8080/",
        "https://[::1]:8080/",
        "https://[fe80::1]/",
        "https://169.254.169.254/",
        "https://localhost/",
        "https://clickhouse:8123/",
        "https://gitlab.internal/",
        "https://printer.local/",
        "https://example.svc/",
    ] {
        assert_eq!(check(Network::Url, raw), Ok(()), "should accept {raw:?}");
    }
}

#[test]
fn a_host_field_takes_a_host_name_or_an_ip_address_only() {
    let refused = accepted(
        Network::Host,
        &[
            "https://dc1.example.com",
            "dc1.example.com/path",
            "admin@dc1.example.com",
            "dc1 .example.com",
            "",
            "10.0.0.1\t",
            "dc1.example.com:abc",
        ],
    );
    assert!(refused.is_empty(), "must be refused: {refused:?}");
    for raw in [
        "dc1.corp.example.com",
        "10.0.0.5",
        "localhost",
        "dc1",
        "dc1.corp.local",
        "[::1]",
    ] {
        assert_eq!(check(Network::Host, raw), Ok(()), "should accept {raw:?}");
    }
}

#[test]
fn a_host_is_accepted_only_in_the_form_that_a_url_parser_keeps() {
    let refused = [
        (Network::Host, "dc1.example.com:636"),
        (Network::Host, "10.0.0.5:389"),
        (Network::Host, "[::1]:636"),
        (Network::Host, "*.example.com"),
        (Network::Host, "dc1..example.com"),
        (Network::Host, ".example.com"),
        (Network::Host, "dc1.example.com."),
        (Network::Host, "-dc1.example.com"),
        (Network::Host, "dc1-.example.com"),
        (Network::Host, "dc1\u{200b}.example.com"),
        (Network::Host, "dc\u{ad}1.example.com"),
        (Network::Host, "dc1%2eexample.com"),
        (Network::Host, "0x7f.0.0.1"),
        (Network::Host, "010.0.0.5"),
        (Network::Host, "b\u{fc}cher.example.com"),
        (Network::Host, "[0:0::1]"),
        (Network::Url, "https://*.example.com/"),
        (Network::Url, "https://jira..example.com/"),
        (Network::Url, "https://-jira.example.com/"),
        (Network::Url, "https://jira-.example.com/"),
        (Network::Url, "https://ex%61mple.com/"),
        (Network::Url, "https://jira\u{ad}.example.com/"),
        (Network::Url, "https://jira\u{200b}.example.com/"),
        (Network::Url, "https://0x7f.0.0.1/"),
        (Network::Url, "https://example.com./"),
    ];
    let accepted: Vec<_> = refused
        .iter()
        .filter(|(kind, raw)| check(*kind, raw).is_ok())
        .collect();
    assert!(accepted.is_empty(), "must be refused: {accepted:?}");

    for (kind, raw) in [
        (Network::Host, "DC1.Example.COM"),
        (Network::Host, "dc_1.corp.example.com"),
        (Network::Host, "[FE80::1]"),
        (Network::Url, "https://Jira.Example.COM:8443/rest"),
        (Network::Url, "https://ci_runner.example.com/"),
    ] {
        assert_eq!(check(kind, raw), Ok(()), "should accept {raw:?}");
    }
}

#[test]
fn a_backslash_is_refused_because_parsers_read_it_differently() {
    let urls = accepted(
        Network::Url,
        &[
            r"https://169.254.169.254\.example.com/",
            r"https://example.com\@10.0.0.1/",
        ],
    );
    let hosts = accepted(Network::Host, &[r"10.0.0.1\.example.com"]);
    assert!(urls.is_empty(), "must be refused: {urls:?}");
    assert!(hosts.is_empty(), "must be refused: {hosts:?}");
}
