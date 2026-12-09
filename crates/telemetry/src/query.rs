use std::collections::HashMap;

use crate::{
    AnyValue, DEFAULT_TRACE_LIMIT, KeyValue, LogRecord, LogStore, MAX_STEPS, MAX_TRACE_LIMIT,
    MetricQuery, MetricResult, MetricStore, Trace, TracePage, TraceQuery, TraceStore,
    metrics::first_value,
};

/// Filters for a log search; every filter that is set must match.
#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    /// Inclusive.
    pub start_unix_nano: u64,
    /// Exclusive.
    pub end_unix_nano: u64,
    /// Required `service.name` resource attribute.
    pub service: Option<String>,
    /// Lowest severity number accepted; records without a severity (0) never match.
    pub min_severity_number: Option<i32>,
    /// Pairs that must equal a record attribute or a resource attribute.
    pub attributes: Vec<(String, AnyValue)>,
    /// Case-insensitive substring the string body must contain.
    pub text: Option<String>,
}

/// Named severity level of a log record, as accepted in search filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// OTLP severity numbers 1 to 4.
    Trace,
    /// OTLP severity numbers 5 to 8.
    Debug,
    /// OTLP severity numbers 9 to 12.
    Info,
    /// OTLP severity numbers 13 to 16.
    Warn,
    /// OTLP severity numbers 17 to 20.
    Error,
    /// OTLP severity numbers 21 to 24.
    Fatal,
}

impl Severity {
    /// Every level, lowest first.
    pub const ALL: [Self; 6] = [
        Self::Trace,
        Self::Debug,
        Self::Info,
        Self::Warn,
        Self::Error,
        Self::Fatal,
    ];

    /// Lowest OTLP severity number of the level.
    #[must_use]
    pub fn number(self) -> i32 {
        match self {
            Self::Trace => 1,
            Self::Debug => 5,
            Self::Info => 9,
            Self::Warn => 13,
            Self::Error => 17,
            Self::Fatal => 21,
        }
    }
}

/// Whether a record with `severity_number` meets the minimum `min`; unset (0) never does.
fn passes(severity_number: i32, min: i32) -> bool {
    severity_number != 0 && severity_number >= min
}

/// Matching records, in total and at or above each level, as `Severity::ALL` indexes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SeverityCounts {
    /// Every matching record, unset severity included.
    pub total: u64,
    /// Matching records at or above each level of `Severity::ALL`.
    pub at_least: [u64; 6],
}

impl SeverityCounts {
    /// Counts one matching record.
    pub fn add(&mut self, severity_number: i32) {
        self.total += 1;
        for (count, level) in self.at_least.iter_mut().zip(Severity::ALL) {
            *count += u64::from(passes(severity_number, level.number()));
        }
    }
}

/// Matching records per `service.name`, largest count first.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServiceCounts {
    /// Every matching record, with or without a `service.name`.
    pub total: u64,
    /// At most `MAX_LOG_GROUPS` services; ties by name ascending.
    pub top: Vec<(String, u64)>,
    /// More services matched than `top` holds.
    pub more: bool,
}

/// Matching records per Step of the query range.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StepCounts {
    /// Sum of `total` over the counted steps.
    pub total: u64,
    /// Sum of the error part (severity number 17 or more) over the counted steps.
    pub errors: u64,
    /// `(total, errors)` per Step, oldest first. `None` is a Step before where the read stopped.
    pub steps: Vec<Option<(u64, u64)>>,
}

/// Severity, service and Step counts of one read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FilterCounts {
    /// Applies every filter but `min_severity_number`.
    pub severity: SeverityCounts,
    /// Applies every filter but `service`.
    pub services: ServiceCounts,
    /// Applies every filter.
    pub steps: StepCounts,
    /// The read stopped at its budget while more candidates remained, so counts are lower bounds.
    pub partial: bool,
}

const NANOS_PER_SEC: u64 = 1_000_000_000;
const STEPS_SECS: [u64; 13] = [
    1, 5, 10, 30, 60, 300, 900, 1800, 3600, 10_800, 21_600, 43_200, 86_400,
];
const MAX_STRIP_STEPS: u64 = 60;

/// The smallest Step that splits the range into at most `MAX_STRIP_STEPS`, else one day.
fn step_nanos(range: u64) -> u64 {
    STEPS_SECS
        .iter()
        .map(|secs| secs * NANOS_PER_SEC)
        .find(|step| range.div_ceil(*step) <= MAX_STRIP_STEPS)
        .unwrap_or(STEPS_SECS[STEPS_SECS.len() - 1] * NANOS_PER_SEC)
}

/// Feeds each record to the groupings. Severity and service each ignore their own filter; Steps
/// apply every filter.
pub struct FilterCounter {
    base: Query,
    service: Option<AnyValue>,
    min: Option<i32>,
    severity: SeverityCounts,
    total: u64,
    services: HashMap<String, u64>,
    start: u64,
    step: u64,
    steps: Vec<(u64, u64)>,
    oldest: u64,
}

