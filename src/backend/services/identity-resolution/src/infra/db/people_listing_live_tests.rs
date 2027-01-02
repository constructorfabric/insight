use uuid::Uuid;

use super::people_listing::{ListQuery, Restrict, list_persons};
use super::test_fixture::{SOURCE_TYPE, fixture_or_skip};

#[tokio::test]
async fn a_term_matches_only_at_the_start_of_a_value_or_after_a_space() -> anyhow::Result<()> {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let short = f.person("ada@word.test").await?;
    let dashed = f.person("ada-word@word.test").await?;
    let named = f.identity_only_person("first.mirada@word.test").await?;
    f.project_person(
        named,
        Some("first.mirada@word.test"),
        None,
        Some("Anna-Maria Example"),
        None,
        None,
    )
    .await?;

    for (term, expected) in [
        ("ada@word", vec![short]),
        ("ada-word", vec![dashed]),
        ("ada_word", vec![]),
        ("example", vec![named]),
        ("mirada", vec![]),
        ("maria", vec![]),
        ("-", vec![]),
    ] {
        let terms: Vec<String> = term.split_whitespace().map(str::to_owned).collect();
        let query = ListQuery {
            org_chart_source_type: SOURCE_TYPE,
            terms: &terms,
            person_ids: &[],
            any_of: &[],
            restrict: Restrict { visible_to: None },
            after: None,
            limit: 50,
        };

        let rows = list_persons(&f.db, &f.service_ctx()?, query).await?;

        let found: Vec<Uuid> = rows.iter().map(|row| row.person_id).collect();
        assert_eq!(found, expected, "searching {term:?}");
    }
    Ok(())
}
