use axum::http::header;
use axum::response::{IntoResponse, Response};
use toolkit_canonical_errors::{CanonicalError, Http, Problem};

use crate::api::ADMIN_ONLY;
use crate::api::error::ConnectorScheduleError;
use crate::domain::connector_schedules::{Error, Failure, Instance, resources_capacity::Refusal};

pub(super) fn admin_only() -> CanonicalError {
    ConnectorScheduleError::permission_denied()
        .with_reason(ADMIN_ONLY)
        .create()
}

pub(super) fn no_tenant() -> CanonicalError {
    ConnectorScheduleError::permission_denied()
        .with_reason("the caller has no tenant")
        .create()
}

#[derive(Debug)]
pub(super) struct ScheduleError {
    problem: Box<Problem>,
    revision: Option<u64>,
}

impl From<CanonicalError> for ScheduleError {
    fn from(error: CanonicalError) -> Self {
        Self {
            problem: Box::new(Problem::from(error)),
            revision: None,
        }
    }
}

impl IntoResponse for ScheduleError {
    fn into_response(self) -> Response {
        let response = self.problem.into_response();
        match self.revision {
            Some(revision) => {
                ([(header::ETAG, format!("\"{revision}\""))], response).into_response()
            }
            None => response,
        }
    }
}

pub(super) fn invalid(field: &str, problem: impl Into<String>) -> CanonicalError {
    ConnectorScheduleError::invalid_argument()
        .with_field_violation(field, problem, "INVALID")
        .create()
}

fn unschedulable(refusal: &Refusal) -> CanonicalError {
    let (stage, reason) = match refusal {
        Refusal::TooLarge(stage) => (stage, "UNSCHEDULABLE"),
        Refusal::NoMachine(stage) => (stage, "NO_MACHINE"),
    };
    ConnectorScheduleError::invalid_argument()
        .with_field_violation(*stage, refusal.to_string(), reason)
        .with_override(Http::status_code(422))
        .create()
}

pub(super) fn unsupported_media_type() -> ScheduleError {
    let canonical = ConnectorScheduleError::invalid_argument()
        .with_field_violation("Content-Type", "application/json is required", "INVALID")
        .with_override(Http::status_code(415))
        .create();
    let mut error = ScheduleError::from(canonical);
    "Content-Type application/json is required".clone_into(&mut error.problem.detail);
    error
}

pub(super) fn domain_error(instance: &Instance, error: Error) -> ScheduleError {
    let error = match error {
        Error::NotFound { .. } => ConnectorScheduleError::not_found(error.to_string())
            .with_resource("connector instance")
            .create(),
        Error::RevisionExhausted => ConnectorScheduleError::failed_precondition()
            .with_precondition_violation("schedule", error.to_string(), "EDIT_UNAVAILABLE")
            .with_override(Http::status_code(409))
            .create(),
        Error::ResetUnavailable | Error::SuspensionUnavailable | Error::ResumeUnavailable => {
            let canonical = ConnectorScheduleError::failed_precondition()
                .with_precondition_violation("schedule", error.to_string(), "EDIT_UNAVAILABLE")
                .with_override(Http::status_code(409))
                .create();
            let mut response = ScheduleError::from(canonical);
            response.problem.detail = error.to_string();
            return response;
        }
        Error::MissingMatch => ConnectorScheduleError::failed_precondition()
            .with_precondition_violation("If-Match", error.to_string(), "REQUIRED")
            .with_override(Http::status_code(428))
            .create(),
        Error::Stale(revision) => {
            let canonical = ConnectorScheduleError::failed_precondition()
                .with_precondition_violation("If-Match", error.to_string(), "STALE")
                .with_override(Http::status_code(412))
                .create();
            let mut problem = Problem::from(canonical);
            problem.context["revision"] = revision.into();
            return ScheduleError {
                problem: Box::new(problem),
                revision: Some(revision),
            };
        }
        Error::SuspensionStale => ConnectorScheduleError::failed_precondition()
            .with_precondition_violation("If-Match", error.to_string(), "STALE")
            .with_override(Http::status_code(412))
            .create(),
        Error::InvalidMatch | Error::InvalidSuspensionMatch => {
            ConnectorScheduleError::invalid_argument()
                .with_field_violation("If-Match", error.to_string(), "INVALID")
                .create()
        }
        Error::Invalid(problem) => invalid(&problem.field, problem.problem),
        Error::UnschedulableResources(refusal) => unschedulable(&refusal),
        Error::NotChanged(Failure::Refused(_)) => {
            return coded(&error.to_string(), "CLUSTER_REFUSED");
        }
        Error::SuspensionUnconfirmed
        | Error::NotChanged(Failure::Other(_))
        | Error::ResourcesNotChanged(_)
        | Error::RestoreFailed(_)
        | Error::ResourceRestoreFailed(_) => CanonicalError::service_unavailable()
            .with_detail(error.to_string())
            .create(),
        Error::Database(error) => unavailable(instance, &error),
        Error::SyncHistory(error) => crate::api::error::quota_refusal("connector schedule", &error)
            .unwrap_or_else(|| unavailable(instance, &error)),
        Error::StoredCrons(error) | Error::StoredResources(error) => unavailable(instance, &error),
        Error::Cluster(error) => unavailable(instance, &error),
        Error::Lock(error) => unavailable(instance, &error),
        Error::LockBusy => {
            return busy("The schedule did not change because Insight is busy. Try again.");
        }
        Error::Task(error) => unavailable(instance, &error),
        Error::ClusterIdentity | Error::WorkflowName => unavailable(instance, &error),
    };
    error.into()
}

