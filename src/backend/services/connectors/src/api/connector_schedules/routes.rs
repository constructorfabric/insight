use axum::Router;
use axum::http::StatusCode;
use toolkit::api::{
    OpenApiRegistry, OperationBuilder, ParamSpec, ResponseHeaderSpec, ResponseHeaderType,
};

use crate::domain::connector_schedules::{
    dto::{ScheduleRequest, ScheduleResponse, SuspensionRequest},
    resources::Resources,
};

const PATH: &str = "/v1/connectors/{connector}/{source_id}/schedule";

pub(super) fn register(mut router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    router = OperationBuilder::get(PATH)
        .operation_id("connectors_api.schedules.get")
        .summary("Requested and live schedules of a connector instance (admin)")
        .authenticated()
        .no_license_required()
        .path_param("connector", "Connector name")
        .path_param("source_id", "Connector instance source id")
        .json_response_with_schema::<ScheduleResponse>(openapi, StatusCode::OK, "Schedule state; stored requests remain readable after instance removal with live observations")
        .response_header(etag())
        .standard_errors(openapi)
        .error_503(openapi)
        .handler(super::get)
        .register(router, openapi);

    router = OperationBuilder::put(PATH)
        .operation_id("connectors_api.schedules.put")
        .summary("Request connector schedules (admin)")
        .authenticated()
        .no_license_required()
        .path_param("connector", "Connector name")
        .path_param("source_id", "Connector instance source id")
        .param(
            ParamSpec::header("If-Match")
                .required(true)
                .description("Single quoted decimal revision, e.g. \"0\""),
        )
        .json_request::<ScheduleRequest>(openapi, "One to ten five-field UTC cron expressions")
        .json_response_with_schema::<ScheduleResponse>(openapi, StatusCode::OK, "Saved schedule state, including Paused; an unknown patch stays saved unless rollback is fenced by resourceVersion; unreadable confirmation returns null status and read_error; a readable different job remains pending")
        .response_header(etag())
        .standard_errors(openapi)
        .error_409(openapi)
        .error_503(openapi)
        .problem_response(
            openapi,
            StatusCode::PRECONDITION_FAILED,
            "Stale schedule revision; context.revision and ETag give the current revision",
        )
        .response_header(etag())
        .problem_response(
            openapi,
            StatusCode::PRECONDITION_REQUIRED,
            "If-Match required",
        )
        .problem_response(
            openapi,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Content-Type application/json required",
        )
        .handler(super::put)
        .register(router, openapi);

    router = register_resources(router, openapi);

    router = OperationBuilder::delete(PATH)
        .operation_id("connectors_api.schedules.delete")
        .summary("Clear requested connector schedules (admin)")
        .authenticated()
        .no_license_required()
        .path_param("connector", "Connector name")
        .path_param("source_id", "Connector instance source id")
        .param(
            ParamSpec::header("If-Match")
                .required(true)
                .description("Single quoted decimal revision, e.g. \"0\""),
        )
        .json_response_with_schema::<ScheduleResponse>(openapi, StatusCode::OK, "Schedule state after clearing, including Paused or Unavailable for an unconfirmed patch; unknown outcomes require a resourceVersion fence before rollback; Reset without a recorded deployment schedule returns 409; stored requests can also be cleared after instance removal")
        .response_header(etag())
        .standard_errors(openapi)
        .error_409(openapi)
        .error_503(openapi)
        .problem_response(
            openapi,
            StatusCode::PRECONDITION_FAILED,
            "Stale schedule revision; context.revision and ETag give the current revision",
        )
        .response_header(etag())
        .problem_response(
            openapi,
            StatusCode::PRECONDITION_REQUIRED,
            "If-Match required",
        )
        .handler(super::delete)
        .register(router, openapi);

    register_suspension(router, openapi)
}

fn register_suspension(router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    OperationBuilder::put("/v1/connectors/{connector}/{source_id}/schedule/suspension")
        .operation_id("connectors_api.schedules.put_suspension")
        .summary("Pause or resume scheduled syncs for a connector instance (admin)")
        .authenticated()
        .no_license_required()
        .path_param("connector", "Connector name")
        .path_param("source_id", "Connector instance source id")
        .param(
            ParamSpec::header("If-Match")
                .required(true)
                .description("ETag of the manual pause from suspension.etag"),
        )
        .json_request::<SuspensionRequest>(openapi, "Desired suspension state")
        .json_response_with_schema::<ScheduleResponse>(
            openapi,
            StatusCode::OK,
            "Schedule state after confirming the live suspension",
        )
        .response_header(etag())
        .json_response_with_schema::<ScheduleResponse>(
            openapi,
            StatusCode::ACCEPTED,
            "Manual pause saved. The live suspension awaits confirmation.",
        )
        .response_header(etag())
        .standard_errors(openapi)
        .problem_response(
            openapi,
            StatusCode::CONFLICT,
            "The instance has no sync job yet, or a resume finds no pause that an admin started",
        )
        .error_503(openapi)
        .problem_response(
            openapi,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Content-Type application/json required",
        )
        .problem_response(
            openapi,
            StatusCode::PRECONDITION_FAILED,
            "Stale suspension ETag",
        )
        .problem_response(
            openapi,
            StatusCode::PRECONDITION_REQUIRED,
            "If-Match required",
        )
        .handler(super::put_suspension)
        .register(router, openapi)
}

fn register_resources(router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    OperationBuilder::patch(PATH)
        .operation_id("connectors_api.schedules.patch_resources")
        .summary("Update the resource overrides of a connector instance (admin)")
        .authenticated()
        .no_license_required()
        .path_param("connector", "Connector name")
        .path_param("source_id", "Connector instance source id")
        .param(ParamSpec::header("If-Match").required(true).description("Single quoted decimal revision"))
        .json_request::<Resources>(openapi, "Merge patch of resource overrides in millicores and bytes. Omit a field to retain its value. Send null to inherit its default.")
        .json_response_with_schema::<ScheduleResponse>(openapi, StatusCode::OK, "Saved settings and live CronWorkflow state")
        .response_header(etag())
        .standard_errors(openapi)
        .error_409(openapi)
        .error_503(openapi)
        .problem_response(openapi, StatusCode::PRECONDITION_FAILED, "Stale revision")
        .response_header(etag())
        .problem_response(openapi, StatusCode::PRECONDITION_REQUIRED, "If-Match required")
        .problem_response(openapi, StatusCode::UNSUPPORTED_MEDIA_TYPE, "Content-Type application/json required")
        .problem_response(openapi, StatusCode::UNPROCESSABLE_ENTITY, "No node can run the pods of the sync with these resource settings")
        .handler(super::patch)
        .register(router, openapi)
}

fn etag() -> ResponseHeaderSpec {
    ResponseHeaderSpec::new(
        "ETag",
        "Single quoted decimal schedule revision",
        ResponseHeaderType::String,
    )
}
