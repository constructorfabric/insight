mod agg;
mod clock;
mod compiler;
mod engine;
mod field;
mod filter;
mod label;
mod money;
pub(crate) mod over;
mod people;
mod runner;
mod scope;
mod top;

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Deserializer, Serialize, de};
use thiserror::Error;

use crate::v3::domain::access::PersonId;
use crate::v3::domain::kinds::dataset::declaration::{
    BUCKET_COLUMN, Declaration, FieldType as DeclaredType,
};
use crate::v3::domain::personal::{PersonalSettings, SettingsError};
use crate::v3::domain::query::time_window::{Grain, MaximumRange, Window};

pub(crate) use agg::Agg;
pub(crate) use compiler::{
    Bound, bound_by, imposed_limit, rows_each_period, series_by_name, series_kept, whole_series,
};

use compiler::ROWS_COLUMN;
pub(crate) use engine::TableEngine;
pub(crate) use field::{FieldType, OrderBy, Unit, is_identifier, ratio_sql};
pub(crate) use filter::FilterBind;
pub(crate) use label::FieldLabel;
pub(crate) use money::{Currency, Money, MoneyConflict, whole_units};
pub(crate) use people::People;
pub(crate) use runner::{MetricRunError, MetricRunner, RunPeriods, RunResult, Warehouse};
pub(crate) use scope::{QueryScope, TENANT_COLUMN, is_closed};

use clock::TimeField;
use field::Field;
use filter::Filter;
use top::Top;

use crate::v3::domain::query::time_window::WindowError;

const FACT_ALIAS: &str = "__f";

pub(crate) const RECORD_COLUMN: &str = "__drilldown_record";

pub(crate) const TWIN_COLUMN: &str = "__drilldown_twin";

pub(crate) const RECORD_TIME_COLUMN: &str = "time";

pub(crate) const RECORD_REF_COLUMN: &str = "ref";

const RECORD_NAME_LABEL: &str = "Ref";

const RECORD_DATE_LABEL: &str = "Date";

const CARRIED_PREFIX: &str = "__drilldown_carried_";

pub(crate) fn carried_column(column: &str) -> String {
    format!("{CARRIED_PREFIX}{column}")
}

pub(crate) fn is_carried(name: &str) -> bool {
    name.starts_with(CARRIED_PREFIX)
}

#[derive(Debug, Default)]
pub(crate) struct RecordKeys {
    pub(crate) carried: Vec<&'static str>,
    pub(crate) named: Option<RecordName>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RecordName {
    pub(crate) column: &'static str,
    pub(crate) as_name: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PersonalRead<'a> {
    pub(crate) settings: &'a PersonalSettings,
    pub(crate) person: PersonId,
    pub(crate) window: &'a Window,
    pub(crate) keys: &'a RecordKeys,
}

#[derive(Debug)]
pub(crate) struct Reference<'a> {
    pub(crate) at: String,
    pub(crate) field: &'a str,
    pub(crate) used: Used<'a>,
}

