use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

use super::QueryScope;
use super::agg::Agg;
use super::clock::{
    TimeField, add_window_predicates, bucket_expression, clock_expression, fill_clause,
};
use super::field::{Field, FieldType, OrderBy, Unit, is_identifier};
use super::filter::FilterBind;
use super::money::Currency;
use super::over::Over;
use super::people::PersonHandle;
use super::{
    ColumnKind, CompiledQuery, FACT_ALIAS, FieldLabel, FillTo, GroupKey, MetricQuery,
    MetricQueryError, PersonalRead, RECORD_COLUMN, RECORD_DATE_LABEL, RECORD_NAME_LABEL,
    RECORD_REF_COLUMN, RECORD_TIME_COLUMN, RecordKeys, RecordName, RowIdentity, UndatedQuery,
    carried_column,
};
use crate::v3::domain::access::PersonId;
use crate::v3::domain::kinds::dataset::declaration::{BUCKET_COLUMN, Declaration};
use crate::v3::domain::kinds::dataset::read::Form;
use crate::v3::domain::kinds::metric::answerable::effective_clock;
use crate::v3::domain::personal::{PersonalSettings, RecordColumn, SettingsError};
use crate::v3::domain::query::metric_query::TableEngine;
use crate::v3::domain::query::time_window::{Grid, Window};

const DEFAULT_LIMIT: u32 = 1000;
const MAX_LIMIT: u32 = 10000;
const PERSON_COLUMN: &str = "__person_id";
pub(super) const ROWS_COLUMN: &str = "__rows";
const SEEN_COLUMN: &str = "__seen";
const LATEST_COLUMN: &str = "__latest";
const SERIES_COLUMN: &str = "__series";
const SCORE_COLUMN: &str = "__score";
pub(super) const CUT_COLUMN: &str = "__cut";
const RESERVED_PREFIX: &str = "__";

impl super::MetricQuery {
    pub(crate) fn imposed_limit(&self) -> Option<u32> {
        imposed_limit(self.limit, self.cap)
    }

    pub(super) fn row_limit(&self) -> Option<u32> {
        self.limit.or(self.cap)
    }
}

pub(crate) fn imposed_limit(limit: Option<u32>, cap: Option<u32>) -> Option<u32> {
    match limit {
        None => Some(cap.unwrap_or(DEFAULT_LIMIT).min(MAX_LIMIT)),
        Some(limit) if limit > MAX_LIMIT => Some(MAX_LIMIT),
        Some(_) => None,
    }
}

