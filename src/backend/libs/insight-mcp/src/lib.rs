//! One MCP server for the Insight services. It checks the access token once,
//! answers on each configured path, and serves the tool sets the token may call.

mod grant;
mod resource;
mod server;
mod verifier;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

pub use grant::{AUTHOR_SCOPE, Grant, QUERY_SCOPE, SubjectType};
pub use resource::{ANALYTICS, Resource, V3};
pub use server::{McpServer, ToolSet, router};
pub use verifier::{TokenVerifier, validate_public_url};
