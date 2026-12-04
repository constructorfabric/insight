use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;

use crate::ServiceTokenClient;

/// An authenticator-issued token for a call to another Insight service: the
/// caller's forwarded JWT or a service JWT. There is no tokenless bearer.
#[derive(Debug)]
pub struct Bearer(HeaderValue);

impl Bearer {
    /// The `Authorization` header of an inbound request.
    ///
    /// # Errors
    /// `Unauthenticated` when the request carries none.
    pub fn forwarded(headers: &HeaderMap) -> Result<Self, CanonicalError> {
        let Some(value) = headers.get(AUTHORIZATION) else {
            return Err(CanonicalError::unauthenticated()
                .with_reason("no Authorization header to forward")
                .create());
        };

        Ok(Self(sensitive(value.clone())))
    }

    /// A service token for the tenant of `ctx`.
    ///
    /// # Errors
    /// As [`ServiceTokenClient::bearer`], or `Internal` when the token is not
    /// a valid header value.
    pub async fn service(
        client: &ServiceTokenClient,
        ctx: &SecurityContext,
    ) -> Result<Self, CanonicalError> {
        let bearer = client.bearer(ctx).await?;
        let value = HeaderValue::from_str(&bearer).map_err(|_| {
            CanonicalError::internal("service token is not a valid header value").create()
        })?;

        Ok(Self(sensitive(value)))
    }

    /// A fixed token for tests that stand in for an inbound request.
    #[cfg(any(test, feature = "test-util"))]
    #[must_use]
    pub fn synthetic(token: &'static str) -> Self {
        Self(sensitive(HeaderValue::from_static(token)))
    }

    /// The value for the outbound `Authorization` header.
    #[must_use]
    pub fn header_value(&self) -> &HeaderValue {
        &self.0
    }
}

fn sensitive(mut value: HeaderValue) -> HeaderValue {
    value.set_sensitive(true);
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    type R = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_request_without_a_token_is_unauthenticated() {
        let Err(error) = Bearer::forwarded(&HeaderMap::new()) else {
            panic!("a request without Authorization must not yield a bearer");
        };

        assert_eq!(error.status_code(), 401, "{error:?}");
    }

    #[test]
    fn a_forwarded_token_is_sent_unchanged_and_never_printed() -> R {
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer secret-jwt"));

        let bearer = Bearer::forwarded(&headers)?;

        assert_eq!(bearer.header_value(), "Bearer secret-jwt");
        assert!(
            !format!("{bearer:?}").contains("secret-jwt"),
            "Debug must not print the token: {bearer:?}"
        );
        Ok(())
    }

    #[test]
    fn a_synthetic_token_is_never_printed() {
        let bearer = Bearer::synthetic("Bearer synthetic-jwt");

        assert!(
            !format!("{bearer:?}").contains("synthetic-jwt"),
            "Debug must not print the token: {bearer:?}"
        );
    }
}
