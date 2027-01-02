/// A failed call to the identity service.
#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("the identity service could not be reached")]
    Transport(#[from] reqwest::Error),
    #[error("the identity service answered {0}")]
    Refused(u16),
    #[error("the identity service answered a listing that may be cut short")]
    Truncated,
    #[error("the identity service answered a body over the size limit")]
    TooLarge,
    #[error("the identity service answered a body that does not parse")]
    Malformed(#[from] serde_json::Error),
}

impl IdentityError {
    /// True when identity refused the caller's token, not when it failed.
    #[must_use]
    pub fn is_about_the_caller(&self) -> bool {
        matches!(self, Self::Refused(401 | 403))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_refused_token_is_about_the_caller() {
        let cases = [
            (IdentityError::Refused(401), true),
            (IdentityError::Refused(403), true),
            (IdentityError::Refused(400), false),
            (IdentityError::Refused(500), false),
            (IdentityError::Refused(502), false),
            (IdentityError::Truncated, false),
            (IdentityError::TooLarge, false),
        ];

        for (error, expected) in cases {
            assert_eq!(error.is_about_the_caller(), expected, "for {error:?}");
        }
    }
}
