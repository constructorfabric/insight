use axum::body::{Body, to_bytes};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use toolkit_canonical_errors::{CanonicalError, resource_error};

use super::{MAX_PROBLEM_BYTES, retry_after_header};

type R = Result<(), Box<dyn std::error::Error>>;

#[resource_error("gts.cf.insight.test.quota.v1~")]
struct TestError;

fn spent(hints: &[Option<u64>]) -> Response {
    let Some((first, rest)) = hints.split_first() else {
        panic!("a resource_exhausted problem names at least one violation");
    };
    let mut builder = TestError::resource_exhausted("The quota is spent.")
        .with_quota_violation("tenant", "the bucket is spent");
    if let Some(seconds) = first {
        builder = builder.with_quota_violation_retry_after_seconds(*seconds);
    }
    for hint in rest {
        builder = builder.with_quota_violation("tenant", "the bucket is spent");
        if let Some(seconds) = hint {
            builder = builder.with_quota_violation_retry_after_seconds(*seconds);
        }
    }
    builder.create().into_response()
}

fn retry_after(response: &Response) -> Option<&str> {
    response
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
}

#[tokio::test]
async fn a_429_problem_carries_its_longest_hint_in_the_header() -> R {
    let cases: &[(&[Option<u64>], Option<&str>)] = &[
        (&[Some(60)], Some("60")),
        (&[Some(30), None, Some(3600)], Some("3600")),
        (&[None], None),
    ];

    for (hints, expected) in cases {
        let before = to_bytes(spent(hints).into_body(), MAX_PROBLEM_BYTES).await?;

        let response = retry_after_header(spent(hints)).await;

        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(retry_after(&response), *expected, "hints: {hints:?}");
        let after = to_bytes(response.into_body(), MAX_PROBLEM_BYTES).await?;
        assert_eq!(after, before, "the body is kept: {hints:?}");
    }
    Ok(())
}

#[tokio::test]
async fn other_responses_pass_unchanged() -> R {
    let unavailable = CanonicalError::service_unavailable()
        .with_detail("down")
        .with_retry_after_seconds(5)
        .create()
        .into_response();
    let mut own_header = spent(&[Some(60)]);
    own_header
        .headers_mut()
        .insert(header::RETRY_AFTER, 7.into());
    let plain = (StatusCode::TOO_MANY_REQUESTS, "slow down").into_response();
    let oversized = (
        StatusCode::TOO_MANY_REQUESTS,
        [(header::CONTENT_TYPE, "application/problem+json")],
        Body::from(vec![b' '; MAX_PROBLEM_BYTES + 1]),
    )
        .into_response();

    assert_eq!(
        retry_after(&retry_after_header(unavailable).await),
        Some("5")
    );
    assert_eq!(
        retry_after(&retry_after_header(own_header).await),
        Some("7")
    );
    assert_eq!(retry_after(&retry_after_header(plain).await), None);
    let oversized = retry_after_header(oversized).await;
    assert_eq!(retry_after(&oversized), None);
    assert_eq!(
        to_bytes(oversized.into_body(), usize::MAX).await?.len(),
        MAX_PROBLEM_BYTES + 1
    );
    Ok(())
}

#[tokio::test]
async fn a_spent_quota_is_a_429_that_names_its_operation() -> R {
    let refusal = super::quota_refusal("report", std::time::Duration::from_secs(60));

    let response = retry_after_header(refusal.into_response()).await;

    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(retry_after(&response), Some("60"));
    let body: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), MAX_PROBLEM_BYTES).await?)?;
    assert_eq!(body["context"]["violations"][0]["subject"], "report");
    Ok(())
}
