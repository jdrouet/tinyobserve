use std::collections::BTreeMap;
use std::sync::Arc;

use prost::Message;
use rusqlite::types::{ToSqlOutput, ValueRef};
use rusqlite::{Connection, OptionalExtension, Statement, ToSql, params};

use crate::codec::{
    FNV_OFFSET, any_to_wire, encode_attributes, encode_events, encode_links, encode_sorted, fnv,
    series_id, series_parts, value_to_sql,
};
use crate::days::day;
use crate::read::{Deadline, Layout, layout, open_read_only};
use crate::{Error, MAX_CACHED_FILES, SqliteStore};
#[cfg(any(test, all(feature = "fault-injection", debug_assertions)))]
use crate::{FAIL_WRITE, PANIC_WRITER};
use tinyobserve_telemetry::{KeyValue, LogRecord, Point, Signal, Span};

/// The prepared statements of one day file, hashing every bound parameter into the batch key.
struct Rows<'a> {
    statements: Vec<Statement<'a>>,
    key: u64,
}

impl Rows<'_> {
    fn execute(&mut self, index: usize, params: &[&dyn ToSql]) -> Result<(), Error> {
        self.key = fold(self.key, index, params, None)?;
        self.execute_unkeyed(index, params)
    }

    fn execute_unkeyed(&mut self, index: usize, params: &[&dyn ToSql]) -> Result<(), Error> {
        self.statements[index].execute(params)?;
        Ok(())
    }
}

/// Hashes a statement index and its bound parameters into `key`. The parameter at `skip` is
/// replaced by a fixed tag, so a value filled in at write time does not change the hash.
fn fold(
    mut key: u64,
    index: usize,
    params: &[&dyn ToSql],
    skip: Option<usize>,
) -> Result<u64, Error> {
    key = fnv(key, &(index as u64).to_le_bytes());
    key = fnv(key, &(params.len() as u64).to_le_bytes());
    for (position, param) in params.iter().enumerate() {
        if skip == Some(position) {
            key = fnv(key, &[5]);
            continue;
        }
        let output = param.to_sql()?;
        let value = match &output {
            ToSqlOutput::Borrowed(value) => *value,
            ToSqlOutput::Owned(value) => ValueRef::from(value),
            _ => return Err(std::io::Error::other("unsupported bound parameter").into()),
        };
        key = match value {
            ValueRef::Null => fnv(key, &[0]),
            ValueRef::Integer(v) => fnv(fnv(key, &[1]), &v.to_le_bytes()),
            ValueRef::Real(v) => fnv(fnv(key, &[2]), &v.to_bits().to_le_bytes()),
            ValueRef::Text(v) => fnv(fnv(fnv(key, &[3]), &(v.len() as u64).to_le_bytes()), v),
            ValueRef::Blob(v) => fnv(fnv(fnv(key, &[4]), &(v.len() as u64).to_le_bytes()), v),
        };
    }
    Ok(key)
}

const LOG_INSERT: &str = "INSERT INTO logs(time, observed, severity_number, severity_text, scope_name,
                        scope_version, body, attributes, resource_attributes, trace_id, span_id, flags)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)";

// Identical logs with no time received within this window are one delivery (ADR 0032).
const RETRY_WINDOW_NANOS: u64 = 60_000_000_000;

/// The receipt-time range that counts as one delivery, and the neighbouring day file that
/// range reaches into, if any.
struct Receipts {
    received: i64,
    lo: i64,
    hi: i64,
    neighbour: Option<Connection>,
}

fn seen(conn: &Connection, receipts: &Receipts, key: i64) -> Result<bool, Error> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM receipts WHERE key = ?1 AND received BETWEEN ?2 AND ?3",
            [key, receipts.lo, receipts.hi],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn store_untimed(
    conn: &Connection,
    rows: &mut Rows<'_>,
    params: &[&dyn ToSql],
    key: i64,
    receipts: &Receipts,
) -> Result<(), Error> {
    rows.execute_unkeyed(0, params)?;
    conn.execute(
        "INSERT INTO receipts(key, received) VALUES (?1, ?2)",
        [key, receipts.received],
    )?;
    Ok(())
}

type Missed<'a> = Vec<(&'a LogRecord, i64)>;

