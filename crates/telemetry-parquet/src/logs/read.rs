//! Queries over the day file, segments and buffer of each day, newest first by
//! (time, sequence). Results match the `SQLite` adapter's.

use std::collections::BTreeMap;
use std::fs::File;
use std::sync::Arc;

use parquet::data_type::{ByteArrayType, Int32Type};
use parquet::file::reader::{RowGroupReader, SerializedFileReader};
use tinyobserve_telemetry::{
    AnyValue, Cursor, FilterCounter, FilterCounts, KeyValue, LogCount, LogCountQuery, LogCounter,
    Page, Query, Signal, day_name,
};

use super::Limits;
use super::codec::{self, Buffered};
use super::segment::{self, ALL_COLUMNS, Columns, corrupt};
use crate::rows::{Cache, Rows, column, required};
use crate::walk::{DayData, Position, before, resume};
pub(crate) use crate::walk::{Next, Walk};
use crate::wire::decode_attributes;
use crate::{Error, NANOS_PER_DAY, ParquetLogStore, watch, window};

/// What a resource says of the filters.
struct Resource {
    attributes: Arc<[KeyValue]>,
    service: bool,
    /// The attribute filters that the record itself has to satisfy.
    unmet: Vec<usize>,
}

fn has(attributes: &[KeyValue], (key, value): &(String, AnyValue)) -> bool {
    attributes
        .iter()
        .any(|kv| kv.key == *key && kv.value.as_ref() == Some(value))
}

/// The filters of a query, column by column, as `Query::matches` applies them.
pub(crate) struct Filter {
    min_severity: Option<i32>,
    service: Option<(String, AnyValue)>,
    attributes: Vec<(String, AnyValue)>,
    /// Lowercase.
    text: Option<String>,
    columns: Columns,
    resources: Cache<Resource>,
    scratch: Vec<u8>,
}

impl Filter {
    fn new(query: &Query) -> Self {
        Self {
            min_severity: query.min_severity_number,
            service: query
                .service
                .clone()
                .map(|name| ("service.name".into(), AnyValue::String(name))),
            attributes: query.attributes.clone(),
            text: query.text.as_deref().map(str::to_lowercase),
            columns: ALL_COLUMNS,
            resources: Cache::default(),
            scratch: Vec::new(),
        }
    }

    fn severity(&self, number: i32) -> bool {
        self.min_severity
            .is_none_or(|min| number != 0 && number >= min)
    }

    fn resource(&mut self, encoded: &[u8]) -> Result<Arc<Resource>, Error> {
        self.resources.get(encoded, || {
            let attributes: Arc<[KeyValue]> = decode_attributes(encoded)?.into();
            Ok(Resource {
                service: self
                    .service
                    .as_ref()
                    .is_none_or(|wanted| has(&attributes, wanted)),
                unmet: (0..self.attributes.len())
                    .filter(|&i| !has(&attributes, &self.attributes[i]))
                    .collect(),
                attributes,
            })
        })
    }

    fn body(&mut self, body: Option<&[u8]>) -> Result<bool, Error> {
        let Some(needle) = &self.text else {
            return Ok(true);
        };
        let Some(body) = body else {
            return Ok(false);
        };
        let utf8 = |bytes| std::str::from_utf8(bytes).map_err(|_| corrupt("text is not UTF-8"));
        // Some non-ASCII characters lowercase to ASCII ones, so only ASCII bodies go this way.
        if body.is_ascii() {
            self.scratch.clear();
            self.scratch.extend_from_slice(body);
            self.scratch.make_ascii_lowercase();
            return Ok(utf8(&self.scratch)?.contains(needle.as_str()));
        }
        Ok(utf8(body)?.to_lowercase().contains(needle.as_str()))
    }

    fn record_attributes(&self, encoded: &[u8], unmet: &[usize]) -> Result<bool, Error> {
        if unmet.is_empty() {
            return Ok(true);
        }
        let attributes = decode_attributes(encoded)?;
        Ok(unmet.iter().all(|&i| has(&attributes, &self.attributes[i])))
    }
}

