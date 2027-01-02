use std::collections::BTreeSet;

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
    utoipa::ToSchema,
)]
pub(crate) enum TokenScope {
    #[serde(rename = "sql:read")]
    SqlRead,
    #[serde(rename = "v3:api")]
    V3Api,
    #[serde(rename = "v3:mcp")]
    V3Mcp,
    #[serde(rename = "v3:data-write")]
    V3DataWrite,
}

const ALL: [TokenScope; 4] = [
    TokenScope::SqlRead,
    TokenScope::V3Api,
    TokenScope::V3Mcp,
    TokenScope::V3DataWrite,
];

impl TokenScope {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::SqlRead => "sql:read",
            Self::V3Api => "v3:api",
            Self::V3Mcp => "v3:mcp",
            Self::V3DataWrite => "v3:data-write",
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        ALL.into_iter().find(|scope| scope.as_str() == raw)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TokenScopes(BTreeSet<TokenScope>);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ScopesRejected {
    #[error("scopes must name at least one scope")]
    Empty,
    #[error("scope {0:?} is not known")]
    Unknown(String),
}

impl TokenScopes {
    pub(crate) fn parse<S: AsRef<str>>(raw: &[S]) -> Result<Self, ScopesRejected> {
        let mut scopes = BTreeSet::new();
        for name in raw {
            let name = name.as_ref();
            let scope =
                TokenScope::parse(name).ok_or_else(|| ScopesRejected::Unknown(name.to_owned()))?;
            scopes.insert(scope);
        }
        if scopes.is_empty() {
            return Err(ScopesRejected::Empty);
        }
        Ok(Self(scopes))
    }

    pub(crate) fn from_column(column: &str) -> Self {
        let scopes = column
            .split_whitespace()
            .filter_map(|name| {
                let scope = TokenScope::parse(name);
                if scope.is_none() {
                    tracing::warn!(
                        scope = name,
                        "Stored API token scope is not known. The scope is ignored."
                    );
                }
                scope
            })
            .collect();
        Self(scopes)
    }

    pub(crate) fn to_column(&self) -> String {
        self.names().collect::<Vec<_>>().join(" ")
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.0.iter().map(|scope| scope.as_str())
    }

    pub(crate) fn holds(&self, scope: TokenScope) -> bool {
        self.0.contains(&scope)
    }
}
