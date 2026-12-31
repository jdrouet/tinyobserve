//! Reads a day file for another store, without changing the file.

use std::fmt::Write;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, Row, params_from_iter};
use tinyobserve_telemetry::{DayIdentity, LogRecord, Point, Signal, Span};

use crate::Error;
use crate::codec::{FNV_OFFSET, fnv, read_point, read_record, read_span};
use crate::days::day_name;
use crate::files::{MAIN_EXT, SIDECAR_EXTS, owned_days};
use crate::read::{Layout, has_table, layout};
use crate::schema::SPAN_COLUMNS;

const PAGE_ROWS: usize = 4096;
pub(crate) const PAGE_BYTES: usize = 4 << 20;
/// The columns ahead of the key, in the order `read_point` takes them.
const POINT_COLUMNS: usize = 12;
/// The columns ahead of the key, in the order `read_record` takes them.
const LOG_COLUMNS: usize = 12;
/// The columns ahead of the key: `SPAN_COLUMNS`.
const SPAN_COLUMN_COUNT: usize = 17;

pub struct DayFile {
    pub day: u64,
    /// The files of the day that exist, the main file first.
    pub files: Vec<PathBuf>,
    pub bytes: u64,
}

/// The days of a signal with a main file, oldest first. A missing directory has none.
pub fn day_files(root: &Path, signal: Signal) -> Result<Vec<DayFile>, Error> {
    let days = owned_days(&root.join(signal.as_str()))?.into_iter();
    days.filter(|(_, owned)| owned.contains(&MAIN_EXT))
        .map(|(day, _)| day_file(root, signal, day))
        .collect()
}