// INVARIANT: a table over a metric with no `limit` shows at most DEFAULT_LIMIT rows, and its trend run reads each of them once a period.
pub(crate) fn rows_each_period(window: &Window) -> Option<u32> {
    window.grain()?;
    let periods = window
        .grid()
        .ok()
        .flatten()
        .map(|grid| grid.rows_per_series);

    Some(periods.map_or(MAX_LIMIT, |periods| {
        DEFAULT_LIMIT.saturating_mul(periods).min(MAX_LIMIT)
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Bound {
    Whole,
    Paged,
    Subquery { read_by: Option<u32> },
}

#[derive(Debug)]
struct Selection<'a> {
    parts: Vec<String>,
    as_names: HashSet<&'a str>,
    column_types: HashMap<String, FieldType>,
    joins: String,
    handles: Vec<PersonHandle>,
    binds: Vec<FilterBind>,
}

impl MetricQuery {
    fn time_expression(
        &self,
        window: &Window,
        over: Option<Over<'_>>,
        qualifier: Option<&str>,
        as_names: &HashSet<&str>,
    ) -> Result<Option<String>, MetricQueryError> {
        if let Some(over) = over {
            return self.dataset_clock(window, over, qualifier, as_names);
        }

        let clock = self.time.as_deref().map(TimeField::source).transpose()?;
        if matches!(window, Window::Requested { .. }) && clock.is_none() {
            return Err(MetricQueryError::ClocklessWindow);
        }

        self.check_maximum(window)?;

        if window.grain().is_some() && as_names.contains("bucket") {
            return Err(MetricQueryError::BucketAlias);
        }

        clock
            .map(|source| clock_expression(source, qualifier))
            .transpose()
    }

    fn check_maximum(&self, window: &Window) -> Result<(), MetricQueryError> {
        let Some(maximum) = self.maximum()? else {
            return Ok(());
        };
        let Window::Requested { asked, .. } = window else {
            return Ok(());
        };

        // INVARIANT: a previous run is admitted exactly when its current run is admitted (a_previous_run_is_admitted_exactly_when_its_current_run_is_admitted).
        if maximum.allows(*asked) {
            return Ok(());
        }
        Err(MetricQueryError::RangeExceedsMaximum(
            self.max_range.clone().unwrap_or_default(),
        ))
    }

    fn dataset_clock(
        &self,
        window: &Window,
        over: Over<'_>,
        qualifier: Option<&str>,
        as_names: &HashSet<&str>,
    ) -> Result<Option<String>, MetricQueryError> {
        let clock = effective_clock(self, over.declaration).map(|(field, _)| field);
        if matches!(window, Window::Requested { .. }) && clock.is_none() {
            return Err(MetricQueryError::ClocklessWindow);
        }

        self.check_maximum(window)?;
        if window.grain().is_some() && as_names.contains(BUCKET_COLUMN) {
            return Err(MetricQueryError::BucketAlias);
        }

        clock
            .map(|field| over.read_as(Some(field), "time", qualifier, Form::Recorded))
            .transpose()
    }

    fn named(&self) -> HashSet<&str> {
        self.fields
            .iter()
            .map(|field| field.as_name.as_str())
            .collect()
    }

    pub(crate) fn groups_its_rows(&self) -> bool {
        !self.group_by.is_empty() || self.fields.iter().any(|field| field.agg.is_some())
    }

    fn names_marked(&self, marked: fn(&Field) -> bool) -> Vec<String> {
        self.fields
            .iter()
            .filter(|field| marked(field))
            .map(|field| field.as_name.clone())
            .collect()
    }

    fn units(&self) -> BTreeMap<String, Unit> {
        self.fields
            .iter()
            .filter_map(|field| Some((field.as_name.clone(), field.unit?)))
            .collect()
    }

    fn currencies(&self) -> BTreeMap<String, Currency> {
        self.fields
            .iter()
            .zip(self.held_currencies())
            .filter_map(|(field, currency)| Some((field.as_name.clone(), currency?.clone())))
            .collect()
    }

    fn money_over_parts(
        &self,
        field: &Field,
        held: &[Option<&Currency>],
    ) -> Result<(), MetricQueryError> {
        let (Some(money), Some((numerator, denominator))) = (&field.money, field.divided()?) else {
            return Ok(());
        };
        let read = [numerator, denominator]
            .into_iter()
            .filter_map(|name| self.currency_in(held, name));

        money
            .fits_over(read)
            .map_err(|conflict| MetricQueryError::MoneyConflict {
                as_name: field.as_name.clone(),
                conflict,
            })
    }

    pub(crate) fn currency_of(&self, as_name: &str) -> Option<&Currency> {
        self.currency_in(&self.held_currencies(), as_name)
    }

    fn currency_in<'a>(
        &self,
        held: &[Option<&'a Currency>],
        as_name: &str,
    ) -> Option<&'a Currency> {
        let index = self
            .fields
            .iter()
            .position(|field| field.as_name == as_name)?;

        held.get(index).copied().flatten()
    }

    // INVARIANT: an amount of money divided by a value that is not money is money of the same
    // currency; money divided by money is a plain ratio.
    fn held_currencies(&self) -> Vec<Option<&Currency>> {
        let mut held: Vec<Option<&Currency>> = Vec::with_capacity(self.fields.len());

        for (index, field) in self.fields.iter().enumerate() {
            let earlier = |name: &str| {
                self.fields[..index]
                    .iter()
                    .rposition(|earlier| earlier.as_name == name)
                    .and_then(|at| held[at])
            };
            let currency = if let Some(money) = &field.money {
                Some(money.currency())
            } else if field.percent || field.unit.is_some() {
                None
            } else if let Ok(Some((numerator, denominator))) = field.divided() {
                match (earlier(numerator), earlier(denominator)) {
                    (Some(currency), None) => Some(currency),
                    (Some(_) | None, Some(_)) | (None, None) => None,
                }
            } else {
                None
            };
            held.push(currency);
        }

        held
    }

    fn check_grouping(&self, as_names: &HashSet<&str>) -> Result<(), MetricQueryError> {
        for group in &self.group_by {
            if !is_identifier(group) {
                return Err(MetricQueryError::Identifier(group.clone()));
            }
            let names_an_unselected_column = match GroupKey::of(group) {
                GroupKey::Bucket => false,
                GroupKey::Column(column) => !as_names.contains(column),
            };
            if names_an_unselected_column {
                return Err(MetricQueryError::GroupBy(group.clone()));
            }
        }

        if !self.fields.iter().any(|field| field.agg.is_some()) {
            return Ok(());
        }

        for field in &self.fields {
            let derived = field.agg.is_some() || field.divide.is_some();
            if !derived && !self.group_by.contains(&field.as_name) {
                return Err(MetricQueryError::Ungrouped(field.as_name.clone()));
            }
        }

        Ok(())
    }

    fn selection(
        &self,
        over: Option<Over<'_>>,
        qualifier: Option<&str>,
        clock: Option<&str>,
    ) -> Result<Selection<'_>, MetricQueryError> {
        let mut selection = Selection {
            parts: Vec::with_capacity(self.fields.len()),
            as_names: HashSet::with_capacity(self.fields.len()),
            column_types: HashMap::with_capacity(self.fields.len()),
            joins: String::new(),
            handles: Vec::new(),
            binds: Vec::new(),
        };
        let held = self.held_currencies();

        for (index, field) in self.fields.iter().enumerate() {
            check_name(&field.as_name)?;
            let result_type = match over {
                Some(over) => field.result_type_over(over),
                None => field.result_type(),
            };
            let percentile = matches!(field.agg, Some(Agg::Percentile(_)));
            if percentile && field.read_type(over) == FieldType::String {
                return Err(MetricQueryError::PercentileOfText(field.as_name.clone()));
            }
            if field.unit.is_some() && result_type == FieldType::String {
                return Err(MetricQueryError::UnitOnText(field.as_name.clone()));
            }
            let plain_number =
                result_type != FieldType::String && field.unit.is_none() && !field.percent;
            if field.money.is_some() && !plain_number {
                return Err(MetricQueryError::Money(field.as_name.clone()));
            }
            selection
                .column_types
                .insert(field.as_name.clone(), result_type);

            if let Some(ratio) = field.ratio(&selection.as_names)? {
                self.money_over_parts(field, &held)?;
                selection.as_names.insert(field.as_name.as_str());
                selection.parts.push(format!(
                    "{} AS `{}`",
                    field.in_whole_units(ratio),
                    field.as_name
                ));
                continue;
            }
            selection.as_names.insert(field.as_name.as_str());

            let expression = match handle_of(field, over) {
                Some(handle) => {
                    if !selection.handles.contains(&handle) {
                        selection.handles.push(handle);
                    }
                    let alias =
                        join_person(field, index, handle, over, qualifier, &mut selection.joins)?;
                    let resolved = match field.agg {
                        Some(Agg::CountDistinct) => {
                            distinct_person(field, &alias, handle, over, qualifier)?
                        }
                        _ => shown_person(field, &alias, over, qualifier)?,
                    };
                    let condition = field.condition(over, qualifier, &mut selection.binds)?;

                    field.aggregated_if(resolved, condition.as_deref(), clock)?
                }
                None => field.expression(over, qualifier, clock, &mut selection.binds)?,
            };
            selection.parts.push(format!(
                "{} AS `{}`",
                field.in_whole_units(expression),
                field.as_name
            ));
        }

        Ok(selection)
    }

    #[cfg(test)]
    pub(crate) fn compile(&self, scope: &QueryScope) -> Result<CompiledQuery, MetricQueryError> {
        self.compile_window(scope, &Window::legacy(), TableEngine::Other, None)
    }

    pub(crate) fn compile_over(
        &self,
        scope: &QueryScope,
        window: &Window,
        over: Over<'_>,
    ) -> Result<CompiledQuery, MetricQueryError> {
        self.compile_window(scope, window, TableEngine::Other, Some(over))
    }

    pub(crate) fn compile_window(
        &self,
        scope: &QueryScope,
        window: &Window,
        engine: TableEngine,
        over: Option<Over<'_>>,
    ) -> Result<CompiledQuery, MetricQueryError> {
        self.assemble(scope, window, engine, over, Bound::Whole, &[])
    }

    pub(crate) fn compile_subquery(
        &self,
        scope: &QueryScope,
        window: &Window,
        engine: TableEngine,
        over: Option<Over<'_>>,
        read_by: Option<u32>,
    ) -> Result<CompiledQuery, MetricQueryError> {
        self.assemble(
            scope,
            window,
            engine,
            over,
            Bound::Subquery { read_by },
            &[],
        )
    }

    pub(crate) fn compile_paged(
        &self,
        scope: &QueryScope,
        window: &Window,
        engine: TableEngine,
        over: Option<Over<'_>>,
        carried: &[&str],
    ) -> Result<CompiledQuery, MetricQueryError> {
        self.assemble(scope, window, engine, over, Bound::Paged, carried)
    }

    fn assemble(
        &self,
        scope: &QueryScope,
        window: &Window,
        engine: TableEngine,
        over: Option<Over<'_>>,
        bound: Bound,
        carried: &[&str],
    ) -> Result<CompiledQuery, MetricQueryError> {
        if self.fields.is_empty() {
            return Err(MetricQueryError::NoFields);
        }
        if over.is_none() {
            self.validate_shape(self.table_name(), scope)?;
        }
        let window = &window.clone().grained(self.pinned_grain());

        let qualifier = self.qualifier_for(over);
        let time_expression = self.time_expression(window, over, qualifier, &self.named())?;
        let Selection {
            mut parts,
            mut as_names,
            column_types,
            joins,
            handles,
            mut binds,
        } = self.selection(over, qualifier, time_expression.as_deref())?;

        let bucket = window.grain().zip(time_expression.as_deref());
        if let Some((grain, clock)) = bucket {
            parts.insert(
                0,
                format!("{} AS `{BUCKET_COLUMN}`", bucket_expression(grain, clock)),
            );
            as_names.insert(BUCKET_COLUMN);
        }

        self.check_grouping(&as_names)?;

        let identity = self.distinguished(bound, over.is_some(), qualifier, carried, &mut parts);
        let limit = self.row_limit();
        let grid = self.grid(window, bucket.is_some())?;
        let kept = grid.and_then(|grid| series_kept(grid, bound, limit));
        let fill = grid.zip(kept);
        if fill.is_some() {
            parts.push(format!("count() AS `{ROWS_COLUMN}`"));
        }

        let mut where_parts = Vec::with_capacity(self.filters.len() + 2);
        binds.reserve(self.filters.len() + 2);
        add_window_predicates(
            window,
            time_expression.as_deref(),
            &mut where_parts,
            &mut binds,
        )?;
        self.add_filters(over, qualifier, &mut where_parts, &mut binds)?;

        let from = self.table_source(over, qualifier, engine, scope);
        let prelude = if handles.is_empty() {
            String::new()
        } else {
            scope.prelude(&handles)?
        };
        let mut sql = format!("SELECT {} FROM {from}{joins}", parts.join(", "));
        if !where_parts.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&where_parts.join(" AND "));
        }
        let groups = self.grouping(bucket.is_some());
        let ordering = self.ordering(&as_names)?;

        let backticked: Vec<String> = groups.iter().map(|group| format!("`{group}`")).collect();
        if !groups.is_empty() {
            sql.push_str(" GROUP BY ");
            sql.push_str(&backticked.join(", "));
        }
        let bucketed = bucket.is_some();
        if let Some(top) = &self.top {
            sql = self.ranked(top, &sql, bucketed, fill.is_some(), over, &mut binds)?;
        }
        if let Some(filling) = fill {
            sql = self.filled(&sql, filling, bound, &groups, &mut binds)?;
        }
        if self.top.is_some() {
            self.top_bounded(&mut sql, fill.is_some(), bucketed, bound)?;
        } else {
            let record: &[&str] = match identity {
                RowIdentity::Record => &[RECORD_COLUMN],
                RowIdentity::Unkeyed | RowIdentity::Numbered { .. } => &[],
            };
            let ordered = self.shown_columns(bucketed, record);
            let cut = fill.is_none();
            bound_by(&mut sql, bound, limit, ordering, &groups, &ordered, cut);
        }
        sql.insert_str(0, &prelude);

        Ok(CompiledQuery {
            sql,
            binds,
            column_types,
            percents: self.names_marked(|field| field.percent),
            exacts: self.names_marked(|field| field.exact),
            units: self.units(),
            currencies: self.currencies(),
            days: Vec::new(),
            identity,
            unfilled: grid.is_some() && fill.is_none(),
            grain: self.pinned_grain(),
        })
    }

    fn qualifier_for(&self, over: Option<Over<'_>>) -> Option<&'static str> {
        let joins_a_person = self
            .fields
            .iter()
            .any(|field| handle_of(field, over).is_some());

        joins_a_person.then_some(FACT_ALIAS)
    }

    fn grouping(&self, bucketed: bool) -> Vec<String> {
        let mut groups: Vec<String> = self.column_groups().map(str::to_owned).collect();
        if bucketed && self.groups_its_rows() {
            groups.insert(0, BUCKET_COLUMN.to_owned());
        }

        groups
    }

    fn ordering(&self, as_names: &HashSet<&str>) -> Result<Option<&OrderBy>, MetricQueryError> {
        match &self.order_by {
            Some(order) if as_names.contains(order.field.as_str()) => Ok(Some(order)),
            Some(order) if order.field == BUCKET_COLUMN => Ok(None),
            Some(order) => Err(MetricQueryError::OrderBy(order.field.clone())),
            None => Ok(None),
        }
    }

    fn grid(&self, window: &Window, bucketed: bool) -> Result<Option<Grid>, MetricQueryError> {
        let aggregates = self.fields.iter().any(|field| field.agg.is_some());
        if !bucketed || !aggregates {
            return Ok(None);
        }

        Ok(window.grid()?.filter(|grid| grid.buckets > 0))
    }

    fn fill_series(&self, groups: &[String]) -> Result<Vec<String>, MetricQueryError> {
        if self.top.is_some() {
            return self.top_series();
        }
        let names: Vec<&str> = groups.iter().map(String::as_str).collect();

        Ok(series_by_name(&names))
    }

    fn shown_columns(&self, bucketed: bool, record: &[&str]) -> Vec<String> {
        let bucket = bucketed.then(|| BUCKET_COLUMN.to_owned());

        bucket
            .into_iter()
            .chain(self.fields.iter().map(|field| field.as_name.clone()))
            .chain(record.iter().map(|name| (*name).to_owned()))
            .collect()
    }

    fn filled(
        &self,
        rows: &str,
        (grid, kept): (Grid, u32),
        bound: Bound,
        groups: &[String],
        binds: &mut Vec<FilterBind>,
    ) -> Result<String, MetricQueryError> {
        let series = self.fill_series(groups)?;
        let (scored, ranking) = self.scored_series(rows, &series, bound);
        // INVARIANT: only `whole_series` with a ranking computes the cut column.
        let shows_cut = bound == Bound::Whole && !ranking.is_empty();
        let whole = whole_series(&scored, &ranking, kept);

        // INVARIANT: the bucket sorts last and the runner sets `use_with_fill_by_sorting_prefix`,
        // so ClickHouse fills the buckets of each series separately.
        let mut sorting = series;
        sorting.push(format!("`{BUCKET_COLUMN}`"));
        let fill = fill_clause(grid, binds);

        let mut shown = vec![format!("`{BUCKET_COLUMN}`")];
        shown.extend(self.fields.iter().map(filled_column));
        if shows_cut {
            shown.push(format!("`{CUT_COLUMN}`"));
        }

        // INVARIANT: `WITH FILL` makes rows also for a window with no row, with a default in each
        // series column. The filter on `__seen` removes these rows. With `fill_to: data`, the
        // filter on `__latest` removes the buckets after the last bucket that holds a row.
        let (latest, through_data) = match self.fill_to {
            FillTo::Window => (String::new(), String::new()),
            FillTo::Data => (
                format!(
                    ", maxIf(`{BUCKET_COLUMN}`, `{ROWS_COLUMN}` > 0) OVER () AS `{LATEST_COLUMN}`"
                ),
                format!(" AND `{BUCKET_COLUMN}` <= `{LATEST_COLUMN}`"),
            ),
        };
        Ok(format!(
            "SELECT {} FROM (SELECT *, max(`{ROWS_COLUMN}`) OVER () AS `{SEEN_COLUMN}`{latest} \
             FROM ({whole} ORDER BY {}{fill})) WHERE `{SEEN_COLUMN}` > 0{through_data}",
            shown.join(", "),
            sorting.join(", ")
        ))
    }

    // INVARIANT: a child of a composite ranks its series by their keys, as the composite does.
    fn scored_series(&self, rows: &str, series: &[String], bound: Bound) -> (String, Vec<String>) {
        let unscored = (rows.to_owned(), series.to_vec());
        if self.top.is_some() || series.is_empty() || matches!(bound, Bound::Subquery { .. }) {
            return unscored;
        }
        let Some(order) = &self.order_by else {
            return unscored;
        };
        let Some(measure) = self.measure(&order.field) else {
            return unscored;
        };

        let total = measure.divide.is_none() && measure.agg.is_some_and(Agg::additive);
        let score = match (total, order.descending()) {
            (true, _) => "sum",
            (false, true) => "max",
            (false, false) => "min",
        };
        let scored = format!(
            "SELECT *, {score}(`{}`) OVER (PARTITION BY {}) AS `{SCORE_COLUMN}` FROM ({rows})",
            measure.as_name,
            series.join(", ")
        );
        let mut ranking = vec![format!("`{SCORE_COLUMN}` {}", order.direction.sql())];
        ranking.extend(series.iter().cloned());

        (scored, ranking)
    }

    fn distinguished(
        &self,
        bound: Bound,
        over_a_dataset: bool,
        qualifier: Option<&str>,
        carried: &[&str],
        parts: &mut Vec<String>,
    ) -> RowIdentity {
        if bound != Bound::Paged || self.groups_its_rows() {
            return RowIdentity::Unkeyed;
        }

        identified(over_a_dataset, qualifier, carried, parts)
    }

    fn add_filters(
        &self,
        over: Option<Over<'_>>,
        qualifier: Option<&str>,
        where_parts: &mut Vec<String>,
        binds: &mut Vec<FilterBind>,
    ) -> Result<(), MetricQueryError> {
        for filter in &self.filters {
            let (condition, bound) = filter.predicate(over, qualifier)?;
            where_parts.push(condition);
            binds.push(bound);
        }

        Ok(())
    }

    fn table_source(
        &self,
        over: Option<Over<'_>>,
        qualifier: Option<&str>,
        engine: TableEngine,
        scope: &QueryScope,
    ) -> String {
        if let Some(over) = over {
            return over.relation(qualifier, scope);
        }

        let (database, table) = self.split();
        let mut relation = match database {
            Some(database) => format!("`{database}`.`{table}`"),
            None => format!("`{table}`"),
        };
        if engine.requires_final() {
            relation.push_str(" FINAL");
        }

        let mut from = scope.rows_of(&relation);
        if let Some(alias) = qualifier {
            let _ = write!(from, " AS `{alias}`");
        }

        from
    }

    pub(crate) fn undated_query(
        &self,
        engine: TableEngine,
        over: Option<Over<'_>>,
        scope: &QueryScope,
    ) -> Result<Option<UndatedQuery>, MetricQueryError> {
        let (_, table) = self.split();
        if over.is_none() {
            self.validate_shape(table, scope)?;
        }

        let Some(clock) = self.undated_clock(over)? else {
            return Ok(None);
        };

        let mut where_parts = Vec::with_capacity(self.filters.len());
        let mut binds = Vec::with_capacity(self.filters.len());
        self.add_filters(over, None, &mut where_parts, &mut binds)?;

        let mut sql = format!(
            "SELECT countIf(isNull({clock})) AS undated FROM {}",
            self.table_source(over, None, engine, scope)
        );
        if !where_parts.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&where_parts.join(" AND "));
        }

        Ok(Some(UndatedQuery { sql, binds }))
    }

    fn undated_clock(&self, over: Option<Over<'_>>) -> Result<Option<String>, MetricQueryError> {
        let Some(over) = over else {
            return self
                .time
                .as_ref()
                .map(|time| clock_expression(time.source()?, None))
                .transpose();
        };

        effective_clock(self, over.declaration)
            .map(|(field, _)| over.read_as(Some(field), "time", None, Form::Recorded))
            .transpose()
    }

    pub(crate) fn check_table(&self, scope: &QueryScope) -> Result<(), MetricQueryError> {
        self.validate_shape(self.split().1, scope)
    }

    fn validate_shape(&self, table: &str, scope: &QueryScope) -> Result<(), MetricQueryError> {
        if table.is_empty() {
            return Err(MetricQueryError::NoTable);
        }
        if !is_identifier(table) {
            return Err(MetricQueryError::Identifier(self.table.clone()));
        }
        if let Some(database) = self.database()
            && !is_identifier(database)
        {
            return Err(MetricQueryError::Identifier(database.to_owned()));
        }
        scope.admits(self.database())?;
        if self.fields.is_empty() {
            return Err(MetricQueryError::NoFields);
        }

        Ok(())
    }
}

