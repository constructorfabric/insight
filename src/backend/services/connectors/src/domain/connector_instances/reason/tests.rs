use super::Reason;

#[test]
fn a_reported_reason_hides_each_secret_value_in_every_form_it_is_written_in() {
    for (text, secrets, expected) in [
        (
            "401 for token example-token-long at https://example-token@tracker.example.com",
            vec!["example-token", "example-token-long", ""],
            "401 for token [hidden] at https://[hidden]@tracker.example.com",
        ),
        (
            "token EXAMPLE-TOKEN refused",
            vec!["example-token"],
            "token [hidden] refused",
        ),
        (
            "GET /?key=p%40ss%2fw0rd 401",
            vec!["p@ss/w0rd"],
            "GET /?key=[hidden] 401",
        ),
        (
            "GET /?q=an+example+secret 401",
            vec!["an example secret"],
            "GET /?q=[hidden] 401",
        ),
        (
            r#"body {"password":"p\"q\\r\/s"} refused"#,
            vec!["p\"q\\r/s"],
            r#"body {"password":"[hidden]"} refused"#,
        ),
        (
            r#"body {"password":"pässwörd"} refused"#,
            vec!["pässwörd"],
            r#"body {"password":"[hidden]"} refused"#,
        ),
        (
            "Basic dXNlcjpwQHNzL3cwcmQ= refused",
            vec!["p@ss/w0rd"],
            "Basic dXNlcjp[hidden]Q= refused",
        ),
        (
            "auth abcdef refused",
            vec!["abcd", "cdef"],
            "auth [hidden] refused",
        ),
    ] {
        assert_eq!(
            Reason::reported(text, &secrets).as_str(),
            expected,
            "{text:?}"
        );
    }
}

#[test]
fn a_reported_reason_never_shows_a_long_secret_value() {
    let secret = "s".repeat(64 * 1024);

    let reason = Reason::reported(&format!("refused {secret} now"), &[&secret]);

    assert!(!reason.as_str().contains(&secret));
}

#[test]
fn a_fixed_sentence_is_shown_as_written() {
    assert_eq!(
        Reason::fixed("The last sync failed.").as_str(),
        "The last sync failed."
    );
}
