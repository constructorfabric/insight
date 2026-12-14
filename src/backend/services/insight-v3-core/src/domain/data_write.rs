const PERSONAL_TOKEN_SUBJECT: &str = "api_token";
const DATA_WRITE_SCOPE: &str = "v3:data-write";

pub(crate) fn may_write_data(sub_type: &str, scope: &str) -> bool {
    sub_type != PERSONAL_TOKEN_SUBJECT
        || scope
            .split_whitespace()
            .any(|held| held == DATA_WRITE_SCOPE)
}

#[cfg(test)]
mod tests;