#[derive(Debug, Default)]
struct RecordSelection {
    parts: Vec<String>,
    column_types: HashMap<String, FieldType>,
    joins: String,
    handles: Vec<PersonHandle>,
    binds: Vec<FilterBind>,
    exacts: Vec<String>,
    units: BTreeMap<String, Unit>,
    days: Vec<String>,
}

impl RecordSelection {
    fn timed(&mut self, clock: &str) {
        self.parts
            .push(format!("{clock} AS `{RECORD_TIME_COLUMN}`"));
        self.column_types
            .insert(RECORD_TIME_COLUMN.to_owned(), FieldType::String);
    }

    fn named(&mut self, named: RecordName) {
        self.parts.push(format!(
            "toString(`{FACT_ALIAS}`.`{}`) AS `{}`",
            named.column, named.as_name
        ));
        self.column_types
            .insert(named.as_name.to_owned(), FieldType::String);
    }
}

#[derive(Debug, Clone, Copy)]
struct Personal {
    person: usize,
    handle: PersonHandle,
    value: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spread {
    PerPerson,
    Together,
}

impl MetricQuery {
    pub(crate) fn personal_values(
        &self,
        settings: &PersonalSettings,
        persons: &[PersonId],
        window: &Window,
        scope: &QueryScope,
        engine: TableEngine,
        over: Option<Over<'_>>,
    ) -> Result<CompiledQuery, MetricQueryError> {
        self.valued(
            settings,
            persons,
            window,
            scope,
            engine,
            over,
            Spread::PerPerson,
        )
    }

