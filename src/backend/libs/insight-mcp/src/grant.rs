use uuid::Uuid;

/// The scope the SQL explorer tool needs.
pub const QUERY_SCOPE: &str = "mcp:query";
/// The scope the v3 authoring tools need.
pub const AUTHOR_SCOPE: &str = "mcp:author";

const ADMINISTRATOR_ROLE: &str = "admin";

/// API-token scope names that hold an MCP scope under its old name.
const SCOPE_ALIASES: [(&str, &str); 1] = [("v3:mcp", AUTHOR_SCOPE)];

/// Who the subject of a verified MCP token is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubjectType {
    User,
    ApiToken,
}

impl SubjectType {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "user" => Some(Self::User),
            "api_token" => Some(Self::ApiToken),
            _ => None,
        }
    }

    /// The `sub_type` claim value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::ApiToken => "api_token",
        }
    }
}

/// What a verified MCP access token lets its holder do, and in which tenant.
#[derive(Debug, Clone)]
pub struct Grant {
    subject: String,
    subject_type: SubjectType,
    tenant: Uuid,
    scopes: Vec<String>,
    administrator: bool,
}

impl Grant {
    /// `None` for the nil tenant: a token must name a real tenant.
    #[must_use]
    pub fn new(
        subject: String,
        subject_type: SubjectType,
        tenant: Uuid,
        scopes: &str,
        roles: &str,
    ) -> Option<Self> {
        if tenant.is_nil() {
            return None;
        }

        Some(Self {
            subject,
            subject_type,
            tenant,
            scopes: scopes.split_whitespace().map(str::to_owned).collect(),
            administrator: roles
                .split_whitespace()
                .any(|role| role == ADMINISTRATOR_ROLE),
        })
    }

    #[must_use]
    pub fn subject(&self) -> &str {
        &self.subject
    }

    #[must_use]
    pub const fn subject_type(&self) -> SubjectType {
        self.subject_type
    }

    /// The tenant the token names; never nil.
    #[must_use]
    pub const fn tenant(&self) -> Uuid {
        self.tenant
    }

    #[must_use]
    pub const fn is_administrator(&self) -> bool {
        self.administrator
    }

    /// The scopes exactly as the token carries them.
    pub fn scopes(&self) -> impl Iterator<Item = &str> {
        self.scopes.iter().map(String::as_str)
    }

    /// Whether the token holds `scope`, under its name or an old alias.
    #[must_use]
    pub fn holds(&self, scope: &str) -> bool {
        self.scopes().any(|held| {
            held == scope
                || SCOPE_ALIASES
                    .iter()
                    .any(|(alias, named)| held == *alias && *named == scope)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TENANT: Uuid = Uuid::from_u128(0x0192_a1b2_0000_7000_8000_0000_0000_00a1);

    fn grant(scopes: &str, roles: &str) -> Grant {
        let Some(grant) = Grant::new("p".to_owned(), SubjectType::User, TENANT, scopes, roles)
        else {
            panic!("a real tenant makes a grant");
        };
        grant
    }

    #[test]
    fn a_grant_needs_a_real_tenant() {
        assert!(Grant::new("p".to_owned(), SubjectType::User, Uuid::nil(), "", "").is_none());
    }

    #[test]
    fn an_old_api_token_scope_name_holds_the_author_scope() {
        let cases = [
            ("mcp:author", AUTHOR_SCOPE, true),
            ("v3:mcp", AUTHOR_SCOPE, true),
            ("v3:mcp", QUERY_SCOPE, false),
            ("mcp:query", AUTHOR_SCOPE, false),
            ("openid mcp:query", QUERY_SCOPE, true),
            ("", QUERY_SCOPE, false),
        ];

        for (held, asked, expected) in cases {
            assert_eq!(
                grant(held, "").holds(asked),
                expected,
                "{held:?} holds {asked:?}"
            );
        }
    }

    #[test]
    fn only_the_admin_role_makes_an_administrator() {
        let cases = [
            ("admin", true),
            ("user admin", true),
            ("administrator", false),
            ("", false),
        ];

        for (roles, expected) in cases {
            assert_eq!(grant("", roles).is_administrator(), expected, "{roles:?}");
        }
    }
}