impl Rows for Filter {
    const SIGNAL: Signal = Signal::Logs;
    type Row = Buffered;

    fn position(row: &Buffered) -> Position {
        row.position()
    }

    fn size(row: &Buffered) -> usize {
        row.size()
    }

    fn open(file: File) -> Result<SerializedFileReader<File>, Error> {
        segment::open(file)
    }

    fn whole(group: &dyn RowGroupReader, rows: &[usize]) -> Result<Vec<Buffered>, Error> {
        Ok(segment::rows(group, rows, ALL_COLUMNS)?.0)
    }

    fn matches(&mut self, stored: &Buffered) -> Result<bool, Error> {
        if !self.severity(stored.row.severity_number) {
            return Ok(false);
        }
        let resource = self.resource(&stored.resource)?;
        Ok(resource.service
            && self.body(stored.row.body.as_deref())?
            && self.record_attributes(&stored.row.attributes, &resource.unmet)?)
    }

    /// Each filter reads only its column at the rows left.
    fn pick(
        &mut self,
        group: &dyn RowGroupReader,
        mut rows: Vec<usize>,
        examined: &mut usize,
    ) -> Result<Vec<usize>, Error> {
        if self.min_severity.is_some() && !rows.is_empty() {
            let numbers = required::<Int32Type>(Signal::Logs, group, segment::SEVERITY, &rows)?;
            *examined += rows.len() * 4;
            let mut numbers = numbers.into_iter();
            rows.retain(|_| numbers.next().is_some_and(|number| self.severity(number)));
        }
        // What is left of the attribute filters for each row.
        let mut unmet = Vec::new();
        if (self.service.is_some() || !self.attributes.is_empty()) && !rows.is_empty() {
            let resources =
                required::<ByteArrayType>(Signal::Logs, group, segment::RESOURCE, &rows)?;
            let mut kept = Vec::new();
            for (row, encoded) in rows.into_iter().zip(resources) {
                *examined += encoded.len();
                let resource = self.resource(encoded.data())?;
                if resource.service {
                    kept.push(row);
                    unmet.push(resource);
                }
            }
            rows = kept;
        }
        if self.text.is_some() && !rows.is_empty() {
            let bodies = column::<ByteArrayType>(Signal::Logs, group, segment::BODY, &rows)?;
            let mut kept = Vec::new();
            let mut left = Vec::new();
            for (at, (row, body)) in rows.into_iter().zip(bodies).enumerate() {
                *examined += body.as_ref().map_or(0, parquet::data_type::ByteArray::len);
                if self.body(body.as_ref().map(parquet::data_type::ByteArray::data))? {
                    kept.push(row);
                    left.extend(unmet.get(at).cloned());
                }
            }
            rows = kept;
            unmet = left;
        }
        if unmet.iter().any(|resource| !resource.unmet.is_empty()) {
            let attributes =
                required::<ByteArrayType>(Signal::Logs, group, segment::ATTRIBUTES, &rows)?;
            let mut kept = Vec::new();
            for ((row, encoded), resource) in rows.into_iter().zip(attributes).zip(unmet) {
                *examined += encoded.len();
                if self.record_attributes(encoded.data(), &resource.unmet)? {
                    kept.push(row);
                }
            }
            rows = kept;
        }
        Ok(rows)
    }

    fn read(
        &mut self,
        group: &dyn RowGroupReader,
        rows: &[usize],
    ) -> Result<(Vec<Buffered>, usize), Error> {
        segment::rows(group, rows, self.columns)
    }
}

