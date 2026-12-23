use std::fmt;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use thiserror::Error;

use super::Number;
use super::condition::{Quantifier, Witness};
use super::rule::Notification;

const MAX_MESSAGE_CHARS: usize = 1500;
const MAX_LINE_CHARS: usize = 280;
const MAX_CELL_CHARS: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Message {
    pub(crate) markdown: String,
    pub(crate) html: String,
}

impl Message {
    pub(crate) fn of(notification: &Notification) -> Self {
        let condition = &notification.condition;
        let witness = &notification.witness;

        let heading = line(&format!(
            "Insight alert: {}",
            notification.rule_name.as_str()
        ));
        let metric = notification
            .metric_name
            .as_deref()
            .unwrap_or_else(|| notification.metric.as_str());
        let met = line(&format!("{metric}: {condition}"));
        let counted = match condition.rows {
            Quantifier::One => None,
            Quantifier::Any | Quantifier::All | Quantifier::None | Quantifier::Count { .. } => {
                Some(line(&matched(witness)))
            }
        };
        let read: Vec<&str> = condition
            .columns()
            .into_iter()
            .chain(notification.context_columns.iter().map(String::as_str))
            .collect();
        let rows = (!witness.rows.as_slice().is_empty()).then(|| line(&rows_seen(witness, &read)));
        let checked = line(&format!("Checked {}.", stamp(notification.evaluated_at)));
        let parts = Parts {
            heading,
            met,
            counted,
            rows,
            checked,
        };

        Self {
            markdown: capped(&parts.joined(str::to_owned, |rows| {
                format!("`{}`", rows.replace('`', "'"))
            })),
            // INVARIANT: never cut after escaping, which could split an
            // entity or a tag and have the whole message refused. Each line
            // is already bounded, and Telegram counts the text it shows.
            html: parts.joined(escaped, |rows| format!("<code>{}</code>", escaped(rows))),
        }
    }
}

struct Parts {
    heading: Line,
    met: Line,
    counted: Option<Line>,
    rows: Option<Line>,
    checked: Line,
}

