//! HTTP client for the identity-resolution service.
//!
//! Every call forwards the bearer it is given, so identity answers as that
//! caller.

mod client;
mod error;
mod model;
mod wire;

pub use client::IdentityClient;
pub use error::IdentityError;
pub use model::{Access, Me, Person, Profile, ProfileRelationship};

/// The role identity-resolution grants to tenant administrators.
pub const ADMIN_ROLE_ID: uuid::Uuid =
    uuid::Uuid::from_u128(0xa4d1_1000_0000_4000_8000_0000_0000_0001);

/// The role above [`ADMIN_ROLE_ID`]. Only an owner grants it.
pub const OWNER_ROLE_ID: uuid::Uuid =
    uuid::Uuid::from_u128(0xa4d1_1000_0000_4000_8000_0000_0000_0003);

/// Most people [`IdentityClient::tenant_roster`] reads before it answers
/// [`IdentityError::Truncated`].
pub const MAX_ROSTER: usize = 2_000;

// INVARIANT: the matches are bound into a ClickHouse query, which refuses one
// past `max_query_size` (256 KiB by default, about 6,500 ids).
/// Most ids [`IdentityClient::people_matching`] returns.
pub const MAX_MATCHES: usize = 2_000;
