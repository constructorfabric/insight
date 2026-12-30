use crate::grant::{AUTHOR_SCOPE, QUERY_SCOPE};

/// One path the MCP server answers on. A token serves the path its audience names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resource {
    pub path: &'static str,
    /// The scope a challenge on this path asks for.
    pub scope: &'static str,
}

// INVARIANT: the authenticator's `MCP_RESOURCES` names the same paths and scopes.
pub const ANALYTICS: Resource = Resource {
    path: "/mcp",
    scope: QUERY_SCOPE,
};

pub const V3: Resource = Resource {
    path: "/mcp/v3",
    scope: AUTHOR_SCOPE,
};