impl FilterCounter {
    /// Starts an empty count for `query`, which `Search` has validated to at most 31 days.
    /// An empty range gets one Step.
    #[must_use]
    pub fn new(mut query: Query) -> Self {
        let service = query.service.take().map(AnyValue::String);
        let min = query.min_severity_number.take();
        let start = query.start_unix_nano;
        let range = query.end_unix_nano.saturating_sub(start);
        let step = step_nanos(range);
        let len = usize::try_from(range.div_ceil(step).max(1)).unwrap_or(usize::MAX);
        Self {
            base: query,
            service,
            min,
            severity: SeverityCounts::default(),
            total: 0,
            services: HashMap::new(),
            start,
            step,
            steps: vec![(0, 0); len],
            oldest: u64::MAX,
        }
    }

    /// Counts the record in each grouping whose filters it passes. Call it with every examined
    /// record, newest first, so `finish` knows where the read stopped.
    pub fn record(&mut self, record: &LogRecord) {
        self.oldest = self.oldest.min(record.time_unix_nano);
        if !self.base.matches(record) {
            return;
        }
        let in_service = self
            .service
            .as_ref()
            .is_none_or(|service| has(&record.resource_attributes, "service.name", service));
        if in_service {
            self.severity.add(record.severity_number);
        }
        if !self
            .min
            .is_none_or(|min| passes(record.severity_number, min))
        {
            return;
        }
        self.total += 1;
        if in_service {
            let index = record.time_unix_nano.saturating_sub(self.start) / self.step;
            if let Some(step) = usize::try_from(index)
                .ok()
                .and_then(|index| self.steps.get_mut(index))
            {
                step.0 += 1;
                step.1 += u64::from(passes(record.severity_number, Severity::Error.number()));
            }
        }
        // The page trims the Service field, so only a name equal to its trim can be selected.
        let name = record
            .resource_attributes
            .iter()
            .find_map(|kv| match (&*kv.key, &kv.value) {
                ("service.name", Some(AnyValue::String(name)))
                    if !name.is_empty() && name.trim() == name =>
                {
                    Some(name)
                }
                _ => None,
            });
        if let Some(name) = name {
            match self.services.get_mut(name) {
                Some(count) => *count += 1,
                None => {
                    self.services.insert(name.clone(), 1);
                }
            }
        }
    }

    /// The counts; `partial` says the read stopped before the end of the range.
    #[must_use]
    pub fn finish(self, partial: bool) -> FilterCounts {
        let mut top: Vec<_> = self.services.into_iter().collect();
        top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let more = top.len() > MAX_LOG_GROUPS;
        top.truncate(MAX_LOG_GROUPS);
        let uncounted = if partial {
            usize::try_from(self.oldest.saturating_sub(self.start) / self.step)
                .unwrap_or(usize::MAX)
        } else {
            0
        };
        let steps: Vec<_> = self
            .steps
            .iter()
            .enumerate()
            .map(|(index, counts)| (index >= uncounted).then_some(*counts))
            .collect();
        FilterCounts {
            severity: self.severity,
            services: ServiceCounts {
                total: self.total,
                top,
                more,
            },
            steps: StepCounts {
                total: self.steps.iter().map(|s| s.0).sum(),
                errors: self.steps.iter().map(|s| s.1).sum(),
                steps,
            },
            partial,
        }
    }
}

/// Position of a record in a search, used to resume right after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    /// Time of the record in Unix nanoseconds.
    pub time_unix_nano: u64,
    /// Store-assigned order among records with the same time.
    pub sequence: u64,
}

/// `records` may hold fewer than the limit while `next` is `Some`.
/// `None` means nothing older matches in the range.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// Records of this page, newest first.
    pub records: Vec<LogRecord>,
    /// Position of each record in `records`, same order and length. A search resumes strictly
    /// after a cursor.
    pub cursors: Vec<Cursor>,
    /// Where to resume the search.
    pub next: Option<Cursor>,
}