    pub(crate) fn team_value(
        &self,
        settings: &PersonalSettings,
        persons: &[PersonId],
        window: &Window,
        scope: &QueryScope,
        engine: TableEngine,
        over: Option<Over<'_>>,
    ) -> Result<CompiledQuery, MetricQueryError> {
        self.valued(
            settings,
            persons,
            window,
            scope,
            engine,
            over,
            Spread::Together,
        )
    }

    pub(crate) fn personal_records(
        &self,
        read: &PersonalRead<'_>,
        scope: &QueryScope,
        engine: TableEngine,
        over: Option<Over<'_>>,
    ) -> Result<CompiledQuery, MetricQueryError> {
        let PersonalRead {
            settings,
            person,
            window,
            keys,
        } = *read;
        let personal = self.personal(settings, over, scope)?;
        let qualifier = Some(FACT_ALIAS);
        let window = window.clone().unbucketed();
        let time = self.time_expression(&window, over, qualifier, &HashSet::new())?;

        let mut selection = RecordSelection {
            handles: vec![personal.handle],
            ..RecordSelection::default()
        };
        join_person(
            &self.fields[personal.person],
            personal.person,
            personal.handle,
            over,
            qualifier,
            &mut selection.joins,
        )?;
        match settings.listed_columns() {
            None => self.own_records(personal, keys, time.as_deref(), over, &mut selection)?,
            Some(listed) => {
                listed_records(
                    listed,
                    keys,
                    time.as_deref(),
                    over,
                    self.fields.len(),
                    &mut selection,
                )?;
            }
        }
        let RecordSelection {
            mut parts,
            column_types,
            joins,
            handles,
            mut binds,
            exacts,
            units,
            days,
        } = selection;

        let identity = identified(over.is_some(), qualifier, &keys.carried, &mut parts);

        let mut where_parts = Vec::with_capacity(self.filters.len() + 4);
        add_window_predicates(&window, time.as_deref(), &mut where_parts, &mut binds)?;
        self.add_filters(over, qualifier, &mut where_parts, &mut binds)?;
        where_parts.push(format!(
            "`{}`.`person_id` = ?",
            person_alias(personal.person)
        ));
        binds.push(FilterBind::Str(person.to_string()));

        if let Some(condition) = self.fed_by(personal.value, over, qualifier, &mut binds)? {
            where_parts.push(condition);
        }

        let sql = format!(
            "{}SELECT {} FROM {}{joins} WHERE {}",
            scope.prelude(&handles)?,
            parts.join(", "),
            self.table_source(over, qualifier, engine, scope),
            where_parts.join(" AND ")
        );

        Ok(CompiledQuery {
            sql,
            binds,
            column_types,
            percents: Vec::new(),
            exacts,
            units,
            currencies: BTreeMap::new(),
            days,
            identity,
            unfilled: false,
            grain: None,
        })
    }