/// Inserts a day's records in input order, giving a record with no time the receipt time unless
/// a receipt of the same content lies in the window. Returns the key of the timed records, which
/// also covers where the untimed ones sat, and the untimed records it inserted with their keys.
fn walk_day<'a>(
    conn: &Connection,
    items: &[&'a LogRecord],
    received_unix_nano: u64,
    receipts: Option<&Receipts>,
    last_resource: &mut Option<(Arc<[KeyValue]>, Vec<u8>)>,
) -> Result<(u64, Missed<'a>), Error> {
    let mut rows = Rows {
        statements: vec![conn.prepare(LOG_INSERT)?],
        key: FNV_OFFSET,
    };
    let mut missed = Vec::new();
    for &record in items {
        let resource = resource_of(last_resource, &record.resource_attributes);
        if record.time_unix_nano != 0 {
            with_log_params(record, record.time_unix_nano, resource, |params| {
                rows.execute(0, params)
            })?;
            continue;
        }
        let receipts = receipts.expect("an untimed record has receipts");
        with_log_params(record, received_unix_nano, resource, |params| {
            let digest = fold(FNV_OFFSET, 0, params, Some(0))?;
            let key = digest.cast_signed();
            let known = seen(conn, receipts, key)?
                || match &receipts.neighbour {
                    Some(neighbour) => seen(neighbour, receipts, key)?,
                    None => false,
                };
            if !known {
                store_untimed(conn, &mut rows, params, key, receipts)?;
                missed.push((record, key));
            }
            rows.key = fnv(fnv(rows.key, &[6]), &digest.to_le_bytes());
            Ok(())
        })?;
    }
    Ok((rows.key, missed))
}

fn with_log_params<T>(
    record: &LogRecord,
    time: u64,
    resource: &[u8],
    run: impl FnOnce(&[&dyn ToSql]) -> Result<T, Error>,
) -> Result<T, Error> {
    run(params![
        i64::try_from(time)?,
        i64::try_from(record.observed_time_unix_nano)?,
        record.severity_number,
        record.severity_text,
        record.scope_name,
        record.scope_version,
        record
            .body
            .as_ref()
            .map(|body| any_to_wire(body).encode_to_vec()),
        encode_attributes(&record.attributes),
        resource,
        record.trace_id,
        record.span_id,
        i64::from(record.flags),
    ])
}

fn resource_of<'c>(
    cache: &'c mut Option<(Arc<[KeyValue]>, Vec<u8>)>,
    attributes: &Arc<[KeyValue]>,
) -> &'c [u8] {
    if !matches!(cache, Some((cached, _)) if Arc::ptr_eq(cached, attributes)) {
        *cache = Some((Arc::clone(attributes), encode_attributes(attributes)));
    }
    cache.as_ref().map_or(&[], |(_, bytes)| bytes)
}

const SERIES_INSERT: &str = "INSERT OR IGNORE INTO series(id, name, unit, kind, monotonic,
                        temporality, resource_attributes, attributes)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";

// `seq` and the bounds id are computed here, never bound, so a retried Batch hashes to the same
// key.
const METRIC_INSERTS: [&str; 3] = [
    SERIES_INSERT,
    "INSERT INTO points(series, time, seq, start_time, flags, bounds, value)
     VALUES (?1, ?2, (SELECT coalesce(max(seq) + 1, 0) FROM points WHERE series = ?1 AND time = ?2),
             ?3, ?4, (SELECT id FROM bounds WHERE value = ?6), ?5)",
    "INSERT OR IGNORE INTO bounds(value) VALUES (?1)",
];

const METRIC_INSERTS_INLINE: [&str; 2] = [
    SERIES_INSERT,
    "INSERT INTO points(series, time, seq, start_time, flags, value)
     VALUES (?1, ?2, (SELECT coalesce(max(seq) + 1, 0) FROM points WHERE series = ?1 AND time = ?2),
             ?3, ?4, ?5)",
];

const METRIC_INSERTS_ROWID: [&str; 2] = [
    SERIES_INSERT,
    "INSERT INTO points(series, time, start_time, flags, value) VALUES (?1, ?2, ?3, ?4, ?5)",
];

const SPAN_INSERT: &str = "INSERT INTO spans(trace_id, span_id, parent_span_id, trace_state, flags, name,
                        kind, start_time, end_time, status_code, status_message, scope_name,
                        scope_version, attributes, resource_attributes, events, links)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)";

impl SqliteStore {
    fn write_days<T, L: Copy>(
        &mut self,
        signal: Signal,
        items: &[T],
        key: fn(&T) -> (u64, &Arc<[KeyValue]>),
        encode: fn(&[KeyValue]) -> Vec<u8>,
        sql: impl Fn(&Connection) -> Result<(&'static [&'static str], L), Error>,
        mut insert: impl FnMut(&mut Rows<'_>, &T, &[u8], L) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if self.connections.len() > MAX_CACHED_FILES {
            self.connections.clear();
        }