/// The files of one day. A day without its main file is an error.
pub fn day_file(root: &Path, signal: Signal, day: u64) -> Result<DayFile, Error> {
    let dir = root.join(signal.as_str());
    let mut file = DayFile {
        day,
        files: Vec::new(),
        bytes: 0,
    };
    for ext in std::iter::once(MAIN_EXT).chain(SIDECAR_EXTS) {
        let path = dir.join(format!("{}.{ext}", day_name(day)));
        match fs::symlink_metadata(&path) {
            Ok(found) if found.is_file() => {
                file.bytes += found.len();
                file.files.push(path);
            }
            Ok(_) if ext == MAIN_EXT => return Err(refused(&path, "is not a regular file")),
            Ok(_) => {}
            Err(err) if ext != MAIN_EXT && err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(file)
}

/// The rows of one day, in pages, within one read transaction.
pub struct SqliteDay<T> {
    pub(crate) conn: Connection,
    table: &'static str,
    /// The column of a row's time.
    time: &'static str,
    /// Run before the first page.
    prepare: Option<&'static str>,
    /// The query of a page. `None` once there is nothing left to read.
    pub(crate) select: Option<String>,
    read: fn(&Row<'_>) -> Result<T, Error>,
    /// The columns ahead of the key.
    columns: usize,
    /// The key of the last row read.
    after: Vec<i64>,
}

/// The Points of one metrics day, in stored order.
pub type MetricDay = SqliteDay<Point>;

impl SqliteDay<Point> {
    pub fn open(root: &Path, day: u64) -> Result<Self, Error> {
        let conn = connect(root, Signal::Metrics, day)?;
        let layout = layout(&conn)?;
        let key_columns = if layout == Some(Layout::Rowid) { 1 } else { 3 };
        Ok(Self {
            select: layout.map(point_page_sql),
            conn,
            table: "points",
            time: "time",
            prepare: None,
            read: read_point,
            columns: POINT_COLUMNS,
            after: vec![i64::MIN; key_columns],
        })
    }
}

fn point_page_sql(layout: Layout) -> String {
    let (bounds, join, key, after) = match layout {
        Layout::Rowid => ("NULL", "", "p.rowid", "?1"),
        Layout::Inline => ("NULL", "", "p.series, p.time, p.seq", "?1, ?2, ?3"),
        Layout::Bounds => (
            "b.value",
            "LEFT JOIN bounds b ON b.id = p.bounds",
            "p.series, p.time, p.seq",
            "?1, ?2, ?3",
        ),
    };
    format!(
        "SELECT s.name, s.unit, s.kind, s.monotonic, s.temporality, s.resource_attributes,
            s.attributes, p.start_time, p.time, p.flags, p.value, {bounds}, {key}
         FROM points p CROSS JOIN series s ON s.id = p.series {join}
         WHERE ({key}) > ({after}) ORDER BY {key} LIMIT {PAGE_ROWS}"
    )
}

/// The records of one logs day, by time and then arrival.
pub type LogDay = SqliteDay<LogRecord>;

impl SqliteDay<LogRecord> {
    pub fn open(root: &Path, day: u64) -> Result<Self, Error> {
        let conn = connect(root, Signal::Logs, day)?;
        Ok(Self {
            select: has_table(&conn, "logs")?.then(log_page_sql),
            conn,
            table: "logs",
            time: "time",
            prepare: None,
            read: read_record,
            columns: LOG_COLUMNS,
            after: vec![i64::MIN; 2],
        })
    }
}

pub(crate) fn log_page_sql() -> String {
    let columns = "time, observed, severity_number, severity_text, scope_name, scope_version,
        body, attributes, resource_attributes, trace_id, span_id, flags";
    time_page_sql("logs", "time", columns)
}

// Two arms, so that the index seeks both keys: a row value comparison seeks only the time.
fn time_page_sql(table: &str, time: &str, columns: &str) -> String {
    format!(
        "SELECT {columns}, {time}, rowid FROM {table} WHERE {time} = ?1 AND rowid > ?2
         UNION ALL
         SELECT {columns}, {time}, rowid FROM {table} WHERE {time} > ?1
         ORDER BY {time}, rowid LIMIT {PAGE_ROWS}"
    )
}

/// The spans of one traces day, by start and then arrival.
pub type TraceDay = SqliteDay<Span>;

impl SqliteDay<Span> {
    pub fn open(root: &Path, day: u64) -> Result<Self, Error> {
        let conn = connect(root, Signal::Traces, day)?;
        let indexed = "SELECT EXISTS(SELECT 1 FROM sqlite_schema
            WHERE type = 'index' AND name = 'spans_start_time')";
        let mut prepare = None;
        let select = if !has_table(&conn, "spans")? {
            None
        } else if conn.query_row(indexed, [], |row| row.get(0))? {
            Some(time_page_sql("spans", "start_time", SPAN_COLUMNS))
        } else {
            prepare = Some(ORDER_SPANS);
            Some(ordered_span_page_sql())
        };
        Ok(Self {
            select,
            conn,
            table: "spans",
            time: "start_time",
            prepare,
            read: read_span,
            columns: SPAN_COLUMN_COUNT,
            after: vec![i64::MIN; 2],
        })
    }
}

// Built in memory, as the host may have no directory for temporary files. The rows of a page
// then follow in time: in arrival order, a merge would hold a part of every segment (ADR 0064).
const ORDER_SPANS: &str = "PRAGMA temp_store = MEMORY;
    CREATE TEMP TABLE ordered(start INTEGER, span INTEGER, PRIMARY KEY(start, span)) WITHOUT ROWID;
    INSERT INTO ordered SELECT start_time, rowid FROM spans;";

/// The page query of a file without the start time index.
fn ordered_span_page_sql() -> String {
    format!(
        "SELECT {SPAN_COLUMNS}, o.start, o.span
         FROM temp.ordered o CROSS JOIN spans s ON s.rowid = o.span
         WHERE (o.start, o.span) > (?1, ?2) ORDER BY o.start, o.span LIMIT {PAGE_ROWS}"
    )
}

impl<T> SqliteDay<T> {
    /// What tells this day from another. The rows are counted even when the layout is one that
    /// yields none.
    pub fn identity(&self) -> Result<DayIdentity, Error> {
        let (mut rows, mut oldest, mut newest) = (0, 0, 0);
        if has_table(&self.conn, self.table)? {
            // An index that lost an entry would hide the same row from the count and from the pages.
            let sql = format!(
                "SELECT count(*), ifnull(min({time}), 0), ifnull(max({time}), 0)
                 FROM {} NOT INDEXED",
                self.table,
                time = self.time
            );
            (rows, oldest, newest) = self.conn.query_row(&sql, [], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?;
        }
        // A file without the table holds no Batch key, like one with an empty table.
        let mut batch_keys = FNV_OFFSET;
        if has_table(&self.conn, "batches")? {
            let mut select = self.conn.prepare("SELECT key FROM batches ORDER BY key")?;
            let mut keys = select.query([])?;
            while let Some(row) = keys.next()? {
                batch_keys = fnv(batch_keys, &row.get::<_, i64>(0)?.to_le_bytes());
            }
        }
        // Batch keys fold 8 bytes each. After the receipts, their number and one odd byte: no
        // other split of the same numbers between keys and receipts folds the same bytes.
        if has_table(&self.conn, "receipts")? {
            let sql = "SELECT key, received FROM receipts ORDER BY key, received";
            let mut select = self.conn.prepare(sql)?;
            let mut receipts = select.query([])?;
            let mut count = 0_u64;
            while let Some(row) = receipts.next()? {
                for column in 0..2 {
                    batch_keys = fnv(batch_keys, &row.get::<_, i64>(column)?.to_le_bytes());
                }
                count += 1;
            }
            if count > 0 {
                batch_keys = fnv(fnv(batch_keys, &count.to_le_bytes()), &[1]);
            }
        }
        Ok(DayIdentity {
            rows: u64::try_from(rows)?,
            oldest_unix_nano: u64::try_from(oldest)?,
            newest_unix_nano: u64::try_from(newest)?,
            batch_keys,
        })
    }

    // ponytail: the attributes are decoded for every row, also those of one Series or
    // resource; cache the last ones if it shows up.
    fn page(&mut self) -> Result<Vec<T>, Error> {
        if let Some(sql) = self.prepare.take() {
            self.conn.execute_batch(sql)?;
        }
        let Some(select) = &self.select else {
            return Ok(Vec::new());
        };
        let mut select = self.conn.prepare(select)?;
        let mut rows = select.query(params_from_iter(&self.after))?;
        let (mut page, mut bytes) = (Vec::new(), 0);
        while bytes < PAGE_BYTES {
            let Some(row) = rows.next()? else {
                break;
            };
            page.push((self.read)(row)?);
            for column in 0..self.columns {
                if let ValueRef::Blob(data) | ValueRef::Text(data) = row.get_ref(column)? {
                    bytes += data.len();
                }
            }
            for (index, value) in self.after.iter_mut().enumerate() {
                *value = row.get(self.columns + index)?;
            }
        }
        Ok(page)
    }
}

impl<T> Iterator for SqliteDay<T> {
    type Item = Result<Vec<T>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let page = self.page();
        if !matches!(&page, Ok(rows) if !rows.is_empty()) {
            self.select = None;
        }
        match page {
            Ok(rows) if rows.is_empty() => None,
            page => Some(page),
        }
    }
}

/// A read-only connection inside a transaction, so that every read sees the same rows.
fn connect(root: &Path, signal: Signal, day: u64) -> Result<Connection, Error> {
    let main = root
        .join(signal.as_str())
        .join(format!("{}.{MAIN_EXT}", day_name(day)));
    let conn = Connection::open_with_flags(
        read_uri(&main)?,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    conn.execute_batch("BEGIN")?;
    Ok(conn)
}

// A plain read-only open creates or rewrites the sidecars. `immutable` creates nothing but
// ignores the WAL, so it is only for a day whose WAL holds nothing.
fn read_uri(main: &Path) -> Result<String, Error> {
    let has_data = holds_data(&main.with_extension("sqlite-wal"))?;
    // SQLite deletes the WAL of an empty main file, even on a read-only connection.
    if has_data && fs::metadata(main)?.len() == 0 {
        return Err(refused(main, "is empty and SQLite would delete its -wal"));
    }
    if holds_data(&main.with_extension("sqlite-journal"))? {
        return Err(refused(main, "has a -journal that would be ignored"));
    }
    let query = if !has_data {
        "?immutable=1"
    } else if main.with_extension("sqlite-shm").try_exists()? {
        "?readonly_shm=1"
    } else {
        ""
    };
    // After `file:`, a path that starts with `//` would be read as a host.
    let scheme = if main.is_absolute() {
        "file://"
    } else {
        "file:"
    };
    let mut uri = String::from(scheme);
    for &byte in main.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").expect("writing to a String cannot fail");
        }
    }
    uri.push_str(query);
    Ok(uri)
}

fn holds_data(path: &Path) -> Result<bool, Error> {
    match fs::metadata(path) {
        Ok(file) => Ok(file.len() > 0),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}

fn refused(main: &Path, why: &str) -> Error {
    std::io::Error::other(format!("{} {why}", main.display())).into()
}
