use super::{
    Column, DrilldownError, Drilldowns, Ordered, Page, Sort, columns_of, cursor, default_sort,
    page_size, point,
};
use crate::domain::access::PersonId;
use crate::domain::personal::PersonalMetric;
use crate::domain::query::metric_query::{MetricQuery, PersonalRead, RECORD_TIME_COLUMN};
use crate::domain::query::time_window::Window;
use crate::domain::record_link::{RecordLinks, RecordRelation};
use crate::domain::surfaces::CustomError;

const SELECTION: &str = "personal_records";

#[derive(Debug)]
pub(crate) struct Records {
    pub(crate) person: PersonId,
    pub(crate) window: Window,
    pub(crate) search: Option<String>,
    pub(crate) cursor: Option<String>,
    pub(crate) limit: usize,
}

impl Drilldowns<'_> {
    pub(crate) async fn records(
        &self,
        personal_metric: &PersonalMetric,
        asked: &Records,
    ) -> Result<Page, DrilldownError> {
        page_size(asked.limit)?;

        let resume = asked.cursor.as_deref().map(cursor::decode).transpose()?;
        let query: MetricQuery = serde_json::from_value(personal_metric.body.clone())
            .map_err(|error| DrilldownError::Custom(CustomError::Body(error)))?;
        let relation = relation_of(self.links, &query);
        let keys = relation
            .map(RecordRelation::record_keys)
            .unwrap_or_default();
        let reading = self
            .runs
            .reading(&query)
            .await
            .map_err(DrilldownError::Custom)?;
        let compiled = self
            .runs
            .compile_read(&reading, |people, engine, over| {
                query.personal_records(
                    &PersonalRead {
                        settings: &personal_metric.settings,
                        person: asked.person,
                        window: &asked.window,
                        keys: &keys,
                    },
                    people,
                    engine,
                    over,
                )
            })
            .map_err(DrilldownError::Custom)?;
        let columns = columns_of(
            &query.personal_record_kinds(&personal_metric.settings, reading.declaration(), &keys),
            &query.personal_record_labels(&personal_metric.settings, &keys),
            &compiled,
        );

        let sort = newest_first(query.own_order(), &columns);
        let fingerprint = bound_to(personal_metric, asked, &sort, &columns);

        self.ordered(Ordered {
            compiled: &compiled,
            columns,
            sort,
            source: &reading.source(&query),
            window: &asked.window,
            fingerprint,
            resume,
            limit: asked.limit,
            relation,
            narrowing: point::Narrowing::default(),
            search: asked.search.as_deref(),
        })
        .await
    }
}

pub(super) fn relation_of(links: &RecordLinks, query: &MetricQuery) -> Option<RecordRelation> {
    if query.dataset().is_some() {
        return None;
    }

    links.relation_of(query.database(), query.table_name())
}

pub(super) fn bound_to(
    personal_metric: &PersonalMetric,
    asked: &Records,
    sort: &Sort,
    columns: &[Column],
) -> String {
    cursor::fingerprint(&(
        SELECTION,
        &personal_metric.id,
        &personal_metric.body,
        &personal_metric.settings,
        asked.person.to_string(),
        &asked.window,
        sort,
        columns,
        asked.search.as_deref().map(str::to_lowercase),
    ))
}

pub(super) fn newest_first(own: Option<(&str, bool)>, columns: &[Column]) -> Sort {
    if columns
        .iter()
        .any(|column| column.key == RECORD_TIME_COLUMN)
    {
        return Sort {
            key: RECORD_TIME_COLUMN.to_owned(),
            descending: true,
        };
    }

    let own = own.map(|(key, descending)| (key.to_owned(), descending));

    default_sort(own.as_ref(), columns)
}