impl Parts {
    fn joined(&self, plain: impl Fn(&str) -> String, rows: impl Fn(&str) -> String) -> String {
        [
            Some(plain(&self.heading.0)),
            Some(plain(&self.met.0)),
            self.counted.as_ref().map(|counted| plain(&counted.0)),
            self.rows.as_ref().map(|seen| rows(&seen.0)),
            Some(plain(&self.checked.0)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
    }
}

fn capped(text: &str) -> String {
    text.chars().take(MAX_MESSAGE_CHARS).collect()
}

/// Text as Telegram's HTML reads it literally.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn matched(witness: &Witness) -> String {
    let rows = if witness.answered == 1 {
        "row matches"
    } else {
        "rows match"
    };

    format!("{} of {} {rows}", witness.matched, witness.answered)
}

#[derive(Debug)]
struct Line(String);

fn line(text: &str) -> Line {
    Line(cut(&single_line(text), MAX_LINE_CHARS))
}

fn single_line(text: &str) -> String {
    text.chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

fn cut(text: &str, chars: usize) -> String {
    if text.chars().count() <= chars {
        return text.to_owned();
    }

    let mut kept: String = text.chars().take(chars.saturating_sub(1)).collect();
    kept.push('…');
    kept
}

fn rows_seen(witness: &Witness, read: &[&str]) -> String {
    let rows: Vec<String> = witness
        .rows
        .as_slice()
        .iter()
        .map(|row| {
            let mut groups = Vec::new();
            let mut values = Vec::new();
            for (column, cell) in witness.columns.iter().zip(row) {
                if read.contains(&column.as_str()) {
                    values.push(format!("{column} {}", cell_text(cell)));
                } else {
                    groups.push(cell_text(cell));
                }
            }

            if groups.is_empty() {
                values.join(", ")
            } else {
                format!("{}: {}", groups.join(" "), values.join(", "))
            }
        })
        .collect();

    rows.join(" · ")
}

fn cell_text(cell: &serde_json::Value) -> String {
    let text = match cell {
        serde_json::Value::Null => "empty".to_owned(),
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Number(_) => {
            Number::parse(cell).map_or_else(|| cell.to_string(), Number::readable)
        }
        serde_json::Value::Bool(_) | serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
            cell.to_string()
        }
    };

    cut(&single_line(&text), MAX_CELL_CHARS)
}

fn stamp(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%d %H:%M UTC").to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Receipt(pub(crate) String);

#[derive(Debug, Error)]
pub(crate) enum SendError {
    #[error("the provider rejected the message: {0}")]
    Rejected(String),
    #[error("the provider did not confirm the message: {0}")]
    Unconfirmed(String),
}

impl SendError {
    pub(crate) fn is_retryable(&self) -> bool {
        match self {
            Self::Rejected(_) => false,
            Self::Unconfirmed(_) => true,
        }
    }

    pub(crate) fn summary(&self) -> String {
        self.to_string()
    }
}

#[async_trait]
pub(crate) trait Provider: Send + Sync + fmt::Debug {
    async fn send(&self, message: &Message) -> Result<Receipt, SendError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Attempted {
    Sent(Receipt),
    Retry(String),
    Failed(String),
}

pub(crate) fn attempted(
    result: Result<Receipt, SendError>,
    attempt: u32,
    max_attempts: u32,
) -> Attempted {
    match result {
        Ok(receipt) => Attempted::Sent(receipt),
        Err(error) if error.is_retryable() && attempt < max_attempts => {
            Attempted::Retry(error.summary())
        }
        Err(error) => Attempted::Failed(error.summary()),
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone as _;
    use uuid::Uuid;

    use serde_json::{Value, json};

    use super::*;
    use crate::v3::domain::alerts::condition::{Condition, WitnessRows};
    use crate::v3::domain::alerts::rule::{AlertName, NotificationStatus};
    use crate::v3::domain::definition::DefinitionId;
    use crate::v3::domain::query::metric_query::ColumnKind;

    fn notification(condition: &Value, witness: Witness) -> Notification {
        let columns = [
            ("total".to_owned(), ColumnKind::Number),
            ("open".to_owned(), ColumnKind::Number),
            ("team".to_owned(), ColumnKind::Text),
        ];

        Notification {
            id: Uuid::nil(),
            rule_id: Uuid::nil(),
            rule_revision: 3,
            rule_name: AlertName::parse("Too many open PRs")
                .unwrap_or_else(|error| panic!("{error}")),
            metric: DefinitionId::parse("prs-open").unwrap_or_else(|error| panic!("{error}")),
            metric_name: None,
            condition: Condition::parse(condition, &columns)
                .unwrap_or_else(|error| panic!("{error}")),
            context_columns: Vec::new(),
            witness,
            evaluated_at: Utc
                .with_ymd_and_hms(2026, 9, 29, 8, 15, 0)
                .single()
                .unwrap_or_default(),
            destination: "ops".to_owned(),
            status: NotificationStatus::Pending,
            attempts: 0,
            last_error: None,
            provider_receipt: None,
            created_at: Utc::now(),
        }
    }

    fn witness(matched: u64, answered: u64, columns: &[&str], rows: Vec<Vec<Value>>) -> Witness {
        Witness {
            matched,
            answered,
            columns: columns.iter().map(|&column| column.to_owned()).collect(),
            rows: WitnessRows::new(columns.len(), rows)
                .unwrap_or_else(|| panic!("a test witness fits its columns")),
        }
    }

    #[test]
    fn a_one_row_message_carries_the_rule_the_condition_the_value_and_the_time() {
        let message = Message::of(&notification(
            &json!({ "rows": "one", "where": { "column": "total", "op": ">", "value": 50 } }),
            witness(1, 1, &["total"], vec![vec![json!(63)]]),
        ));

        assert_eq!(
            message.markdown,
            "Insight alert: Too many open PRs\nprs-open: total above 50\n`total 63`\nChecked 2026-09-29 08:15 UTC."
        );
    }

    #[test]
    fn the_metric_is_named_by_its_label_and_by_its_id_without_one() {
        let cases = [
            (
                Some("Open pull requests"),
                "Open pull requests: total above 50",
            ),
            (None, "prs-open: total above 50"),
        ];

        for (metric_name, expected) in cases {
            let mut owed = notification(
                &json!({ "rows": "one", "where": { "column": "total", "op": ">", "value": 50 } }),
                witness(1, 1, &["total"], vec![vec![json!(63)]]),
            );
            owed.metric_name = metric_name.map(str::to_owned);

            let message = Message::of(&owed);

            assert_eq!(
                message.markdown.lines().nth(1).unwrap_or_default(),
                expected,
                "should name the metric for: {metric_name:?}"
            );
        }
    }

    #[test]
    fn a_context_column_is_written_as_a_read_column_after_the_condition_s() {
        let mut owed = notification(
            &json!({ "rows": "any", "where": { "column": "open", "op": ">", "value": 10 } }),
            witness(
                1,
                3,
                &["team", "open", "owner", "task_id"],
                vec![vec![
                    json!("api"),
                    json!(12),
                    json!("Jane Doe"),
                    json!(4711),
                ]],
            ),
        );
        owed.context_columns = vec!["owner".to_owned(), "task_id".to_owned()];

        let message = Message::of(&owed);

        assert_eq!(
            message.markdown.lines().nth(3).unwrap_or_default(),
            "`api: open 12, owner Jane Doe, task_id 4711`"
        );
    }

    #[test]
    fn a_many_row_message_counts_the_matches_and_shows_each_by_its_group() {
        let message = Message::of(&notification(
            &json!({ "rows": "any", "where": { "all": [
                { "column": "open", "op": ">", "value": 10 },
                { "column": "team", "op": "!=", "value": "data" },
            ] } }),
            witness(
                2,
                12,
                &["repo", "open", "team"],
                vec![
                    vec![json!("api"), json!(12), json!("core")],
                    vec![json!("web"), json!(15.25), Value::Null],
                ],
            ),
        ));

        assert_eq!(
            message.markdown,
            "Insight alert: Too many open PRs\nprs-open: any row: open above 10 and team is not data\n2 of 12 rows match\n`api: open 12, team core · web: open 15.25, team empty`\nChecked 2026-09-29 08:15 UTC."
        );
    }

    #[test]
    fn a_breach_with_no_matching_rows_shows_the_count_and_no_row_line() {
        let message = Message::of(&notification(
            &json!({ "rows": "none", "where": { "column": "open", "op": ">", "value": 10 } }),
            witness(0, 4, &["open"], Vec::new()),
        ));

        assert_eq!(
            message.markdown,
            "Insight alert: Too many open PRs\nprs-open: no row: open above 10\n0 of 4 rows match\nChecked 2026-09-29 08:15 UTC."
        );
    }

    #[test]
    fn one_answered_row_is_counted_in_the_singular() {
        let message = Message::of(&notification(
            &json!({ "rows": "any", "where": { "column": "open", "op": ">", "value": 10 } }),
            witness(1, 1, &["open"], vec![vec![json!(12)]]),
        ));

        assert!(
            message.markdown.contains("\n1 of 1 row matches\n"),
            "{}",
            message.markdown
        );
    }

    #[test]
    fn a_long_message_keeps_its_check_time_and_cuts_each_line() {
        let long = "x".repeat(400);
        let rows = (0..5)
            .map(|_| vec![json!(long.clone()), json!(11)])
            .collect();
        let message = Message::of(&notification(
            &json!({ "rows": "any", "where": { "column": "open", "op": ">", "value": 10 } }),
            witness(5, 5, &["team", "open"], rows),
        ));

        assert!(
            message.markdown.ends_with("Checked 2026-09-29 08:15 UTC."),
            "{}",
            message.markdown
        );
        assert!(message.markdown.chars().count() <= MAX_MESSAGE_CHARS);
        assert!(
            message
                .markdown
                .lines()
                .all(|line| line.trim_matches('`').chars().count() <= MAX_LINE_CHARS),
            "{}",
            message.markdown
        );
    }

    #[test]
    fn warehouse_text_stays_on_its_line_and_reaches_markdown_inside_a_code_span() {
        let message = Message::of(&notification(
            &json!({ "rows": "any", "where": { "column": "open", "op": ">", "value": 10 } }),
            witness(
                1,
                1,
                &["team", "open"],
                vec![vec![
                    json!("@**all**\nInsight alert: [x](http://example.com) `y`"),
                    json!(12),
                ]],
            ),
        ));

        assert_eq!(message.markdown.lines().count(), 5, "{}", message.markdown);
        let rows_line = message.markdown.lines().nth(3).unwrap_or_default();
        assert!(
            rows_line.starts_with('`') && rows_line.ends_with('`'),
            "the rows line is one code span: {rows_line}"
        );
        assert_eq!(rows_line.matches('`').count(), 2, "{rows_line}");

        let html_rows = message.html.lines().nth(3).unwrap_or_default();
        assert!(
            html_rows.starts_with("<code>") && html_rows.ends_with("</code>"),
            "the rows line is one code element: {html_rows}"
        );
        assert_eq!(
            html_rows.matches('<').count(),
            2,
            "markup in the cell is escaped: {html_rows}"
        );
    }

    #[test]
    fn a_number_is_written_as_a_person_reads_it() {
        let cases = [
            (Number::Int(63), "63"),
            (Number::Int(-9_007_199_254_740_993), "-9007199254740993"),
            (Number::Float(0.1 + 0.2), "0.3"),
            (Number::Float(83.912_345_6), "83.9123"),
            (Number::Float(2.5), "2.5"),
            (Number::Float(1_234_567.8), "1234568"),
            (Number::Float(0.000_012_345_67), "0.0000123457"),
            (Number::Float(-0.0), "0"),
            (Number::Float(0.0), "0"),
        ];

        for (number, expected) in cases {
            assert_eq!(number.readable(), expected, "should write: {number:?}");
        }
    }

    #[test]
    fn an_unconfirmed_send_is_retried_until_the_last_attempt_and_a_rejection_never() {
        let cases = [
            (
                "accepted",
                Ok(Receipt("m1".into())),
                1,
                Attempted::Sent(Receipt("m1".into())),
            ),
            (
                "unconfirmed early",
                Err(SendError::Unconfirmed("timed out".into())),
                1,
                Attempted::Retry("the provider did not confirm the message: timed out".into()),
            ),
            (
                "unconfirmed on the last attempt",
                Err(SendError::Unconfirmed("timed out".into())),
                5,
                Attempted::Failed("the provider did not confirm the message: timed out".into()),
            ),
            (
                "rejected early",
                Err(SendError::Rejected("401".into())),
                1,
                Attempted::Failed("the provider rejected the message: 401".into()),
            ),
        ];

        for (case, result, attempt, expected) in cases {
            assert_eq!(
                attempted(result, attempt, 5),
                expected,
                "should decide: {case}"
            );
        }
    }
}

#[async_trait]
pub(crate) trait Deliveries: Send + Sync + fmt::Debug {
    async fn enqueue(
        &self,
        tenant: crate::v3::domain::access::TenantId,
        notification_id: uuid::Uuid,
    ) -> Result<(), super::schedule::ScheduleError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct DeliveryJob {
    pub(crate) tenant: crate::v3::domain::access::TenantId,
    pub(crate) notification_id: uuid::Uuid,
}

#[derive(Debug)]
pub(crate) enum Delivered {
    Skipped,
    Attempted(Attempted),
}

#[derive(Debug)]
pub(crate) struct Deliverer<'a> {
    store: &'a dyn super::rule::AlertStore,
    providers: &'a std::collections::BTreeMap<String, std::sync::Arc<dyn Provider>>,
}

impl<'a> Deliverer<'a> {
    pub(crate) fn new(
        store: &'a dyn super::rule::AlertStore,
        providers: &'a std::collections::BTreeMap<String, std::sync::Arc<dyn Provider>>,
    ) -> Self {
        Self { store, providers }
    }

    pub(crate) async fn deliver(
        &self,
        job: DeliveryJob,
        attempt: u32,
        max_attempts: u32,
    ) -> Result<Delivered, super::rule::AlertStoreError> {
        let Some(notification) = self.store.notification(job.notification_id).await? else {
            return Ok(Delivered::Skipped);
        };
        if notification.status != super::rule::NotificationStatus::Pending {
            return Ok(Delivered::Skipped);
        }

        let sent = match self.providers.get(&notification.destination) {
            Some(provider) => provider.send(&Message::of(&notification)).await,
            None => Err(SendError::Rejected(format!(
                "destination `{}` is no longer configured",
                notification.destination
            ))),
        };
        let attempt = attempt.max(notification.attempts.saturating_add(1));
        let outcome = attempted(sent, attempt, max_attempts);

        let recorded = self.store.record_attempt(notification.id, &outcome).await?;
        if recorded.is_none() {
            landed_after_withdrawal(&notification, &outcome);
            return Ok(Delivered::Skipped);
        }

        Ok(Delivered::Attempted(outcome))
    }
}

fn landed_after_withdrawal(notification: &Notification, outcome: &Attempted) {
    let Attempted::Sent(receipt) = outcome else {
        return;
    };

    tracing::warn!(
        notification_id = %notification.id,
        rule_id = %notification.rule_id,
        receipt = receipt.0,
        "a notification was confirmed after it was withdrawn; the row does not carry its receipt"
    );
}