    fn own_records(
        &self,
        personal: Personal,
        keys: &RecordKeys,
        time: Option<&str>,
        over: Option<Over<'_>>,
        selection: &mut RecordSelection,
    ) -> Result<(), MetricQueryError> {
        let qualifier = Some(FACT_ALIAS);
        if let Some(clock) = time {
            selection.timed(clock);
        }
        if let Some(named) = self.record_name(keys) {
            selection.named(named);
        }

        for (index, field) in self.record_fields() {
            check_name(&field.as_name)?;

            let (expression, read_type) = match handle_of(field, over) {
                Some(handle) => {
                    let alias = if index == personal.person {
                        person_alias(index)
                    } else {
                        if !selection.handles.contains(&handle) {
                            selection.handles.push(handle);
                        }
                        join_person(field, index, handle, over, qualifier, &mut selection.joins)?
                    };

                    (
                        shown_person(field, &alias, over, qualifier)?,
                        FieldType::String,
                    )
                }
                None => (
                    field.in_whole_units(field.read(over, qualifier, &mut selection.binds)?),
                    field.shown_type(field.read_type(over)),
                ),
            };
            selection
                .parts
                .push(format!("{expression} AS `{}`", field.as_name));
            selection
                .column_types
                .insert(field.as_name.clone(), read_type);
        }

        selection.exacts = self
            .record_fields()
            .filter(|(_, field)| field.exact)
            .map(|(_, field)| field.as_name.clone())
            .collect();
        selection.units = self.record_units();

        Ok(())
    }

