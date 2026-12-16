use std::borrow::Cow;
use std::fmt::Write;
use std::ops::Range;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};

const HIDDEN: &str = "[hidden]";

#[derive(Debug)]
pub(crate) struct Reason(Cow<'static, str>);

impl Reason {
    pub(crate) const fn fixed(sentence: &'static str) -> Self {
        Self(Cow::Borrowed(sentence))
    }

    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the reader of the connector.check_failed reason is not built yet"
        )
    )]
    pub(crate) fn reported(text: &str, secrets: &[&str]) -> Self {
        let Some(hidden) = hidden_ranges(text, secrets) else {
            return Self(Cow::Borrowed(HIDDEN));
        };
        let mut is_hidden = vec![false; text.len()];
        for range in hidden {
            is_hidden[range].fill(true);
        }
        let mut scrubbed = String::with_capacity(text.len());
        for (at, character) in text.char_indices() {
            if !is_hidden[at] {
                scrubbed.push(character);
            } else if at == 0 || !is_hidden[at - 1] {
                scrubbed.push_str(HIDDEN);
            }
        }
        Self(Cow::Owned(scrubbed))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

fn hidden_ranges(text: &str, secrets: &[&str]) -> Option<Vec<Range<usize>>> {
    let mut ranges = Vec::new();
    for secret in secrets.iter().filter(|secret| !secret.is_empty()) {
        let written = regex::Regex::new(&written_forms(secret)).ok()?;
        ranges.extend(written.find_iter(text).map(|found| found.range()));
        for core in base64_cores(secret) {
            ranges.extend(text.match_indices(&core).map(|(at, _)| at..at + core.len()));
        }
    }
    Some(ranges)
}

fn written_forms(secret: &str) -> String {
    let mut pattern = String::from("(?i)");
    for character in secret.chars() {
        let mut forms = vec![regex::escape(&character.to_string())];
        let mut utf8 = [0; 4];
        forms.push(character.encode_utf8(&mut utf8).bytes().fold(
            String::new(),
            |mut encoded, byte| {
                let _ = write!(encoded, "%{byte:02X}");
                encoded
            },
        ));
        let quoted = serde_json::to_string(&character.to_string()).unwrap_or_default();
        let escaped = quoted
            .get(1..quoted.len().saturating_sub(1))
            .unwrap_or_default();
        forms.push(regex::escape(escaped));
        let mut utf16 = [0; 2];
        forms.push(character.encode_utf16(&mut utf16).iter().fold(
            String::new(),
            |mut escaped, unit| {
                let _ = write!(escaped, r"\\u{unit:04X}");
                escaped
            },
        ));
        match character {
            ' ' => forms.push(r"\+".to_owned()),
            '/' => forms.push(r"\\/".to_owned()),
            _ => {}
        }
        let _ = write!(pattern, "(?:{})", forms.join("|"));
    }
    pattern
}

fn base64_cores(secret: &str) -> Vec<String> {
    const SECRET_ONLY_FROM: [usize; 3] = [0, 2, 3];
    let mut cores = Vec::new();
    for (offset, first) in SECRET_ONLY_FROM.into_iter().enumerate() {
        let mut bytes = vec![0; offset];
        bytes.extend_from_slice(secret.as_bytes());
        let partial_tail = usize::from(bytes.len() % 3 != 0);
        for engine in [STANDARD_NO_PAD, URL_SAFE_NO_PAD] {
            let encoded = engine.encode(&bytes);
            let end = encoded.len().saturating_sub(partial_tail);
            if let Some(core) = encoded.get(first..end).filter(|core| !core.is_empty()) {
                cores.push(core.to_owned());
            }
        }
    }
    cores
}

#[cfg(test)]
mod tests;