/// Why a read failed.
#[derive(Debug, thiserror::Error)]
pub enum QueryError {
    /// The query is malformed or exceeds a limit; the message says which.
    #[error("invalid query: {0}")]
    InvalidQuery(&'static str),
    /// The store cannot be reached.
    #[error("storage is not available")]
    StorageUnavailable,
    /// The store failed while reading.
    #[error("read failed: {0}")]
    ReadFailed(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The requested item does not exist.
    #[error("{0}")]
    NotFound(&'static str),
    /// The read hit its time limit.
    #[error("storage read timed out")]
    TimedOut,
    /// A histogram point has bucket counts that do not match its bounds.
    #[error(transparent)]
    BucketMismatch(#[from] crate::BucketMismatch),
    /// A summary lacks the requested quantile.
    #[error("summary has no {wanted} quantile, it has {}", quantile_list(.available))]
    MissingQuantile {
        /// The quantile asked for.
        wanted: f64,
        /// Quantiles the summary has, in the order sent.
        available: Vec<f64>,
    },
}

fn quantile_list(quantiles: &[f64]) -> String {
    if quantiles.is_empty() {
        return "none".into();
    }
    quantiles
        .iter()
        .map(f64::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Records per page when the caller gives no limit.
pub const DEFAULT_LIMIT: usize = 100;
/// Most records per page; larger limits are capped.
pub const MAX_LIMIT: usize = 1000;
/// Longest query range, 31 days.
pub const MAX_RANGE_NANOS: u64 = 31 * 86_400_000_000_000;

/// Most metric names one listing returns.
pub const MAX_NAMES: usize = 1000;

/// Kind of a metric as shown in listings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MetricNameKind {
    /// Instantaneous value.
    Gauge,
    // Declared before Counter so the derived order matches the stored (kind, monotonic) order.
    /// Sum that can decrease.
    UpDownCounter,
    /// Sum that only increases.
    Counter,
    /// Distribution of recorded values.
    Histogram,
    /// Summary with client-side quantiles.
    Summary,
}

impl MetricNameKind {
    /// Lowercase name of the kind.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gauge => "gauge",
            Self::Counter => "counter",
            Self::UpDownCounter => "updowncounter",
            Self::Histogram => "histogram",
            Self::Summary => "summary",
        }
    }
}

/// A metric listed with its kind and unit.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct MetricName {
    /// Metric name.
    pub name: String,
    /// Kind of the metric.
    pub kind: MetricNameKind,
    /// Unit of the values.
    pub unit: String,
    /// Distinct Series of this entry over the range.
    pub series: u64,
}

/// Result of listing metric names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetricNames {
    /// Names found, in ascending order.
    pub metrics: Vec<MetricName>,
    /// Whether more than `MAX_NAMES` names matched.
    pub truncated: bool,
}

/// Most values listed per tag.
pub const MAX_TAG_VALUES: usize = 20;

/// Where a tag is attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TagKind {
    /// Attribute of the resource.
    Resource,
    /// Attribute of the data point.
    Point,
}

impl TagKind {
    /// Lowercase name of the kind.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Resource => "resource",
            Self::Point => "point",
        }
    }
}

/// A value of a tag and the number of Series carrying it.
#[derive(Debug, Clone, PartialEq)]
pub struct TagValue {
    /// The value.
    pub value: AnyValue,
    /// Series of the metric carrying this value.
    pub series: u64,
}

/// A tag key of a metric with its distinct values.
#[derive(Debug, Clone, PartialEq)]
pub struct Tag {
    /// Attribute key.
    pub key: String,
    /// Where the key is attached.
    pub kind: TagKind,
    /// Number of distinct values, listed or not.
    pub value_count: u64,
    /// Most Series first, at most `MAX_TAG_VALUES`.
    pub values: Vec<TagValue>,
}

/// Tags of a metric over a range.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MetricTags {
    /// Distinct Series of the metric in the range.
    pub series: u64,
    /// Tags, most values first.
    pub tags: Vec<Tag>,
}

/// Read entry point: validates each query and clamps limits and ranges before calling the store.
pub struct Search<S> {
    store: S,
}

impl<S> Search<S> {
    /// Reads from `store`.
    pub fn new(store: S) -> Self {
        Self { store }
    }
}

/// Returns `end` clamped so a record stamped `i64::MAX` stays inside the half-open range.
fn checked_range(start: u64, end: u64) -> Result<u64, QueryError> {
    let end = end.min(i64::MAX as u64 + 1);
    if start >= end {
        return Err(QueryError::InvalidQuery("start must be before end"));
    }
    if end - start > MAX_RANGE_NANOS {
        return Err(QueryError::InvalidQuery("range must not exceed 31 days"));
    }
    Ok(end)
}

impl<S: MetricStore> Search<S> {
    /// Rejects an empty name, an invalid range or step, too many steps and repeated `by` keys, then aggregates.
    pub async fn metrics(&self, mut query: MetricQuery) -> Result<MetricResult, QueryError> {
        if query.name.is_empty() {
            return Err(QueryError::InvalidQuery("metric name must not be empty"));
        }
        if query.step_nanos == 0 {
            return Err(QueryError::InvalidQuery("step must be at least 1"));
        }
        query.end_unix_nano = checked_range(query.start_unix_nano, query.end_unix_nano)?;
        if query.steps()? > MAX_STEPS {
            return Err(QueryError::InvalidQuery(
                "too many steps, use a larger step",
            ));
        }
        let by = &query.by;
        if by.iter().enumerate().any(|(i, key)| by[..i].contains(key)) {
            return Err(QueryError::InvalidQuery("by labels must be distinct"));
        }
        self.store.aggregate(query).await
    }