#[derive(Debug)]
pub(crate) enum Used<'a> {
    Selected(Option<Aggregate>),
    Compared(&'a serde_json::Value),
    Clock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ColumnKind {
    Text,
    Number,
    Date,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Aggregate {
    Arithmetic,
    AnyType,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MetricQuery {
    #[serde(default)]
    dataset: Option<String>,
    #[serde(default)]
    database: Option<String>,
    #[serde(default)]
    table: String,
    #[serde(default)]
    time: Option<Box<TimeField>>,
    #[serde(default)]
    max_range: Option<String>,
    #[serde(deserialize_with = "named_fields")]
    fields: Vec<Field>,
    #[serde(default)]
    group_by: Vec<String>,
    #[serde(default)]
    filters: Vec<Filter>,
    #[serde(default)]
    order_by: Option<OrderBy>,
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    top: Option<Box<Top>>,
    #[serde(default)]
    grain: Option<PinnedGrain>,
    #[serde(default)]
    fill_to: FillTo,
    #[serde(skip)]
    cap: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ranking<'a> {
    pub(crate) column: &'a str,
    pub(crate) by: &'a str,
    pub(crate) other: Option<&'a str>,
}

#[derive(Debug)]
enum GroupKey<'a> {
    Bucket,
    Column(&'a str),
}

impl<'a> GroupKey<'a> {
    fn of(group: &'a str) -> Self {
        if group == BUCKET_COLUMN {
            Self::Bucket
        } else {
            Self::Column(group)
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum FillTo {
    #[default]
    Window,
    Data,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum PinnedGrain {
    Hour,
    Day,
    Week,
    Month,
}

impl From<PinnedGrain> for Grain {
    fn from(pinned: PinnedGrain) -> Self {
        match pinned {
            PinnedGrain::Hour => Self::Hour,
            PinnedGrain::Day => Self::Day,
            PinnedGrain::Week => Self::Week,
            PinnedGrain::Month => Self::Month,
        }
    }
}

// INVARIANT: a refused field names its place and its `as_name`, which a bare serde error leaves out.
fn named_fields<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Field>, D::Error> {
    let written = Vec::<serde_json::Value>::deserialize(deserializer)?;

    written
        .into_iter()
        .enumerate()
        .map(|(index, value)| {
            let at = match value.get("as_name").and_then(serde_json::Value::as_str) {
                Some(name) => format!("fields[{index}] `{name}`"),
                None => format!("fields[{index}]"),
            };
            if value.get("divide").is_some() && value.get("type").is_none() {
                return Err(de::Error::custom(format!(
                    "{at} has no `type`; a `divide` answers a number, so give it \
                     \"type\": \"float\""
                )));
            }

            Field::deserialize(value).map_err(|error| de::Error::custom(format!("{at}: {error}")))
        })
        .collect()
}

impl MetricQuery {
    pub(crate) fn dataset(&self) -> Option<&str> {
        self.dataset.as_deref()
    }

    pub(crate) fn pinned_grain(&self) -> Option<Grain> {
        self.grain.map(Grain::from)
    }

    pub(crate) fn addresses_a_relation(&self) -> bool {
        !self.table.is_empty() || self.database.is_some()
    }

    pub(crate) fn physical_references(&self) -> Vec<(String, &'static str)> {
        let mut reached = Vec::new();

        for (index, field) in self.fields.iter().enumerate() {
            let at = format!("fields[{index}]");
            field.physical_keys(&at, &mut reached);

            for (inner, condition) in field.conditions().iter().enumerate() {
                condition.physical_keys(&format!("{at}.when[{inner}]"), &mut reached);
            }
        }

        for (index, filter) in self.filters.iter().enumerate() {
            filter.physical_keys(&format!("filters[{index}]"), &mut reached);
        }

        if let Some(time) = self.time.as_deref() {
            time.physical_keys("time", &mut reached);
        }

        reached
    }

    pub(crate) fn field_references(&self) -> Vec<Reference<'_>> {
        let mut named = Vec::new();

        for (index, field) in self.fields.iter().enumerate() {
            if let Some(read) = field.reads() {
                named.push(Reference {
                    at: format!("fields[{index}].field"),
                    field: read,
                    used: Used::Selected(field.aggregate()),
                });
            }
            for (inner, condition) in field.conditions().iter().enumerate() {
                if let Some(read) = condition.reads() {
                    named.push(Reference {
                        at: format!("fields[{index}].when[{inner}].field"),
                        field: read,
                        used: Used::Compared(&condition.value),
                    });
                }
            }
        }

        for (index, filter) in self.filters.iter().enumerate() {
            if let Some(read) = filter.reads() {
                named.push(Reference {
                    at: format!("filters[{index}].field"),
                    field: read,
                    used: Used::Compared(&filter.value),
                });
            }
        }

        if let Some(read) = self.time.as_deref().and_then(TimeField::reads) {
            named.push(Reference {
                at: "time.field".to_owned(),
                field: read,
                used: Used::Clock,
            });
        }

        named
    }

    pub(crate) fn ranking(&self) -> Option<Ranking<'_>> {
        let top = self.top.as_deref()?;
        let (column, _) = self.ranked_groups().ok()?;

        Some(Ranking {
            column,
            by: top.by(),
            other: top.folded_label(),
        })
    }

    pub(crate) fn labels(&self) -> BTreeMap<String, FieldLabel> {
        self.fields
            .iter()
            .filter_map(|field| Some((field.as_name.clone(), field.label.clone()?)))
            .collect()
    }

    pub(crate) fn output_names(&self) -> Vec<&str> {
        self.fields
            .iter()
            .map(|field| field.as_name.as_str())
            .collect()
    }

    pub(crate) fn output_references(&self) -> Vec<(String, &str)> {
        let mut named: Vec<(String, &str)> = self
            .group_by
            .iter()
            .enumerate()
            .map(|(index, group)| (format!("group_by[{index}]"), group.as_str()))
            .collect();

        if let Some(order) = self.order_by.as_ref() {
            named.push(("order_by.field".to_owned(), order.field.as_str()));
        }

        named
    }

    pub(crate) fn aggregates(&self, as_name: &str) -> bool {
        let mut aggregated: Vec<bool> = Vec::with_capacity(self.fields.len());
        for (index, field) in self.fields.iter().enumerate() {
            let this = match field.divide.as_deref() {
                Some(names) => names.iter().all(|name| {
                    self.fields[..index]
                        .iter()
                        .rposition(|earlier| &earlier.as_name == name)
                        .and_then(|earlier| aggregated.get(earlier).copied())
                        .unwrap_or(false)
                }),
                None => field.agg.is_some(),
            };
            aggregated.push(this);
        }

        self.fields
            .iter()
            .position(|field| field.as_name == as_name)
            .and_then(|index| aggregated.get(index).copied())
            .unwrap_or(false)
    }

    pub(crate) fn own_clock(&self) -> Option<&str> {
        self.time.as_deref().and_then(TimeField::reads)
    }
    pub(crate) fn database(&self) -> Option<&str> {
        self.split().0
    }

    pub(crate) fn table_name(&self) -> &str {
        self.split().1
    }

    pub(crate) fn table_clock(&self) -> Option<&str> {
        let time = self.time.as_deref()?;

        time.column.as_deref().or(time.json.as_deref())
    }

    fn split(&self) -> (Option<&str>, &str) {
        if self.database.is_some() {
            return (self.database.as_deref(), &self.table);
        }

        match self.table.split_once('.') {
            Some((database, table)) if is_identifier(database) && is_identifier(table) => {
                (Some(database), table)
            }
            _ => (None, &self.table),
        }
    }

    pub(crate) fn groups(&self) -> &[String] {
        &self.group_by
    }

    pub(crate) fn names_a_limit(&self) -> bool {
        self.limit.is_some()
    }

    pub(crate) fn read_up_to(&mut self, rows: u32) {
        self.cap = Some(rows);
    }

    fn column_groups(&self) -> impl Iterator<Item = &str> {
        self.group_by
            .iter()
            .filter_map(|group| match GroupKey::of(group) {
                GroupKey::Bucket => None,
                GroupKey::Column(column) => Some(column),
            })
    }

    pub(crate) fn answers_one_row_per_bucket(&self) -> bool {
        let splits = self.column_groups().next().is_some();
        !splits && !self.names_a_limit() && self.groups_its_rows()
    }

    pub(crate) fn names_a_top(&self) -> bool {
        self.top.is_some()
    }

    pub(crate) fn adds_up(&self, column: &str) -> bool {
        self.fields
            .iter()
            .any(|field| field.as_name == column && field.zero_when_empty())
    }

    pub(crate) fn unit_of(&self, column: &str) -> Option<Unit> {
        self.fields
            .iter()
            .find(|field| field.as_name == column)
            .and_then(|field| field.unit)
    }

    pub(crate) fn orders_by_measure(&self) -> bool {
        self.order_by
            .as_ref()
            .is_some_and(|order| self.measure(&order.field).is_some())
    }

    fn measure(&self, name: &str) -> Option<&Field> {
        self.fields
            .iter()
            .find(|field| field.as_name == name && field.measures())
    }

    pub(crate) fn own_order(&self) -> Option<(&str, bool)> {
        self.order_by
            .as_ref()
            .map(|order| (order.field.as_str(), order.descending()))
    }

    pub(crate) fn column_kinds(
        &self,
        declaration: Option<&Declaration>,
        clocked: bool,
    ) -> Vec<(String, ColumnKind)> {
        let mut kinds = Vec::with_capacity(self.fields.len() + usize::from(clocked));
        if clocked {
            kinds.push((BUCKET_COLUMN.to_owned(), ColumnKind::Date));
        }

        for field in &self.fields {
            kinds.push((field.as_name.clone(), column_kind(field, declaration)));
        }

        kinds
    }

    pub(crate) fn column_shapes(
        &self,
        declaration: Option<&Declaration>,
        clocked: bool,
    ) -> Vec<ColumnShape> {
        self.column_kinds(declaration, clocked)
            .into_iter()
            .map(|(name, kind)| {
                let field = self.fields.iter().find(|field| field.as_name == name);

                ColumnShape {
                    kind,
                    percent: field.is_some_and(|field| field.percent),
                    exact: field.is_some_and(|field| field.exact),
                    unit: field.and_then(|field| field.unit),
                    currency: self.currency_of(&name).cloned(),
                    name,
                }
            })
            .collect()
    }

    pub(crate) fn output<'a>(
        &'a self,
        as_name: &str,
        declaration: Option<&'a Declaration>,
    ) -> Option<Output<'a>> {
        self.fields
            .iter()
            .find(|field| field.as_name == as_name)
            .map(|field| Output { field, declaration })
    }

    pub(crate) fn column_names(&self, clocked: bool) -> Vec<String> {
        let mut names = Vec::with_capacity(self.fields.len() + usize::from(clocked));
        if clocked {
            names.push(BUCKET_COLUMN.to_owned());
        }
        names.extend(self.fields.iter().map(|field| field.as_name.clone()));
        names
    }

    fn maximum(&self) -> Result<Option<MaximumRange>, MetricQueryError> {
        Ok(self
            .max_range
            .as_deref()
            .map(MaximumRange::parse)
            .transpose()?)
    }

    pub(crate) fn check_window(&self) -> Result<(), MetricQueryError> {
        if self.dataset.is_none() {
            self.has_clock()?;
        }
        self.maximum()?;

        Ok(())
    }

    pub(crate) fn has_clock(&self) -> Result<bool, MetricQueryError> {
        Ok(self
            .time
            .as_deref()
            .map(TimeField::source)
            .transpose()?
            .is_some())
    }
}

fn column_kind(field: &Field, declaration: Option<&Declaration>) -> ColumnKind {
    let counted = matches!(field.agg, Some(Agg::Count | Agg::CountDistinct))
        || field.agg.is_some_and(Agg::arithmetic)
        || field.divide.is_some();
    if counted {
        return ColumnKind::Number;
    }

    read_kind(field, declaration)
}

fn read_kind(field: &Field, declaration: Option<&Declaration>) -> ColumnKind {
    let declared = declaration
        .zip(field.reads())
        .and_then(|(declaration, named)| declaration.field(named))
        .map(|declared| declared.r#type);
    match declared {
        Some(DeclaredType::Int | DeclaredType::Float) => ColumnKind::Number,
        Some(DeclaredType::Datetime) => ColumnKind::Date,
        Some(DeclaredType::String | DeclaredType::Bool) => ColumnKind::Text,
        None => match field.r#type {
            FieldType::Int | FieldType::Float => ColumnKind::Number,
            FieldType::String => ColumnKind::Text,
        },
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ColumnShape {
    pub(crate) name: String,
    kind: ColumnKind,
    percent: bool,
    exact: bool,
    unit: Option<Unit>,
    currency: Option<Currency>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Output<'a> {
    field: &'a Field,
    declaration: Option<&'a Declaration>,
}

impl Output<'_> {
    pub(crate) fn carries_a_person(self) -> bool {
        match self.declaration {
            Some(declaration) => self
                .field
                .reads()
                .and_then(|named| declaration.field(named))
                .is_some_and(|declared| declared.person.is_some()),
            None => self.field.person.is_some(),
        }
    }

    pub(crate) fn kind(self) -> ColumnKind {
        column_kind(self.field, self.declaration)
    }

    pub(crate) fn agg(self) -> Option<Agg> {
        self.field.agg
    }

    pub(crate) fn divides(self) -> bool {
        self.field.divide.is_some()
    }

    pub(crate) fn percent(self) -> bool {
        self.field.percent
    }

    pub(crate) fn unit(self) -> Option<Unit> {
        self.field.unit
    }
}

#[derive(Debug)]
pub(crate) struct UndatedQuery {
    sql: String,
    binds: Vec<FilterBind>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RowIdentity {
    Unkeyed,
    Record,
    Numbered { carried: Vec<String> },
}

impl RowIdentity {
    pub(crate) fn columns(&self) -> Vec<&str> {
        match self {
            Self::Unkeyed => Vec::new(),
            Self::Record => vec![RECORD_COLUMN],
            Self::Numbered { carried } => carried
                .iter()
                .map(String::as_str)
                .chain([TWIN_COLUMN])
                .collect(),
        }
    }
}

#[derive(Debug)]
pub(crate) struct CompiledQuery {
    sql: String,
    binds: Vec<FilterBind>,
    column_types: HashMap<String, FieldType>,
    percents: Vec<String>,
    exacts: Vec<String>,
    units: BTreeMap<String, Unit>,
    currencies: BTreeMap<String, Currency>,
    days: Vec<String>,
    identity: RowIdentity,
    unfilled: bool,
    grain: Option<Grain>,
}

impl CompiledQuery {
    #[expect(
        clippy::too_many_arguments,
        reason = "a composite hands over each part of the compiled answer it folds"
    )]
    pub(crate) fn composed(
        sql: String,
        binds: Vec<FilterBind>,
        column_types: HashMap<String, FieldType>,
        percents: Vec<String>,
        exacts: Vec<String>,
        units: BTreeMap<String, Unit>,
        currencies: BTreeMap<String, Currency>,
        unfilled: bool,
    ) -> Self {
        Self {
            sql,
            binds,
            column_types,
            percents,
            exacts,
            units,
            currencies,
            days: Vec::new(),
            identity: RowIdentity::Unkeyed,
            unfilled,
            grain: None,
        }
    }

    pub(crate) fn united(first: Self, rest: Vec<Self>, shown: &[&str], carried: &[&str]) -> Self {
        if rest.is_empty() {
            return first;
        }

        let carried: Vec<String> = carried.iter().map(|key| carried_column(key)).collect();
        let projection = shown
            .iter()
            .map(|name| format!("toString(`{name}`) AS `{name}`"))
            .chain(carried.iter().map(|name| format!("`{name}`")))
            .collect::<Vec<_>>()
            .join(", ");

        let select = |sql: &str| format!("SELECT {projection} FROM ({sql})");

        let mut selects = vec![select(&first.sql)];
        let mut binds = first.binds;
        for part in rest {
            selects.push(select(&part.sql));
            binds.extend(part.binds);
        }

        Self {
            sql: selects.join(" UNION ALL "),
            binds,
            identity: RowIdentity::Numbered { carried },
            ..first
        }
    }

    pub(crate) fn shapes(&self, kinds: &[(String, ColumnKind)]) -> Vec<ColumnShape> {
        kinds
            .iter()
            .map(|(name, kind)| ColumnShape {
                name: name.clone(),
                kind: *kind,
                percent: self.percents.contains(name),
                exact: self.exacts.contains(name),
                unit: self.units.get(name).copied(),
                currency: self.currencies.get(name).cloned(),
            })
            .collect()
    }

    pub(crate) fn pinned(self, grain: Option<Grain>) -> Self {
        Self { grain, ..self }
    }

    pub(crate) fn grain(&self) -> Option<Grain> {
        self.grain
    }

    pub(crate) fn sql(&self) -> &str {
        &self.sql
    }

    pub(crate) fn binds(&self) -> &[FilterBind] {
        &self.binds
    }

    pub(crate) fn percents(&self) -> &[String] {
        &self.percents
    }

    pub(crate) fn exacts(&self) -> &[String] {
        &self.exacts
    }

    pub(crate) fn unit_of(&self, column: &str) -> Option<Unit> {
        self.units.get(column).copied()
    }

    pub(crate) fn units(&self) -> &BTreeMap<String, Unit> {
        &self.units
    }

    pub(crate) fn currencies(&self) -> &BTreeMap<String, Currency> {
        &self.currencies
    }

    pub(crate) fn days(&self) -> &[String] {
        &self.days
    }

    pub(crate) fn identity(&self) -> &RowIdentity {
        &self.identity
    }

    pub(crate) fn column_type(&self, column: &str) -> Option<FieldType> {
        self.column_types.get(column).copied()
    }
}

#[derive(Debug, Error)]
pub(crate) enum MetricQueryError {
    #[error("`{0}` must be 1-128 characters of letters, digits or underscore")]
    Identifier(String),
    #[error(
        "`{0}` starts with `__`, which this service keeps for the names it writes itself; \
         give that field another `as_name`"
    )]
    ReservedName(String),
    #[error("`{0}` must name a json key of 1-128 characters between its dots")]
    JsonKey(String),
    #[error("`{0}` must name one of this query's as_name values")]
    GroupBy(String),
    #[error(
        "`{0}` is selected beside an aggregate, so it has to be in `group_by` \
         or carry an aggregate of its own"
    )]
    Ungrouped(String),
    #[error("`{0}` cannot order the rows: it is not one of this query's as_name values")]
    OrderBy(String),
    #[error("a metric must select at least one field")]
    NoFields,
    #[error("filter value for `{0}` does not match its declared type")]
    FilterValue(String),
    #[error("{0} must name `json`, `column`, or both")]
    FieldSource(String),
    #[error("`{0}` is not a field of the dataset this metric reads")]
    UnknownField(String),
    #[error("a metric must name the `dataset` or the `table` it reads")]
    NoTable,
    #[error("a metric reads a dataset, so it may not name a `table` or a `database`")]
    AddressesARelation,
    #[error(
        "a metric may not read database `{0}`: bronze, staging and the system databases are \
         closed, and a dataset is read by its `dataset` name"
    )]
    OutsideScope(String),
    #[error("`{0}` selects an array element, so it and its `where` must read json")]
    Selector(String),
    #[error("{0}")]
    Ratio(String),
    #[error("time must name exactly one of `json` or `column`")]
    ClockSource,
    #[error("time type `{0}` is not datetime")]
    ClockType(String),
    #[error("`bucket` is reserved for a metric's time bucket")]
    BucketAlias,
    #[error(
        "a requested time range needs a metric time source: add `time` naming the column that \
         dates each row, such as {{\"time\": {{\"column\": \"created_at\"}}}}, or over a \
         dataset a datetime `field`"
    )]
    ClocklessWindow,
    #[error(
        "`{0}` reads `agg: last`, the value of the latest row by the metric's time, and this \
         metric has no time source"
    )]
    LastWithoutClock(String),
    #[error("`{0}` is not a number, so it cannot be a duration with a `unit`")]
    UnitOnText(String),
    #[error("`{0}` is an amount of `money`, so it is a number with no `unit` and no `percent`")]
    Money(String),
    #[error("`{as_name}` {conflict}")]
    MoneyConflict {
        as_name: String,
        conflict: MoneyConflict,
    },
    #[error("`{0}` is not a number, so it has no percentile")]
    PercentileOfText(String),
    #[error("the requested range exceeds maximum `{0}`")]
    RangeExceedsMaximum(String),
    #[error(transparent)]
    Window(#[from] WindowError),
    #[error(transparent)]
    Personal(#[from] SettingsError),
    #[error("a personal value needs at least one person")]
    NoPersons,
    #[error("`top` ranks the first `group_by` entry other than `bucket`, and this metric has none")]
    TopUngrouped,
    #[error(
        "`top.by` names `{0}`, which is not a count or a sum of this metric; the groups rank by \
         their total over every series and bucket"
    )]
    TopBy(String),
    #[error("`{0}` is not text, so its groups after `top.n` cannot fold into one named group")]
    TopOtherOfNonText(String),
    #[error(
        "`{0}` cannot fold into the `top.other` group: only a count, a sum, a min, a max, or a \
         divide of these folds"
    )]
    TopUnfolded(String),
}

#[cfg(test)]
mod tests;
