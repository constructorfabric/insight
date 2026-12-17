use std::borrow::Cow;

const REASON_MAX_CHARS: usize = 1000;
const CHECK_FAILED: &str = "The connection check failed.";

#[derive(Debug)]
pub(crate) struct Reason(Cow<'static, str>);

impl Reason {
    pub(crate) const fn fixed(sentence: &'static str) -> Self {
        Self(Cow::Borrowed(sentence))
    }

    pub(crate) fn reported(text: &str) -> Self {
        let text = text.trim();
        if text.is_empty() {
            return Self::fixed(CHECK_FAILED);
        }
        Self(Cow::Owned(text.chars().take(REASON_MAX_CHARS).collect()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}