    pub(crate) fn personal_record_kinds(
        &self,
        settings: &PersonalSettings,
        declaration: Option<&Declaration>,
        keys: &RecordKeys,
    ) -> Vec<(String, ColumnKind)> {
        let clocked = match declaration {
            Some(declaration) => effective_clock(self, declaration).is_some(),
            None => self.has_clock().unwrap_or(false),
        };
        let named = |named: Option<RecordName>| {
            named.map(|named| (named.as_name.to_owned(), ColumnKind::Text))
        };
        let time = clocked.then(|| (RECORD_TIME_COLUMN.to_owned(), ColumnKind::Date));

        let mut kinds = Vec::with_capacity(self.fields.len() + 2);
        match settings.listed_columns() {
            None => {
                kinds.extend(time);
                kinds.extend(named(self.record_name(keys)));
                for (_, field) in self.record_fields() {
                    let output = super::Output { field, declaration };
                    let kind = if output.carries_a_person() {
                        ColumnKind::Text
                    } else {
                        super::read_kind(field, declaration)
                    };
                    kinds.push((field.as_name.clone(), kind));
                }
            }
            Some(listed) => {
                kinds.extend(named(listed_name(keys)));
                for record in listed {
                    let field = Field::from(record);
                    let output = super::Output {
                        field: &field,
                        declaration,
                    };
                    let kind = if output.carries_a_person() {
                        ColumnKind::Text
                    } else {
                        super::read_kind(&field, declaration)
                    };
                    kinds.push((record.key.clone(), kind));
                }
                kinds.extend(time);
            }
        }

        kinds
    }

    pub(crate) fn personal_record_labels(
        &self,
        settings: &PersonalSettings,
        keys: &RecordKeys,
    ) -> BTreeMap<String, FieldLabel> {
        let Some(listed) = settings.listed_columns() else {
            return self.labels();
        };

        let mut labels: BTreeMap<String, FieldLabel> = listed
            .iter()
            .map(|record| (record.key.clone(), record.label.clone()))
            .collect();
        if let Some(named) = listed_name(keys) {
            labels.insert(
                named.as_name.to_owned(),
                FieldLabel::fixed(RECORD_NAME_LABEL),
            );
        }
        labels.insert(
            RECORD_TIME_COLUMN.to_owned(),
            FieldLabel::fixed(RECORD_DATE_LABEL),
        );

        labels
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the two public reads share every argument but the spread"
    )]
    fn valued(
        &self,
        settings: &PersonalSettings,
        persons: &[PersonId],
        window: &Window,
        scope: &QueryScope,
        engine: TableEngine,
        over: Option<Over<'_>>,
        spread: Spread,
    ) -> Result<CompiledQuery, MetricQueryError> {
        if persons.is_empty() {
            return Err(MetricQueryError::NoPersons);
        }
        let personal = self.personal(settings, over, scope)?;
        let qualifier = Some(FACT_ALIAS);
        let window = window.clone().unbucketed();
        let alias = person_alias(personal.person);
        let time = self.time_expression(&window, over, qualifier, &HashSet::new())?;
        let Selection {
            parts: inner,
            joins,
            handles,
            mut binds,
            ..
        } = self.valued_selection(personal, spread, over, qualifier, time.as_deref())?;

        let mut where_parts = Vec::with_capacity(self.filters.len() + 3);
        add_window_predicates(&window, time.as_deref(), &mut where_parts, &mut binds)?;
        self.add_filters(over, qualifier, &mut where_parts, &mut binds)?;
        where_parts.push(format!(
            "`{alias}`.`person_id` IN ({})",
            vec!["?"; persons.len()].join(", ")
        ));
        binds.extend(
            persons
                .iter()
                .map(|person| FilterBind::Str(person.to_string())),
        );

        let mut counted = format!(
            "SELECT {} FROM {}{joins} WHERE {}",
            inner.join(", "),
            self.table_source(over, qualifier, engine, scope),
            where_parts.join(" AND ")
        );
        let valued = &self.fields[personal.value];
        let outer = match spread {
            Spread::PerPerson => {
                let _ = write!(counted, " GROUP BY `{alias}`.`person_id`");

                format!(
                    "`{PERSON_COLUMN}` AS `person_id`, `{}` AS `value`",
                    valued.as_name
                )
            }
            Spread::Together => format!(
                "if(`{ROWS_COLUMN}` = 0, NULL, `{}`) AS `value`",
                valued.as_name
            ),
        };
        let sql = format!(
            "{}SELECT {outer} FROM ({counted})",
            scope.prelude(&handles)?
        );

        let mut column_types = HashMap::from([(
            "value".to_owned(),
            match over {
                Some(over) => valued.result_type_over(over),
                None => valued.result_type(),
            },
        )]);
        if spread == Spread::PerPerson {
            column_types.insert("person_id".to_owned(), FieldType::String);
        }

        Ok(CompiledQuery {
            sql,
            binds,
            column_types,
            percents: named_value(valued.percent),
            exacts: named_value(valued.exact),
            units: valued
                .unit
                .map(|unit| ("value".to_owned(), unit))
                .into_iter()
                .collect(),
            currencies: BTreeMap::new(),
            days: Vec::new(),
            identity: RowIdentity::Unkeyed,
            unfilled: false,
            grain: None,
        })
    }

    fn valued_selection(
        &self,
        personal: Personal,
        spread: Spread,
        over: Option<Over<'_>>,
        qualifier: Option<&str>,
        clock: Option<&str>,
    ) -> Result<Selection<'_>, MetricQueryError> {
        let mut selection = Selection {
            parts: Vec::with_capacity(self.fields.len() + 1),
            as_names: HashSet::new(),
            column_types: HashMap::new(),
            joins: String::new(),
            handles: vec![personal.handle],
            binds: Vec::new(),
        };
        let alias = join_person(
            &self.fields[personal.person],
            personal.person,
            personal.handle,
            over,
            qualifier,
            &mut selection.joins,
        )?;
        selection.parts.push(match spread {
            Spread::PerPerson => format!("`{alias}`.`person_id` AS `{PERSON_COLUMN}`"),
            Spread::Together => format!("count() AS `{ROWS_COLUMN}`"),
        });

        for index in self.needed_for(personal.value)? {
            let field = &self.fields[index];
            check_name(&field.as_name)?;

            let distinct = handle_of(field, over).filter(|_| field.agg == Some(Agg::CountDistinct));
            let expression = match (field.ratio(&selection.as_names)?, distinct) {
                (Some(ratio), _) => ratio,
                (None, Some(handle)) => {
                    if !selection.handles.contains(&handle) {
                        selection.handles.push(handle);
                    }
                    let joined =
                        join_person(field, index, handle, over, qualifier, &mut selection.joins)?;
                    let condition = field.condition(over, qualifier, &mut selection.binds)?;
                    let person = distinct_person(field, &joined, handle, over, qualifier)?;

                    field.aggregated_if(person, condition.as_deref(), clock)?
                }
                (None, None) => field.expression(over, qualifier, clock, &mut selection.binds)?,
            };
            let expression = field.in_whole_units(expression);
            selection.as_names.insert(field.as_name.as_str());
            selection
                .parts
                .push(format!("{expression} AS `{}`", field.as_name));
        }

