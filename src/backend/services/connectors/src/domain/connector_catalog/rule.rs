use jsonschema::{PatternOptions, ValidationError, Validator};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Deserialize)]
pub(crate) struct RuleText {
    pub field: String,
    pub message: String,
    pub schema: Value,
}

#[derive(Debug, Clone)]
pub(crate) struct Rule {
    pub field: String,
    pub message: String,
    check: Validator,
}

impl Rule {
    // INVARIANT: the CDK gives the same result for the same config. The generator
    // (`connector_rules.py`) refuses each word and pattern that the two sides can read
    // differently. Both sides read `testdata/form-rules.json`.
    // SAFETY: `offline` refuses each remote or file `$ref`, and the `regex` engine runs in linear time.
    pub(crate) fn compile(text: RuleText) -> Result<Self, ValidationError<'static>> {
        let check = jsonschema::draft7::options()
            .offline()
            .with_pattern_options(PatternOptions::regex())
            .build(&text.schema)?;
        Ok(Self {
            field: text.field,
            message: text.message,
            check,
        })
    }

    pub(crate) fn is_met_by(&self, config: &Value) -> bool {
        self.check.is_valid(config)
    }
}

#[cfg(test)]
mod tests;
