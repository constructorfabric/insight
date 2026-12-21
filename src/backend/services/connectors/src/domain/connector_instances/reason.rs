#[derive(Debug)]
pub(crate) struct Reason(&'static str);

impl Reason {
    pub(crate) const fn fixed(sentence: &'static str) -> Self {
        Self(sentence)
    }

    pub(crate) const fn as_str(&self) -> &'static str {
        self.0
    }
}
