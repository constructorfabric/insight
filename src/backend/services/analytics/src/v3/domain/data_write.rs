const PERSONAL_TOKEN_SUBJECT: &str = "api_token";
const DATA_WRITE_SCOPE: &str = "v3:data-write";

pub(crate) fn may_write_data<S: AsRef<str>>(
    sub_type: &str,
    scopes: impl IntoIterator<Item = S>,
) -> bool {
    sub_type != PERSONAL_TOKEN_SUBJECT
        || scopes
            .into_iter()
            .any(|held| held.as_ref() == DATA_WRITE_SCOPE)
}

#[cfg(test)]
mod tests;