        Ok(selection)
    }

    fn personal(
        &self,
        settings: &PersonalSettings,
        over: Option<Over<'_>>,
        scope: &QueryScope,
    ) -> Result<Personal, MetricQueryError> {
        if over.is_none() {
            self.validate_shape(self.split().1, scope)?;
        }
        settings.check(self, over.map(|over| over.declaration))?;

        let position = |as_name: &str| {
            self.fields
                .iter()
                .position(|field| field.as_name == as_name)
        };
        let person = position(&settings.person_field)
            .ok_or_else(|| SettingsError::NoPersonField(settings.person_field.clone()))?;
        let handle = handle_of(&self.fields[person], over)
            .ok_or_else(|| SettingsError::NoPersonHandle(settings.person_field.clone()))?;
        let value = position(&settings.value_field)
            .ok_or_else(|| SettingsError::NoValueField(settings.value_field.clone()))?;

        Ok(Personal {
            person,
            handle,
            value,
        })
    }

    fn needed_for(&self, value: usize) -> Result<Vec<usize>, MetricQueryError> {
        let mut needed = vec![false; value + 1];
        if let Some(last) = needed.last_mut() {
            *last = true;
        }

        for index in (0..=value).rev() {
            if !needed.get(index).copied().unwrap_or(false) {
                continue;
            }
            let field = &self.fields[index];
            let Some((numerator, denominator)) = field.divided()? else {
                continue;
            };

            for name in [numerator, denominator] {
                let earlier = self.fields[..index]
                    .iter()
                    .rposition(|field| field.as_name == name)
                    .ok_or_else(|| field.divides_no_earlier(name))?;
                if let Some(flag) = needed.get_mut(earlier) {
                    *flag = true;
                }
            }
        }

        Ok(needed
            .iter()
            .enumerate()
            .filter_map(|(index, needed)| needed.then_some(index))
            .collect())
    }

    fn fed_by(
        &self,
        value: usize,
        over: Option<Over<'_>>,
        qualifier: Option<&str>,
        binds: &mut Vec<FilterBind>,
    ) -> Result<Option<String>, MetricQueryError> {
        let mut sides = Vec::new();
        let mut bound = Vec::new();
        for index in self.needed_for(value)? {
            let field = &self.fields[index];
            if field.divide.is_some() {
                continue;
            }
            let Some(condition) = field.condition(over, qualifier, &mut bound)? else {
                return Ok(None);
            };
            sides.push(condition);
        }
        binds.append(&mut bound);

        Ok(match sides.len() {
            0 => None,
            1 => sides.pop(),
            _ => Some(format!("(({}))", sides.join(") OR ("))),
        })
    }

    pub(crate) fn record_names(&self) -> impl Iterator<Item = &str> {
        self.record_fields()
            .map(|(_, field)| field.as_name.as_str())
    }

    fn record_name(&self, keys: &RecordKeys) -> Option<RecordName> {
        keys.named.filter(|named| {
            self.fields
                .iter()
                .all(|field| field.as_name != named.as_name)
        })
    }

    fn record_fields(&self) -> impl Iterator<Item = (usize, &Field)> {
        self.fields
            .iter()
            .enumerate()
            .filter(|(_, field)| field.divide.is_none() && !field.reads_nothing())
    }

    fn record_units(&self) -> BTreeMap<String, Unit> {
        self.record_fields()
            .filter_map(|(_, field)| Some((field.as_name.clone(), field.unit?)))
            .collect()
    }
}

fn listed_records(
    listed: &[RecordColumn],
    keys: &RecordKeys,
    time: Option<&str>,
    over: Option<Over<'_>>,
    first_alias: usize,
    selection: &mut RecordSelection,
) -> Result<(), MetricQueryError> {
    let qualifier = Some(FACT_ALIAS);
    if let Some(named) = listed_name(keys) {
        selection.named(named);
    }

    for (position, record) in listed.iter().enumerate() {
        let field = Field::from(record);
        check_name(&field.as_name)?;

        let (expression, read_type) = match handle_of(&field, over) {
            Some(handle) => {
                if !selection.handles.contains(&handle) {
                    selection.handles.push(handle);
                }
                let alias = join_person(
                    &field,
                    first_alias + position,
                    handle,
                    over,
                    qualifier,
                    &mut selection.joins,
                )?;

                (
                    shown_person(&field, &alias, over, qualifier)?,
                    FieldType::String,
                )
            }
            None => (
                field.read(over, qualifier, &mut selection.binds)?,
                field.read_type(over),
            ),
        };
        selection
            .parts
            .push(format!("{expression} AS `{}`", field.as_name));
        selection
            .column_types
            .insert(field.as_name.clone(), read_type);
    }

    if let Some(clock) = time {
        selection.timed(clock);
        selection.days.push(RECORD_TIME_COLUMN.to_owned());
    }

    Ok(())
}

fn listed_name(keys: &RecordKeys) -> Option<RecordName> {
    keys.named.map(|named| RecordName {
        column: named.column,
        as_name: RECORD_REF_COLUMN,
    })
}

fn named_value(flag: bool) -> Vec<String> {
    if flag {
        vec!["value".to_owned()]
    } else {
        Vec::new()
    }
}

// INVARIANT: a filled row holds the default value of each column type. Only a filled row has
// `__rows` = 0.
fn filled_column(field: &Field) -> String {
    let name = &field.as_name;
    if field.divide.is_none() && field.agg.is_none() {
        return format!("`{name}`");
    }
    let empty = if field.zero_when_empty() { "0" } else { "NULL" };

    format!("if(`{ROWS_COLUMN}` = 0, {empty}, `{name}`) AS `{name}`")
}

fn handle_of(field: &Field, over: Option<Over<'_>>) -> Option<PersonHandle> {
    match over {
        Some(over) => over.person_of(field.declared.as_deref()),
        None => field.person,
    }
}

fn person_alias(index: usize) -> String {
    format!("__p{index}")
}