    /// Rejects an empty name or an invalid range, then reads the tags of the metric.
    pub async fn metric_tags(
        &self,
        name: String,
        start: u64,
        end: u64,
    ) -> Result<MetricTags, QueryError> {
        if name.is_empty() {
            return Err(QueryError::InvalidQuery("metric name must not be empty"));
        }
        let end = checked_range(start, end)?;
        self.store.tags(name, start, end).await
    }

    /// Lists metrics with a series in the range, ascending, truncated at `MAX_NAMES`.
    pub async fn metric_names(&self, start: u64, end: u64) -> Result<MetricNames, QueryError> {
        let end = checked_range(start, end)?;
        let mut metrics = self.store.names(start, end, MAX_NAMES + 1).await?;
        let truncated = metrics.len() > MAX_NAMES;
        metrics.truncate(MAX_NAMES);
        Ok(MetricNames { metrics, truncated })
    }
}

impl<S: TraceStore> Search<S> {
    /// Searches traces newest first. `limit` defaults to `DEFAULT_TRACE_LIMIT`, must be at least 1 and is capped at `MAX_TRACE_LIMIT`.
    pub async fn traces(
        &self,
        mut query: TraceQuery,
        limit: Option<usize>,
        after: Option<Cursor>,
    ) -> Result<TracePage, QueryError> {
        let limit = limit.unwrap_or(DEFAULT_TRACE_LIMIT);
        if limit == 0 {
            return Err(QueryError::InvalidQuery("limit must be at least 1"));
        }
        query.end_unix_nano = checked_range(query.start_unix_nano, query.end_unix_nano)?;
        self.store
            .search_traces(query, limit.min(MAX_TRACE_LIMIT), after)
            .await
    }

    /// Fetches one trace. The id must be 16 bytes; an unknown id is `NotFound`.
    pub async fn trace(&self, trace_id: Vec<u8>) -> Result<Trace, QueryError> {
        if trace_id.len() != 16 {
            return Err(QueryError::InvalidQuery("trace_id must be 16 bytes"));
        }
        self.store
            .trace(trace_id)
            .await?
            .ok_or(QueryError::NotFound("trace not found"))
    }
}

impl<S: LogStore> Search<S> {
    /// Searches logs newest first. `limit` defaults to `DEFAULT_LIMIT`, must be at least 1 and is capped at `MAX_LIMIT`.
    pub async fn logs(
        &self,
        mut query: Query,
        limit: Option<usize>,
        after: Option<Cursor>,
    ) -> Result<Page, QueryError> {
        let limit = limit.unwrap_or(DEFAULT_LIMIT);
        if limit == 0 {
            return Err(QueryError::InvalidQuery("limit must be at least 1"));
        }
        query.end_unix_nano = checked_range(query.start_unix_nano, query.end_unix_nano)?;
        self.store.scan(query, limit.min(MAX_LIMIT), after).await
    }

    /// Counts matching logs per group. Rejects an invalid range and repeated `by` keys.
    pub async fn log_counts(&self, mut query: LogCountQuery) -> Result<Vec<LogCount>, QueryError> {
        query.query.end_unix_nano =
            checked_range(query.query.start_unix_nano, query.query.end_unix_nano)?;
        let by = &query.by;
        if by.iter().enumerate().any(|(i, key)| by[..i].contains(key)) {
            return Err(QueryError::InvalidQuery("by labels must be distinct"));
        }
        self.store.count(query).await
    }

    /// Counts matching logs per minimum severity, per service and per Step, newest first within
    /// the store's read budget. Severity and service each ignore their own filter. Rejects an
    /// invalid range.
    pub async fn filter_counts(&self, mut query: Query) -> Result<FilterCounts, QueryError> {
        query.end_unix_nano = checked_range(query.start_unix_nano, query.end_unix_nano)?;
        self.store.count_filters(query).await
    }
}

pub(crate) fn has(attributes: &[KeyValue], key: &str, value: &AnyValue) -> bool {
    attributes
        .iter()
        .any(|kv| kv.key == key && kv.value.as_ref() == Some(value))
}

impl Query {
    /// Whether the record satisfies every filter that is set.
    #[must_use]
    pub fn matches(&self, record: &LogRecord) -> bool {
        (self.start_unix_nano..self.end_unix_nano).contains(&record.time_unix_nano)
            && self
                .min_severity_number
                .is_none_or(|min| passes(record.severity_number, min))
            && self.service.as_ref().is_none_or(|service| {
                has(
                    &record.resource_attributes,
                    "service.name",
                    &AnyValue::String(service.clone()),
                )
            })
            && self.attributes.iter().all(|(key, value)| {
                has(&record.attributes, key, value) || has(&record.resource_attributes, key, value)
            })
            && self.text.as_ref().is_none_or(|text| {
                matches!(&record.body, Some(AnyValue::String(body))
                    if body.to_lowercase().contains(&text.to_lowercase()))
            })
    }
}