impl Walk<Filter> {
    /// Every row of `query` at or below `top`, taken under one lock so a flush is seen entirely
    /// or not at all.
    pub(crate) fn new(
        store: &ParquetLogStore,
        query: &Query,
        columns: Columns,
        start: u64,
        top: Position,
    ) -> Result<Self, Error> {
        let mut days: BTreeMap<u64, DayData<Buffered>> = BTreeMap::new();
        if start <= top.0 {
            let range = start / NANOS_PER_DAY..=top.0 / NANOS_PER_DAY;
            let (first, last) = (day_name(*range.start()), day_name(*range.end()));
            let inner = store
                .inner
                .lock()
                .map_err(|_| Error::Refused(Signal::Logs))?;
            for (day, _, path) in inner.parquet_files(&first, &last)? {
                let day = crate::day_index(&day).ok_or_else(|| corrupt("day name"))?;
                days.entry(day).or_default().files.push(File::open(path)?);
            }
            for (name, state) in inner.days.range(first..=last) {
                let rows: Vec<Buffered> = state
                    .buffer
                    .rows
                    .iter()
                    .filter(|row| row.row.time >= start && row.position() <= top)
                    .cloned()
                    .collect();
                if !rows.is_empty() {
                    let day = crate::day_index(name).ok_or_else(|| corrupt("day name"))?;
                    days.entry(day).or_default().rows = rows;
                }
            }
        }
        let filter = Filter {
            columns,
            ..Filter::new(query)
        };
        Ok(Self::over(filter, days.into_iter().collect(), start, top))
    }

    fn attributes(&mut self, row: &Buffered) -> Result<Arc<[KeyValue]>, Error> {
        Ok(Arc::clone(&self.filter.resource(&row.resource)?.attributes))
    }
}

fn limits(store: &ParquetLogStore) -> Result<(std::time::Duration, Limits), Error> {
    let inner = store
        .inner
        .lock()
        .map_err(|_| Error::Refused(Signal::Logs))?;
    let limits = Limits {
        kept_bytes: inner.limits.kept_bytes,
        examined_bytes: inner.limits.examined_bytes,
    };
    Ok((inner.deadline, limits))
}

/// A cancelled read has no one to answer, so it answers with nothing.
fn unless_cancelled<T: Default>(result: Result<T, Error>) -> Result<T, Error> {
    match result {
        Err(Error::Cancelled) => Ok(T::default()),
        result => result,
    }
}

