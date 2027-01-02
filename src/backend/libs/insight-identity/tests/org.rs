mod common;

use authenticator_sdk::Bearer;
use axum::http::StatusCode;
use insight_identity::IdentityError;
use serde_json::json;

use common::{R, calls, fixed, person, stub};

fn bearer() -> Bearer {
    Bearer::synthetic("Bearer synthetic-token")
}

#[tokio::test]
async fn the_direct_reports_come_from_one_org_chart_read_of_depth_one() -> R {
    let (client, seen) = stub(fixed(
        StatusCode::OK,
        json!({
            "root": {
                "person_id": person(1),
                "subordinates": [
                    { "person_id": person(7), "subordinates": [] },
                    { "person_id": person(8), "subordinates": [] }
                ]
            }
        }),
    ))
    .await;

    let reports = client.direct_reports(&bearer(), person(1)).await?;

    assert_eq!(reports, vec![person(7), person(8)]);
    let seen = calls(&seen);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].path, format!("/v1/subchart/{}", person(1)));
    assert_eq!(seen[0].param("depth"), Some("1"));
    Ok(())
}

#[tokio::test]
async fn a_root_without_subordinates_has_no_reports() -> R {
    let (client, _) = stub(fixed(
        StatusCode::OK,
        json!({ "root": { "person_id": person(1) } }),
    ))
    .await;

    assert!(
        client
            .direct_reports(&bearer(), person(1))
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn a_refused_org_chart_read_is_returned() {
    let (client, _) = stub(fixed(StatusCode::SERVICE_UNAVAILABLE, json!({}))).await;

    let result = client.direct_reports(&bearer(), person(1)).await;

    assert!(
        matches!(result, Err(IdentityError::Refused(503))),
        "{result:?}"
    );
}