/// Log records to count: those matching `query`, grouped by the `by` keys.
#[derive(Debug, Clone, PartialEq)]
pub struct LogCountQuery {
    /// Filters a record must satisfy to be counted.
    pub query: Query,
    /// Keys whose values split the count into groups.
    pub by: Vec<String>,
}

/// Number of matching records sharing the same `by` values.
#[derive(Debug, Clone, PartialEq)]
pub struct LogCount {
    /// One entry per `by` key, `None` when the record has no such attribute.
    pub labels: Vec<(String, Option<AnyValue>)>,
    /// Matching records in the group.
    pub count: u64,
}

/// Most groups a log count may produce.
pub const MAX_LOG_GROUPS: usize = 100;

/// Counts the log records it is given, grouped like a metric aggregation.
pub struct LogCounter {
    query: LogCountQuery,
    groups: Vec<LogCount>,
}

impl LogCounter {
    /// Starts an empty count for `query`.
    #[must_use]
    pub fn new(query: LogCountQuery) -> Self {
        Self {
            query,
            groups: Vec::new(),
        }
    }

    /// Counts the record if it matches. Errors when it would start a group beyond `MAX_LOG_GROUPS`.
    pub fn record(&mut self, record: &LogRecord) -> Result<(), QueryError> {
        if !self.query.query.matches(record) {
            return Ok(());
        }
        let labels: Vec<(&str, Option<&AnyValue>)> = self
            .query
            .by
            .iter()
            .map(|key| {
                (
                    key.as_str(),
                    first_value(key, [&record.attributes, &record.resource_attributes]),
                )
            })
            .collect();
        // ponytail: linear search, fine under the 100-group ceiling
        let same = |g: &LogCount| {
            g.labels
                .iter()
                .zip(&labels)
                .all(|((k, v), (key, value))| k.as_str() == *key && v.as_ref() == *value)
        };
        if let Some(group) = self.groups.iter_mut().find(|g| same(g)) {
            group.count += 1;
            return Ok(());
        }
        if self.groups.len() >= MAX_LOG_GROUPS {
            return Err(QueryError::InvalidQuery(
                "query produces too many groups, add filters or fewer by labels",
            ));
        }
        let labels = labels
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value.cloned()))
            .collect();
        self.groups.push(LogCount { labels, count: 1 });
        Ok(())
    }

    /// The groups in first-seen order.
    #[must_use]
    pub fn finish(self) -> Vec<LogCount> {
        self.groups
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::test_support::kv;

    fn s(value: &str) -> AnyValue {
        AnyValue::String(value.into())
    }

    fn record() -> LogRecord {
        LogRecord {
            time_unix_nano: 10,
            observed_time_unix_nano: 0,
            severity_number: 9,
            severity_text: String::new(),
            body: Some(s("Disk ÉCHEC")),
            attributes: vec![
                kv("http.status", AnyValue::Int(200)),
                kv("k", s("a")),
                kv("k", s("b")),
            ],
            resource_attributes: Arc::from(vec![
                kv("service.name", s("api")),
                kv("region", s("eu")),
            ]),
            scope_name: "".into(),
            scope_version: "".into(),
            trace_id: Vec::new(),
            span_id: Vec::new(),
            flags: 0,
        }
    }

    fn query() -> Query {
        Query {
            start_unix_nano: 0,
            end_unix_nano: 100,
            service: None,
            min_severity_number: None,
            attributes: Vec::new(),
            text: None,
        }
    }

    #[test]
    fn no_filters_matches() {
        assert!(query().matches(&record()));
    }

    #[test]
    fn time_range_is_start_inclusive_end_exclusive() {
        let q = Query {
            start_unix_nano: 10,
            end_unix_nano: 11,
            ..query()
        };
        assert!(q.matches(&record()));
        let q = Query {
            start_unix_nano: 11,
            end_unix_nano: 20,
            ..query()
        };
        assert!(!q.matches(&record()));
        let q = Query {
            start_unix_nano: 0,
            end_unix_nano: 10,
            ..query()
        };
        assert!(!q.matches(&record()));
    }

    #[test]
    fn service_hit_and_miss() {
        let hit = Query {
            service: Some("api".into()),
            ..query()
        };
        let miss = Query {
            service: Some("db".into()),
            ..query()
        };
        assert!(hit.matches(&record()));
        assert!(!miss.matches(&record()));
    }

    #[test]
    fn service_non_string_does_not_match() {
        let mut r = record();
        r.resource_attributes = Arc::from(vec![kv("service.name", AnyValue::Int(1))]);
        let q = Query {
            service: Some("1".into()),
            ..query()
        };
        assert!(!q.matches(&r));
    }

    #[test]
    fn severity_threshold() {
        let at = Query {
            min_severity_number: Some(9),
            ..query()
        };
        let above = Query {
            min_severity_number: Some(10),
            ..query()
        };
        assert!(at.matches(&record()));
        assert!(!above.matches(&record()));
    }

    #[test]
    fn severity_zero_is_excluded_when_a_min_is_set() {
        let mut r = record();
        r.severity_number = 0;
        let q = Query {
            min_severity_number: Some(0),
            ..query()
        };
        assert!(!q.matches(&r));
        assert!(query().matches(&r));
    }

    fn attr(key: &str, value: AnyValue) -> Query {
        Query {
            attributes: vec![(key.into(), value)],
            ..query()
        }
    }

    #[test]
    fn attribute_on_record() {
        assert!(attr("http.status", AnyValue::Int(200)).matches(&record()));
    }

    #[test]
    fn attribute_on_resource() {
        assert!(attr("region", s("eu")).matches(&record()));
    }

    #[test]
    fn attribute_type_mismatch() {
        assert!(!attr("http.status", s("200")).matches(&record()));
    }

    #[test]
    fn attribute_absent() {
        assert!(!attr("missing", s("x")).matches(&record()));
        assert!(!attr("region", s("us")).matches(&record()));
    }

    #[test]
    fn attribute_duplicate_key_any_occurrence() {
        assert!(attr("k", s("b")).matches(&record()));
    }

    #[test]
    fn text_is_case_insensitive_and_unicode() {
        let q = Query {
            text: Some("échec".into()),
            ..query()
        };
        assert!(q.matches(&record()));
        let q = Query {
            text: Some("DISK".into()),
            ..query()
        };
        assert!(q.matches(&record()));
    }

    #[test]
    fn text_needs_a_string_body() {
        let mut r = record();
        r.body = Some(AnyValue::Int(1));
        let q = Query {
            text: Some("1".into()),
            ..query()
        };
        assert!(!q.matches(&r));
        r.body = None;
        assert!(!q.matches(&r));
    }

    #[test]
    fn empty_text_matches_string_body() {
        let q = Query {
            text: Some(String::new()),
            ..query()
        };
        assert!(q.matches(&record()));
    }

    #[test]
    fn filters_are_anded() {
        let q = Query {
            service: Some("api".into()),
            min_severity_number: Some(9),
            attributes: vec![("region".into(), s("eu"))],
            text: Some("disk".into()),
            ..query()
        };
        assert!(q.matches(&record()));
        let q = Query {
            text: Some("nope".into()),
            ..q
        };
        assert!(!q.matches(&record()));
    }

    fn count(by: &[&str], q: Query, records: &[LogRecord]) -> Result<Vec<LogCount>, QueryError> {
        let mut counter = LogCounter::new(LogCountQuery {
            query: q,
            by: by.iter().map(|k| (*k).to_owned()).collect(),
        });
        for r in records {
            counter.record(r)?;
        }
        Ok(counter.finish())
    }

    fn service(name: &str) -> LogRecord {
        let mut r = record();
        r.resource_attributes = Arc::from(vec![kv("service.name", s(name))]);
        r
    }

    fn group(key: &str, value: Option<AnyValue>, count: u64) -> LogCount {
        LogCount {
            labels: vec![(key.into(), value)],
            count,
        }
    }

    #[test]
    fn counts_per_resource_attribute() {
        let records = [service("api"), service("db"), service("api")];
        assert_eq!(
            count(&["service.name"], query(), &records).unwrap(),
            vec![
                group("service.name", Some(s("api")), 2),
                group("service.name", Some(s("db")), 1),
            ]
        );
    }

    #[test]
    fn record_attribute_wins_over_resource_attribute() {
        let mut r = service("api");
        r.attributes = vec![kv("service.name", s("override"))];
        assert_eq!(
            count(&["service.name"], query(), &[r]).unwrap(),
            vec![group("service.name", Some(s("override")), 1)]
        );
    }

    #[test]
    fn missing_label_is_its_own_group() {
        let records = [service("api"), record()];
        assert_eq!(
            count(&["host"], query(), &records).unwrap(),
            vec![group("host", None, 2)]
        );
        assert_eq!(
            count(&["region"], query(), &[record(), service("api")]).unwrap(),
            vec![group("region", Some(s("eu")), 1), group("region", None, 1)]
        );
    }

    #[test]
    fn filters_decide_what_is_counted() {
        let mut low = service("api");
        low.severity_number = 5;
        let mut unset = service("api");
        unset.severity_number = 0;
        let mut other = service("db");
        other.attributes = vec![kv("k", s("z"))];
        let records = [service("api"), low, unset, other];
        let total = |q: Query| {
            count(&[], q, &records)
                .unwrap()
                .first()
                .map_or(0, |g| g.count)
        };

        assert_eq!(total(query()), 4);
        assert_eq!(
            total(Query {
                service: Some("api".into()),
                ..query()
            }),
            3
        );
        assert_eq!(
            total(Query {
                min_severity_number: Some(9),
                ..query()
            }),
            2
        );
        assert_eq!(
            total(Query {
                text: Some("DISK".into()),
                ..query()
            }),
            4
        );
        assert_eq!(total(attr("k", s("z"))), 1);
    }

    #[test]
    fn the_101st_group_is_refused() {
        let records: Vec<_> = (0..=MAX_LOG_GROUPS)
            .map(|i| service(&i.to_string()))
            .collect();
        assert_eq!(
            count(&["service.name"], query(), &records[..MAX_LOG_GROUPS])
                .unwrap()
                .len(),
            MAX_LOG_GROUPS
        );
        assert!(matches!(
            count(&["service.name"], query(), &records),
            Err(QueryError::InvalidQuery(_))
        ));
    }

    #[test]
    fn no_records_gives_no_groups() {
        assert!(count(&["service.name"], query(), &[]).unwrap().is_empty());
        assert!(count(&[], query(), &[]).unwrap().is_empty());
    }

    #[test]
    fn ungrouped_is_one_total_only_when_something_matched() {
        let records = [service("api"), service("db")];
        assert_eq!(
            count(&[], query(), &records).unwrap(),
            vec![LogCount {
                labels: Vec::new(),
                count: 2
            }]
        );
        let none = Query {
            service: Some("nope".into()),
            ..query()
        };
        assert!(count(&[], none, &records).unwrap().is_empty());
    }

    #[test]
    fn severity_counts_add_is_cumulative_and_skips_unset_levels() {
        let added = |number| {
            let mut counts = SeverityCounts::default();
            counts.add(number);
            counts
        };
        let counts = |total, at_least| SeverityCounts { total, at_least };
        assert_eq!(added(0), counts(1, [0; 6]));
        assert_eq!(added(14), counts(1, [1, 1, 1, 1, 0, 0]));
        assert_eq!(added(30), counts(1, [1; 6]));
    }

    fn with(mut r: LogRecord, service: Option<AnyValue>, severity: i32) -> LogRecord {
        r.severity_number = severity;
        r.resource_attributes = Arc::from(
            service
                .map(|v| kv("service.name", v))
                .into_iter()
                .collect::<Vec<_>>(),
        );
        r
    }

    fn counted(q: Query, records: &[LogRecord]) -> FilterCounts {
        let mut counter = FilterCounter::new(q);
        for r in records {
            counter.record(r);
        }
        counter.finish(false)
    }

    #[test]
    fn filter_counter_ignores_each_groupings_own_filter() {
        let r = |service: Option<&str>, severity| with(record(), service.map(s), severity);
        let mut hidden = r(Some("a"), 17);
        hidden.body = Some(s("other"));
        let records = [
            r(Some("a"), 17),
            r(Some("a"), 9),
            r(Some("a"), 0),
            r(Some("b"), 21),
            r(Some("b"), 13),
            r(None, 17),
            hidden,
        ];
        let q = Query {
            service: Some("a".into()),
            min_severity_number: Some(17),
            text: Some("disk".into()),
            ..query()
        };
        let found = counted(q, &records);
        assert_eq!(
            found.severity,
            SeverityCounts {
                total: 3,
                at_least: [2, 2, 2, 1, 1, 0]
            }
        );
        assert_eq!(
            found.services,
            ServiceCounts {
                total: 3,
                top: vec![("a".into(), 1), ("b".into(), 1)],
                more: false
            }
        );
        assert!(!found.partial);
    }

    #[test]
    fn filter_counter_lists_only_names_the_page_can_select() {
        let mut twice = with(record(), None, 9);
        twice.resource_attributes =
            Arc::from(vec![kv("service.name", s("")), kv("service.name", s("a"))]);
        let records = [
            with(record(), Some(s("api ")), 9),
            with(record(), Some(s("  ")), 9),
            with(record(), Some(s("my api")), 9),
            with(record(), Some(s("api")), 9),
            twice,
        ];
        let found = counted(query(), &records).services;
        assert_eq!(
            found.top,
            vec![("a".into(), 1), ("api".into(), 1), ("my api".into(), 1)]
        );
        assert_eq!(found.total, 5);
    }

    #[test]
    fn filter_counter_keeps_the_largest_services_and_flags_more() {
        let name = |i: usize| format!("s{i:03}");
        let mut records: Vec<_> = (0..=100)
            .map(|i| with(record(), Some(s(&name(i))), 9))
            .collect();
        records.extend([100, 100, 50].map(|i| with(record(), Some(s(&name(i))), 9)));
        records.extend([
            with(record(), Some(AnyValue::Int(5)), 9),
            with(record(), Some(s("")), 9),
            with(record(), None, 9),
        ]);
        let found = counted(query(), &records).services;
        assert_eq!(found.top.len(), 100);
        assert_eq!(found.top[0], ("s100".into(), 3));
        assert_eq!(found.top[1], ("s050".into(), 2));
        assert_eq!(found.top[2], ("s000".into(), 1));
        assert!(found.top.iter().all(|(n, _)| n != "s099"));
        assert!(found.more);
        assert_eq!(found.total, 107);

        let found = counted(query(), &records[1..]).services;
        assert_eq!(found.top.len(), 100);
        assert!(!found.more);
    }

    fn at(time: u64, severity: i32) -> LogRecord {
        let mut r = with(record(), Some(s("a")), severity);
        r.time_unix_nano = time;
        r
    }

    fn step_query(start: u64, range: u64) -> Query {
        Query {
            start_unix_nano: start,
            end_unix_nano: start + range,
            ..query()
        }
    }

    #[test]
    fn step_count_is_the_smallest_step_with_at_most_60() {
        const SEC: u64 = NANOS_PER_SEC;
        let len = |range| counted(step_query(0, range), &[]).steps.steps.len();
        assert_eq!(len(0), 1);
        assert_eq!(len(1), 1);
        assert_eq!(len(60 * SEC), 60);
        assert_eq!(len(60 * SEC + 1), 13);
        assert_eq!(len(3600 * SEC), 60);
        assert_eq!(len(3600 * SEC + 1), 13);
        assert_eq!(len(86_400 * SEC), 48);
        assert_eq!(len(30 * 86_400 * SEC), 60);
        assert_eq!(len(30 * 86_400 * SEC + 1), 31);
        assert_eq!(len(31 * 86_400 * SEC), 31);
    }

    #[test]
    fn steps_start_at_the_range_start() {
        const SEC: u64 = NANOS_PER_SEC;
        let start = 1_000;
        let index_of = |range: u64, time: u64| {
            counted(step_query(start, range), &[at(time, 9)])
                .steps
                .steps
                .iter()
                .position(|s| *s == Some((1, 0)))
        };
        let hour = 3600 * SEC;
        assert_eq!(index_of(hour, start), Some(0));
        assert_eq!(index_of(hour, start + 60 * SEC - 1), Some(0));
        assert_eq!(index_of(hour, start + 60 * SEC), Some(1));
        assert_eq!(index_of(hour, start + hour - 1), Some(59));
        let short = 61 * SEC;
        assert_eq!(counted(step_query(start, short), &[]).steps.steps.len(), 13);
        assert_eq!(index_of(short, start + 60 * SEC + SEC / 2), Some(12));
    }

    #[test]
    fn step_counts_apply_every_filter_and_count_errors() {
        let r = |service: Option<&str>, severity| with(record(), service.map(s), severity);
        let mut hidden = r(Some("a"), 17);
        hidden.body = Some(s("other"));
        let records = [
            r(Some("a"), 17),
            r(Some("a"), 9),
            r(Some("a"), 0),
            r(Some("b"), 21),
            r(Some("b"), 13),
            r(None, 17),
            hidden,
        ];
        let matching = |q: &Query| u64::try_from(records.iter().filter(|r| q.matches(r)).count());
        for min in [17, 9] {
            let q = Query {
                service: Some("a".into()),
                min_severity_number: Some(min),
                text: Some("disk".into()),
                ..query()
            };
            let errors = Query {
                min_severity_number: Some(min.max(17)),
                ..q.clone()
            };
            let found = counted(q.clone(), &records).steps;
            assert_eq!(found.total, matching(&q).unwrap());
            assert_eq!(found.errors, matching(&errors).unwrap());
            assert_eq!(found.steps, vec![Some((found.total, found.errors))]);
            assert_eq!(found.errors < found.total, min == 9);
        }
    }

    #[test]
    fn partial_step_counts_leave_steps_before_the_last_examined_row_uncounted() {
        const SEC: u64 = NANOS_PER_SEC;
        let q = Query {
            service: Some("a".into()),
            ..step_query(0, 60 * SEC)
        };
        let mut rejected = at(2 * SEC, 9);
        rejected.resource_attributes = Arc::from(vec![kv("service.name", s("b"))]);
        let records = [at(5 * SEC, 9), at(5 * SEC, 17), at(3 * SEC, 9), rejected];
        let feed = |partial| {
            let mut counter = FilterCounter::new(q.clone());
            for r in &records {
                counter.record(r);
            }
            counter.finish(partial).steps
        };
        let partial = feed(true);
        assert_eq!(partial.steps[..2], [None, None]);
        assert_eq!(partial.steps[2], Some((0, 0)));
        assert_eq!(partial.steps[3], Some((1, 0)));
        assert_eq!(partial.steps[4], Some((0, 0)));
        assert_eq!(partial.steps[5], Some((2, 1)));
        assert_eq!((partial.total, partial.errors), (3, 1));
        assert!(feed(false).steps.iter().all(Option::is_some));
    }
}