pub(super) fn busy(detail: &str) -> ScheduleError {
    coded(detail, "INSTANCE_BUSY")
}

fn coded(detail: &str, reason: &'static str) -> ScheduleError {
    let canonical = CanonicalError::service_unavailable()
        .with_detail(detail)
        .create();
    let mut response = ScheduleError::from(canonical);
    response.problem.context["reason"] = reason.into();
    response
}

pub(super) fn unavailable(instance: &Instance, error: &dyn std::fmt::Display) -> CanonicalError {
    tracing::error!(
        error = %error,
        connector = instance.connector(),
        source_id = instance.source_id(),
        "connector schedule operation failed"
    );
    CanonicalError::service_unavailable()
        .with_detail("The schedule cannot be read or changed now. Try again later.")
        .create()
}

#[cfg(test)]
mod tests {
    use super::*;

    type R = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_failed_operation_is_logged_with_the_sync_job() -> R {
        let instance = Instance::parse("example-tracker", "main")?;
        let output = insight_log_context::test_support::capture_output(|| {
            domain_error(&instance, Error::ClusterIdentity);
        });
        let line: serde_json::Value = serde_json::from_str(output.trim())?;
        assert_eq!(line["fields"]["connector"], "example-tracker", "{line}");
        assert_eq!(line["fields"]["source_id"], "main", "{line}");
        Ok(())
    }

    #[test]
    fn a_resource_refusal_names_the_stage_and_what_the_admin_can_do() -> R {
        let instance = Instance::parse("example-tracker", "main")?;
        for (refusal, reason, advice) in [
            (
                Refusal::TooLarge("airbyte"),
                "UNSCHEDULABLE",
                "Enter smaller values.",
            ),
            (
                Refusal::NoMachine("airbyte"),
                "NO_MACHINE",
                "Ask your operator.",
            ),
        ] {
            let response = domain_error(&instance, Error::UnschedulableResources(refusal));
            let violation = &response.problem.context["field_violations"][0];
            assert_eq!(violation["field"], "airbyte", "{violation}");
            assert_eq!(violation["reason"], reason, "{violation}");
            assert!(
                violation["description"]
                    .as_str()
                    .is_some_and(|text| text.ends_with(advice)),
                "{violation}"
            );
            assert_eq!(response.into_response().status().as_u16(), 422);
        }
        Ok(())
    }

    #[test]
    fn busy_and_missing_reset_target_errors_explain_why_the_schedule_cannot_change() -> R {
        let instance = Instance::parse("example-tracker", "main")?;
        for (error, status, reason) in [
            (Error::LockBusy, 503, "schedule did not change"),
            (Error::LockBusy, 503, "Try again"),
            (
                Error::ResetUnavailable,
                409,
                "default schedule is not known yet",
            ),
        ] {
            let response = domain_error(&instance, error);
            assert!(
                response.problem.detail.contains(reason),
                "{}: {reason}",
                response.problem.detail
            );
            assert_eq!(response.into_response().status().as_u16(), status);
        }
        Ok(())
    }

    #[test]
    fn only_a_refused_schedule_save_has_the_refused_code_and_the_sentence_stays() -> R {
        let instance = Instance::parse("example-tracker", "main")?;
        let sentence =
            "The schedule did not change. Try again. If this repeats, ask your operator.";
        for (failure, code) in [
            (Failure::Refused(String::new()), "CLUSTER_REFUSED".into()),
            (Failure::Other(String::new()), serde_json::Value::Null),
        ] {
            let case = format!("{failure:?}");
            let problem = domain_error(&instance, Error::NotChanged(failure)).problem;
            assert_eq!(problem.context["reason"], code, "{case}");
            assert_eq!(problem.detail, sentence, "{case}");
            assert_eq!(problem.into_response().status().as_u16(), 503, "{case}");
        }
        Ok(())
    }

    #[test]
    fn the_editor_knows_the_sentence_of_each_refusal() -> R {
        let instance = Instance::parse("example-tracker", "main")?;
        let sentences: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../../../tests/fixtures/connector-schedule-refusals.json"
        ))
        .unwrap_or_else(|error| panic!("connector-schedule-refusals.json parses: {error}"));

        for (name, error) in [
            ("busy", Error::LockBusy),
            (
                "not_changed",
                Error::NotChanged(Failure::Other(String::new())),
            ),
            ("not_in_use", Error::RestoreFailed(String::new())),
            ("no_default", Error::ResetUnavailable),
        ] {
            assert_eq!(
                domain_error(&instance, error).problem.detail,
                sentences[name],
                "{name}"
            );
        }
        Ok(())
    }
}