fn person_read(
    field: &Field,
    over: Option<Over<'_>>,
    qualifier: Option<&str>,
    form: Form,
) -> Result<String, MetricQueryError> {
    match over {
        Some(over) => over.read_as(field.declared.as_deref(), "a person field", qualifier, form),
        None => field.source()?.sql(field.r#type, qualifier),
    }
}

fn join_person(
    field: &Field,
    index: usize,
    handle: PersonHandle,
    over: Option<Over<'_>>,
    qualifier: Option<&str>,
    joins: &mut String,
) -> Result<String, MetricQueryError> {
    let read = person_read(field, over, qualifier, Form::Recorded)?;
    let alias = person_alias(index);
    let _ = write!(
        joins,
        " LEFT JOIN {} AS `{alias}` ON `{alias}`.`handle` = {}",
        handle.cte(),
        handle.key(&read)
    );

    Ok(alias)
}

fn shown_person(
    field: &Field,
    alias: &str,
    over: Option<Over<'_>>,
    qualifier: Option<&str>,
) -> Result<String, MetricQueryError> {
    let shown = person_read(field, over, qualifier, Form::Presented)?;

    Ok(format!(
        "coalesce(nullIf(`{alias}`.`display_name`, ''), {shown})"
    ))
}

// WORKAROUND: an unmatched LEFT JOIN gives '' in `person_id`, so the recorded
// handle counts in its place.
fn distinct_person(
    field: &Field,
    alias: &str,
    handle: PersonHandle,
    over: Option<Over<'_>>,
    qualifier: Option<&str>,
) -> Result<String, MetricQueryError> {
    let recorded = person_read(field, over, qualifier, Form::Recorded)?;

    Ok(format!(
        "coalesce(nullIf(`{alias}`.`person_id`, ''), {})",
        handle.key(&recorded)
    ))
}

fn check_name(as_name: &str) -> Result<(), MetricQueryError> {
    if !is_identifier(as_name) {
        return Err(MetricQueryError::Identifier(as_name.to_owned()));
    }
    if as_name.starts_with(RESERVED_PREFIX) {
        return Err(MetricQueryError::ReservedName(as_name.to_owned()));
    }

    Ok(())
}

// INVARIANT: a composite and the metrics it combines rank series by their key columns in name
// order, so a composite keeps only series that every metric it combines kept as well.
pub(crate) fn series_by_name(names: &[&str]) -> Vec<String> {
    let mut keys: Vec<&str> = names
        .iter()
        .copied()
        .filter(|name| *name != BUCKET_COLUMN)
        .collect();
    keys.sort_unstable();

    keys.iter().map(|key| format!("`{key}`")).collect()
}

pub(crate) fn whole_series(rows: &str, ranking: &[String], kept: u32) -> String {
    if ranking.is_empty() {
        return rows.to_owned();
    }

    format!(
        "SELECT * EXCEPT (`{SERIES_COLUMN}`) FROM (SELECT *, max(`{SERIES_COLUMN}`) OVER () > \
         {kept} AS `{CUT_COLUMN}` FROM (SELECT *, dense_rank() OVER (ORDER BY {}) AS \
         `{SERIES_COLUMN}` FROM ({rows}))) WHERE `{SERIES_COLUMN}` <= {kept}",
        ranking.join(", ")
    )
}

// INVARIANT: the kept series fill at most the row cap of the run, so its `LIMIT` never cuts a
// bucket from a series. A child of a composite keeps the series that the composite can keep.
pub(crate) fn series_kept(grid: Grid, bound: Bound, limit: Option<u32>) -> Option<u32> {
    let cap = match bound {
        Bound::Whole => limit.unwrap_or(DEFAULT_LIMIT).min(MAX_LIMIT),
        Bound::Subquery { read_by } => read_by.unwrap_or(DEFAULT_LIMIT).min(MAX_LIMIT),
        Bound::Paged => limit.unwrap_or(MAX_LIMIT).min(MAX_LIMIT),
    };

    cap.checked_div(grid.rows_per_series)
        .filter(|kept| *kept > 0)
}

fn identified(
    over_a_dataset: bool,
    qualifier: Option<&str>,
    carried: &[&str],
    parts: &mut Vec<String>,
) -> RowIdentity {
    if !over_a_dataset {
        let mut named = Vec::with_capacity(carried.len());
        for column in carried {
            let name = carried_column(column);
            let read = match qualifier {
                Some(alias) => format!("`{alias}`.`{column}`"),
                None => format!("`{column}`"),
            };
            parts.push(format!("toString({read}) AS `{name}`"));
            named.push(name);
        }

        return RowIdentity::Numbered { carried: named };
    }

    let id = match qualifier {
        Some(alias) => format!("`{alias}`.`id`"),
        None => "`id`".to_owned(),
    };
    parts.push(format!("{id} AS `{RECORD_COLUMN}`"));

    RowIdentity::Record
}

pub(crate) fn bound_by(
    sql: &mut String,
    bound: Bound,
    limit: Option<u32>,
    ordering: Option<&OrderBy>,
    groups: &[String],
    columns: &[String],
    cut: bool,
) {
    let limit = match bound {
        Bound::Whole => Some(limit.unwrap_or(DEFAULT_LIMIT).min(MAX_LIMIT)),
        Bound::Paged => limit.map(|limit| limit.min(MAX_LIMIT)),
        Bound::Subquery { .. } => None,
    };
    let Some(limit) = limit else {
        return;
    };

    let mut terms: Vec<String> = match ordering {
        Some(order) => vec![format!("`{}` {}", order.field, order.direction.sql())],
        None => groups.iter().map(|group| format!("`{group}`")).collect(),
    };
    if bound == Bound::Paged {
        terms.extend(tiebreak_terms(ordering, groups, columns));
    }

    // INVARIANT: a run that fills no grid and groups by its bucket first can lose buckets to its
    // limit. It keeps the newest, which its periods and a last-period card read, oldest first.
    let newest = cut
        && bound == Bound::Whole
        && ordering.is_none()
        && groups.first().is_some_and(|group| group == BUCKET_COLUMN);
    if newest {
        let mut kept = terms.clone();
        kept[0] = format!("`{BUCKET_COLUMN}` DESC");
        *sql = format!(
            "SELECT * FROM ({sql} ORDER BY {} LIMIT {limit}) ORDER BY {}",
            kept.join(", "),
            terms.join(", ")
        );
        return;
    }
    if !terms.is_empty() {
        sql.push_str(" ORDER BY ");
        sql.push_str(&terms.join(", "));
    }
    let _ = write!(sql, " LIMIT {limit}");
}

fn tiebreak_terms<'a>(
    ordering: Option<&'a OrderBy>,
    groups: &'a [String],
    columns: &'a [String],
) -> impl Iterator<Item = String> + 'a {
    let named: Vec<&str> = match ordering {
        Some(order) => vec![order.field.as_str()],
        None => groups.iter().map(String::as_str).collect(),
    };

    columns
        .iter()
        .filter(move |column| !named.contains(&column.as_str()))
        .map(|column| format!("`{column}`"))
}