        let mut by_day: BTreeMap<String, Vec<&T>> = BTreeMap::new();
        for item in items {
            by_day.entry(day(key(item).0)).or_default().push(item);
        }
        for day in by_day.keys() {
            self.ensure_open(signal, day)?;
        }

        let mut last_resource: Option<(Arc<[KeyValue]>, Vec<u8>)> = None;
        // A retry finds its key in the days already committed, so those rows are rolled back
        // instead of stored twice.
        for (day, items) in &by_day {
            let Some(conn) = self.connections.get_mut(&(signal, day.clone())) else {
                continue;
            };
            let tx = conn.transaction()?;
            let batch;
            {
                let (statements, context) = sql(&tx)?;
                let mut rows = Rows {
                    statements: statements
                        .iter()
                        .map(|sql| tx.prepare(sql))
                        .collect::<Result<Vec<_>, _>>()?,
                    key: FNV_OFFSET,
                };
                for item in items {
                    let resource_attributes = key(item).1;
                    let resource = match last_resource.take() {
                        Some(cached) if Arc::ptr_eq(&cached.0, resource_attributes) => cached,
                        _ => (Arc::clone(resource_attributes), encode(resource_attributes)),
                    };
                    insert(&mut rows, item, &resource.1, context)?;
                    last_resource = Some(resource);
                }
                batch = rows.key;
            }
            let new = tx.execute(
                "INSERT OR IGNORE INTO batches(key) VALUES (?1)",
                [batch.cast_signed()],
            )?;
            if new == 0 {
                tx.rollback()?;
                continue;
            }
            tx.commit()?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn append(&mut self, records: &[LogRecord]) -> Result<(), Error> {
        self.append_received(records, 0)
    }

    pub(crate) fn append_received(
        &mut self,
        records: &[LogRecord],
        received_unix_nano: u64,
    ) -> Result<(), Error> {
        // Test-only triggers, absent from release builds.
        #[cfg(any(test, all(feature = "fault-injection", debug_assertions)))]
        for record in records {
            assert!(
                record.severity_text != PANIC_WRITER,
                "fault injection: writer panic"
            );
            if record.severity_text == FAIL_WRITE {
                return Err(std::io::Error::other("injected write failure").into());
            }
        }
        self.write_log_days(records, received_unix_nano)
    }

    /// Opens the day file the receipt window reaches into besides the receipt's own day, if it
    /// exists and has receipts. A file without them predates the table and counts as a miss.
    fn receipts(&self, received_unix_nano: u64) -> Result<Receipts, Error> {
        let lo = received_unix_nano.saturating_sub(RETRY_WINDOW_NANOS);
        let hi = received_unix_nano
            .saturating_add(RETRY_WINDOW_NANOS)
            .min(i64::MAX as u64);
        let own = day(received_unix_nano);
        let neighbour = [day(lo), day(hi)].into_iter().find(|name| *name != own);
        let mut conn = None;
        if let Some(name) = neighbour {
            let path = self.path(Signal::Logs, &name);
            if path.try_exists()? {
                let opened = open_read_only(&path, &Deadline::new(self.statement_deadline))?;
                let has_table = opened
                    .query_row(
                        "SELECT 1 FROM sqlite_schema WHERE name = 'receipts'",
                        [],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some();
                conn = has_table.then_some(opened);
            }
        }
        Ok(Receipts {
            received: i64::try_from(received_unix_nano)?,
            lo: i64::try_from(lo)?,
            hi: i64::try_from(hi)?,
            neighbour: conn,
        })
    }

    /// Writes each day in one transaction. A record with no time takes the receipt time and is
    /// skipped when a receipt of the same content lies within the window. The timed records of a
    /// day are deduplicated as a batch whose key also covers where the untimed ones sat.
    fn write_log_days(
        &mut self,
        records: &[LogRecord],
        received_unix_nano: u64,
    ) -> Result<(), Error> {
        if self.connections.len() > MAX_CACHED_FILES {
            self.connections.clear();
        }
        let mut by_day: BTreeMap<String, Vec<&LogRecord>> = BTreeMap::new();
        for record in records {
            let time = if record.time_unix_nano == 0 {
                received_unix_nano
            } else {
                record.time_unix_nano
            };
            by_day.entry(day(time)).or_default().push(record);
        }
        for day in by_day.keys() {
            self.ensure_open(Signal::Logs, day)?;
        }
        let receipts = if records.iter().any(|record| record.time_unix_nano == 0) {
            Some(self.receipts(received_unix_nano)?)
        } else {
            None
        };

        let mut last_resource: Option<(Arc<[KeyValue]>, Vec<u8>)> = None;
        for (day, items) in &by_day {
            let Some(conn) = self.connections.get_mut(&(Signal::Logs, day.clone())) else {
                continue;
            };
            let mut tx = conn.transaction()?;
            let walked = if items.iter().any(|record| record.time_unix_nano != 0) {
                let mut savepoint = tx.savepoint()?;
                let (batch, missed) = walk_day(
                    &savepoint,
                    items,
                    received_unix_nano,
                    receipts.as_ref(),
                    &mut last_resource,
                )?;
                let new = savepoint.execute(
                    "INSERT OR IGNORE INTO batches(key) VALUES (?1)",
                    [batch.cast_signed()],
                )?;
                if new == 0 {
                    savepoint.rollback()?;
                }
                savepoint.commit()?;
                (new == 0).then_some(missed)
            } else {
                walk_day(
                    &tx,
                    items,
                    received_unix_nano,
                    receipts.as_ref(),
                    &mut last_resource,
                )?;
                None
            };
            // A retried day rolled back its timed rows and its new untimed ones. The untimed
            // ones are new for this window, so they are stored again after the rollback.
            if let (Some(missed), Some(receipts)) = (walked, receipts.as_ref()) {
                let mut rows = Rows {
                    statements: vec![tx.prepare(LOG_INSERT)?],
                    key: FNV_OFFSET,
                };
                for (record, key) in missed {
                    let resource = resource_of(&mut last_resource, &record.resource_attributes);
                    with_log_params(record, received_unix_nano, resource, |params| {
                        store_untimed(&tx, &mut rows, params, key, receipts)
                    })?;
                }
            }
            tx.commit()?;
        }
        Ok(())
    }

    pub(crate) fn append_metrics(&mut self, points: &[Point]) -> Result<(), Error> {
        self.write_days(
            Signal::Metrics,
            points,
            |point| (point.time_unix_nano, &point.resource_attributes),
            encode_sorted,
            |conn| {
                let layout = layout(conn)?.expect("ensure_open created every metrics table");
                let statements: &[&str] = match layout {
                    Layout::Bounds => &METRIC_INSERTS,
                    Layout::Inline => &METRIC_INSERTS_INLINE,
                    Layout::Rowid => &METRIC_INSERTS_ROWID,
                };
                Ok((statements, layout))
            },
            |rows, point, resource, layout| {
                let attributes = encode_sorted(&point.attributes);
                let (kind, monotonic, temporality) = series_parts(&point.value);
                let id = series_id(point, resource, &attributes);
                rows.execute(
                    0,
                    params![
                        id,
                        &*point.name,
                        &*point.unit,
                        kind,
                        monotonic,
                        temporality,
                        resource,
                        attributes,
                    ],
                )?;
                let (value, bounds) = value_to_sql(&point.value, layout != Layout::Bounds);
                let time = i64::try_from(point.time_unix_nano)?;
                let start = i64::try_from(point.start_time_unix_nano)?;
                let flags = i64::from(point.flags);
                if layout == Layout::Bounds {
                    if let Some(bounds) = &bounds {
                        rows.execute_unkeyed(2, params![bounds])?;
                    }
                    rows.execute(1, params![id, time, start, flags, value, bounds])?;
                } else {
                    rows.execute(1, params![id, time, start, flags, value])?;
                }
                Ok(())
            },
        )
    }

    pub(crate) fn append_traces(&mut self, spans: &[Span]) -> Result<(), Error> {
        self.write_days(
            Signal::Traces,
            spans,
            |span| (span.start_time_unix_nano, &span.resource_attributes),
            encode_attributes,
            |_| Ok((&[SPAN_INSERT], ())),
            |rows, span, resource, ()| {
                rows.execute(
                    0,
                    params![
                        span.trace_id,
                        span.span_id,
                        span.parent_span_id,
                        span.trace_state,
                        i64::from(span.flags),
                        span.name,
                        span.kind,
                        i64::try_from(span.start_time_unix_nano)?,
                        i64::try_from(span.end_time_unix_nano)?,
                        span.status_code,
                        span.status_message,
                        &*span.scope_name,
                        &*span.scope_version,
                        encode_attributes(&span.attributes),
                        resource,
                        encode_events(&span.events),
                        encode_links(&span.links),
                    ],
                )?;
                Ok(())
            },
        )
    }
}

#[cfg(test)]
mod tests;
