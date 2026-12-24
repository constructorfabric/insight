use std::collections::HashSet;

use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

use crate::v3::domain::definition::DefinitionId;

pub(crate) const MAX_KEY_BYTES: usize = 256;
pub(crate) const MAX_RECORD_BYTES: usize = 1_048_576;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecordKey(String);

impl RecordKey {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let fits = !raw.is_empty() && raw.len() <= MAX_KEY_BYTES;
        let printable = !raw.chars().any(char::is_control);

        (fits && printable).then(|| Self(raw.to_owned()))
    }

    // INVARIANT: the id depends on the dataset and the key only; the tenant
    // is a column of the row, and every read of an id filters on it.
    pub(crate) fn id_in(&self, dataset: &DefinitionId) -> Uuid {
        let named = format!("{}\n{}", dataset.as_str(), self.0);

        Uuid::new_v5(&Uuid::NAMESPACE_OID, named.as_bytes())
    }
}

#[derive(Debug)]
pub(crate) struct Submitted {
    pub(crate) key: String,
    pub(crate) raw_data: Value,
}

#[derive(Debug)]
pub(crate) struct Batch {
    records: Vec<(RecordKey, Value)>,
}

impl Batch {
    pub(crate) fn parse(submitted: Vec<Submitted>, max_records: usize) -> Result<Self, BatchError> {
        if submitted.is_empty() {
            return Err(BatchError::Empty);
        }
        if submitted.len() > max_records {
            return Err(BatchError::TooMany {
                sent: submitted.len(),
                max: max_records,
            });
        }

        let mut seen = HashSet::with_capacity(submitted.len());
        let mut records = Vec::with_capacity(submitted.len());
        for (index, record) in submitted.into_iter().enumerate() {
            let key = RecordKey::parse(&record.key).ok_or(BatchError::BadKey { index })?;
            if !seen.insert(key.0.clone()) {
                return Err(BatchError::RepeatedKey { index });
            }
            records.push((key, record.raw_data));
        }

        Ok(Self { records })
    }

    pub(crate) fn len(&self) -> usize {
        self.records.len()
    }

    pub(crate) fn into_records(self) -> Vec<(RecordKey, Value)> {
        self.records
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub(crate) enum BatchError {
    #[error("the batch holds no records")]
    Empty,
    #[error("the batch holds {sent} records; the limit is {max}")]
    TooMany { sent: usize, max: usize },
    #[error(
        "record {index}: the key must be 1 to {MAX_KEY_BYTES} bytes with no control characters"
    )]
    BadKey { index: usize },
    #[error("record {index}: the key is already used by an earlier record of this batch")]
    RepeatedKey { index: usize },
    #[error("record {index}: the record is larger than {MAX_RECORD_BYTES} bytes")]
    TooLarge { index: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Landed {
    pub(crate) received: usize,
    pub(crate) stored: usize,
}

#[cfg(test)]
mod tests;