pub(crate) fn scan(
    store: &ParquetLogStore,
    query: &Query,
    limit: usize,
    after: Option<Cursor>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Page, Error> {
    match searched(store, query, limit, after, cancelled) {
        Err(Error::Cancelled) => Ok(Page {
            records: Vec::new(),
            cursors: Vec::new(),
            next: None,
        }),
        result => result,
    }
}

fn searched(
    store: &ParquetLogStore,
    query: &Query,
    limit: usize,
    after: Option<Cursor>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Page, Error> {
    let mut page = Page {
        records: Vec::new(),
        cursors: Vec::new(),
        next: None,
    };
    let Some((start, last)) = window(query.start_unix_nano..query.end_unix_nano) else {
        return Ok(page);
    };
    let top = match after {
        Some(after) => match before((after.time_unix_nano, after.sequence)) {
            Some(top) => top.min((last, u64::MAX)),
            None => return Ok(page),
        },
        None => (last, u64::MAX),
    };
    let (deadline, limits) = limits(store)?;
    let check = watch(deadline, cancelled);
    let mut walk = Walk::new(store, query, ALL_COLUMNS, start, top)?;
    let mut kept = 0;
    while let Some(next) = walk.peek(&check)? {
        match next {
            Next::Unread(position) => {
                // Only below `top` does resuming make progress.
                if walk.examined >= limits.examined_bytes && position < top {
                    page.next = Some(resume(position));
                    break;
                }
                walk.read(limit.saturating_add(1) - page.records.len())?;
            }
            Next::Row => {
                if page.records.len() == limit {
                    page.next = page.cursors.last().copied();
                    break;
                }
                let Some(row) = walk.pop() else { break };
                let (time_unix_nano, sequence) = row.position();
                let cursor = Cursor {
                    time_unix_nano,
                    sequence,
                };
                let resource = walk.attributes(&row)?;
                page.records.push(codec::record(&row, resource)?);
                page.cursors.push(cursor);
                kept += row.size();
                if kept >= limits.kept_bytes {
                    page.next = Some(cursor);
                    break;
                }
            }
        }
    }
    Ok(page)
}

pub(crate) fn count(
    store: &ParquetLogStore,
    query: &LogCountQuery,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<LogCount>, Error> {
    unless_cancelled(counted(store, query, cancelled))
}

fn counted(
    store: &ParquetLogStore,
    query: &LogCountQuery,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<LogCount>, Error> {
    let mut counter = LogCounter::new(query.clone());
    let filter = &query.query;
    let Some((start, last)) = window(filter.start_unix_nano..filter.end_unix_nano) else {
        return Ok(counter.finish());
    };
    let (deadline, _) = limits(store)?;
    let check = watch(deadline, cancelled);
    let columns = Columns {
        body: filter.text.is_some(),
        attributes: !filter.attributes.is_empty() || !query.by.is_empty(),
        rest: false,
    };
    let mut walk = Walk::new(store, filter, columns, start, (last, u64::MAX))?;
    while let Some(next) = walk.peek(&check)? {
        match next {
            Next::Unread(_) => walk.read(usize::MAX)?,
            Next::Row => {
                let Some(row) = walk.pop() else { break };
                let resource = walk.attributes(&row)?;
                counter.record(&codec::record(&row, resource)?)?;
            }
        }
    }
    Ok(counter.finish())
}

pub(crate) fn count_filters(
    store: &ParquetLogStore,
    query: &Query,
    cancelled: &dyn Fn() -> bool,
) -> Result<FilterCounts, Error> {
    unless_cancelled(filter_counted(store, query, cancelled))
}

fn filter_counted(
    store: &ParquetLogStore,
    query: &Query,
    cancelled: &dyn Fn() -> bool,
) -> Result<FilterCounts, Error> {
    let Some((start, last)) = window(query.start_unix_nano..query.end_unix_nano) else {
        return Ok(FilterCounts::default());
    };
    let (deadline, limits) = limits(store)?;
    let check = watch(deadline, cancelled);
    let columns = Columns {
        body: query.text.is_some(),
        attributes: !query.attributes.is_empty(),
        rest: false,
    };
    // The counter applies the filters itself, and has to see every row of the range.
    let every = Query {
        service: None,
        min_severity_number: None,
        attributes: Vec::new(),
        text: None,
        ..query.clone()
    };
    let mut counter = FilterCounter::new(query.clone());
    let mut walk = Walk::new(store, &every, columns, start, (last, u64::MAX))?;
    while let Some(next) = walk.peek(&check)? {
        match next {
            Next::Unread(_) if walk.examined >= limits.examined_bytes => {
                return Ok(counter.finish(true));
            }
            Next::Unread(_) => walk.read(usize::MAX)?,
            Next::Row => {
                let Some(row) = walk.pop() else { break };
                let resource = walk.attributes(&row)?;
                counter.record(&codec::record(&row, resource)?);
            }
        }
    }
    Ok(counter.finish(false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rows::CACHED_BYTES;

    #[test]
    fn a_read_keeps_a_bounded_size_of_resources() {
        let mut filter = Filter::new(&Query {
            start_unix_nano: 0,
            end_unix_nano: 1,
            service: None,
            min_severity_number: None,
            attributes: Vec::new(),
            text: None,
        });
        let mut most = 0;
        for id in 0..40 {
            let value = Some(AnyValue::String(format!("{id}{}", "x".repeat(500_000))));
            let encoded = codec::encode_attributes(&[KeyValue {
                key: "id".into(),
                value: value.clone(),
            }]);
            assert_eq!(
                filter.resource(&encoded).unwrap().attributes[0].value,
                value
            );
            let kept: usize = filter.resources.entries.keys().map(Vec::len).sum();
            assert!(kept <= CACHED_BYTES);
            most = most.max(filter.resources.entries.len());
        }
        assert_eq!(most, 8);
    }
}
