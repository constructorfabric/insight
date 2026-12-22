use std::collections::BTreeMap;

use insight_identity::{Person, Profile};

use super::*;

fn person(number: u128) -> PersonId {
    PersonId::new(Uuid::from_u128(number))
}

fn roster_person(display: Option<&str>, username: Option<&str>, email: Option<&str>) -> Person {
    Person {
        person_id: Uuid::from_u128(1),
        display_name: display.map(str::to_owned),
        username: username.map(str::to_owned),
        email: email.map(str::to_owned),
    }
}

#[test]
fn a_person_is_shown_by_the_first_name_that_is_not_blank() {
    let id = Uuid::from_u128(1).to_string();
    let cases = [
        (roster_person(Some("Ada"), Some("ada"), None), "Ada"),
        (roster_person(Some(" "), Some("ada"), None), "ada"),
        (
            roster_person(None, Some(""), Some("ada@example.com")),
            "ada@example.com",
        ),
        (roster_person(None, None, None), id.as_str()),
    ];

    for (named, expected) in cases {
        let case = format!("{named:?}");

        let (shown_as, name) = shown(named);

        assert_eq!(shown_as, person(1), "{case}");
        assert_eq!(name, expected, "{case}");
    }
}

#[test]
fn only_a_filled_value_of_the_asked_field_is_kept() {
    let profile = |id: u128, attributes: &[(&str, &str)]| Profile {
        person_id: Uuid::from_u128(id),
        attributes: attributes
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect::<BTreeMap<_, _>>(),
        supervisor: None,
    };
    let profiles = vec![
        profile(1, &[("job_title", "Engineer")]),
        profile(2, &[("job_title", "  ")]),
        profile(3, &[("department", "Example")]),
    ];

    let values = attribute_values(profiles, "job_title");

    assert_eq!(
        values,
        HashMap::from([(person(1), "Engineer".to_owned())]),
        "blank and absent values stay absent"
    );
}

#[test]
fn a_caller_has_reports_only_when_a_direct_report_is_in_the_roster() {
    let cases: [(&str, Vec<Uuid>, Vec<PersonId>, bool); 4] = [
        ("no direct report", vec![], vec![person(2)], false),
        (
            "a direct report outside the roster",
            vec![person(9).uuid()],
            vec![person(2)],
            false,
        ),
        (
            "one of two direct reports in the roster",
            vec![person(9).uuid(), person(2).uuid()],
            vec![person(2), person(3)],
            true,
        ),
        ("an empty roster", vec![person(2).uuid()], vec![], false),
    ];

    for (case, reports, roster, expected) in cases {
        assert_eq!(has_report_in(&reports, &roster), expected, "{case}");
    }
}

#[test]
fn an_unset_url_is_not_configured() {
    let cases = [("", false), ("http://identity-resolution:8082/", true)];

    for (url, configured) in cases {
        let client =
            IdentityClient::new(url).unwrap_or_else(|error| panic!("the client builds: {error}"));

        assert_eq!(client.is_configured(), configured, "for {url:?}");
    }
}
