use super::check;
use crate::domain::connector_catalog::Network;

fn refused(kind: Network, values: &[&str]) -> Vec<String> {
    values
        .iter()
        .filter(|raw| check(kind, raw).is_ok())
        .map(|raw| (*raw).to_owned())
        .collect()
}

#[test]
fn a_url_field_refuses_every_address_inside_the_deployment() {
    let accepted = refused(
        Network::Url,
        &[
            "https://169.254.169.254/latest/meta-data/",
            "https://127.0.0.1:8080/",
            "https://localhost/",
            "https://[::1]:8080/",
            "https://10.1.2.3/",
            "https://172.20.0.5/",
            "https://192.168.1.10/",
            "https://100.64.0.1/",
            "https://[fc00::1]/",
            "https://[fe80::1]/",
            "https://0.0.0.0/",
            "https://[::ffff:10.0.0.1]/",
            "https://[64:ff9b::a9fe:a9fe]/",
            "https://[2002:a00:1::1]/",
            "https://127.1/",
            "https://0x7f.0.0.1/",
            "https://127.0.0%2E1/",
            "https://clickhouse/",
            "https://clickhouse:8123/",
            "https://svc.namespace.svc.cluster.local/",
            "https://example.svc/",
            "https://printer.local/",
            "https://gitlab.internal/",
            "https://router.home.arpa/",
            "https://127.0.0.\u{ff11}/",
        ],
    );
    assert!(accepted.is_empty(), "must be refused: {accepted:?}");
}

#[test]
fn a_url_field_needs_https_a_host_and_no_credentials() {
    let accepted = refused(
        Network::Url,
        &[
            "http://jira.example.com",
            "ftp://jira.example.com",
            "jira.example.com",
            "https://",
            "https:///path",
            "https://user:token@jira.example.com/",
            "https://jira.example.com/a b",
            " https://jira.example.com",
            "",
        ],
    );
    assert!(accepted.is_empty(), "must be refused: {accepted:?}");
}

#[test]
fn a_url_field_accepts_a_public_https_address() {
    for raw in [
        "https://example.atlassian.net",
        "HTTPS://Example.COM/rest/api",
        "https://jira.example.com:8443/",
        "https://123.example.com/",
        "https://8.8.8.8/",
        "https://[2606:4700::1111]/",
    ] {
        assert_eq!(check(Network::Url, raw), Ok(()), "should accept {raw:?}");
    }
}

#[test]
fn a_host_field_takes_a_public_name_only() {
    let accepted = refused(
        Network::Host,
        &[
            "10.0.0.5",
            "localhost",
            "dc1",
            "dc1.corp.local",
            "https://dc1.example.com",
            "dc1.example.com/path",
            "admin@dc1.example.com",
            "dc1 .example.com",
            "",
        ],
    );
    assert!(accepted.is_empty(), "must be refused: {accepted:?}");
    for raw in ["dc1.corp.example.com", "dc1.example.com:636"] {
        assert_eq!(check(Network::Host, raw), Ok(()), "should accept {raw:?}");
    }
}
