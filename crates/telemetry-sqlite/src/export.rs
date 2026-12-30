//! Reads a metrics day file for another store, without changing the file.

use std::fmt::Write;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, params_from_iter};
use tinyobserve_telemetry::{Point, Signal};

use crate::Error;
use crate::codec::read_point;
use crate::days::day_name;
use crate::files::{MAIN_EXT, SIDECAR_EXTS, owned_days};
use crate::read::{Layout, has_table, layout};

const PAGE_ROWS: usize = 4096;
pub(crate) const PAGE_BYTES: usize = 4 << 20;
/// The columns ahead of the key, in the order `read_point` takes them.
const POINT_COLUMNS: usize = 12;

pub struct MetricDayFile {
    pub day: u64,
    /// The files of the day that exist, the main file first.
    pub files: Vec<PathBuf>,
    pub bytes: u64,
}

/// The metrics days with a main file, oldest first. A missing directory has none.
pub fn metric_day_files(root: &Path) -> Result<Vec<MetricDayFile>, Error> {
    let dir = root.join(Signal::Metrics.as_str());
    let days = owned_days(&dir)?.into_iter();
    days.filter(|(_, owned)| owned.contains(&MAIN_EXT))
        .map(|(day, _)| metric_day_file(root, day))
        .collect()
}

/// The files of one metrics day. A day without its main file is an error.
pub fn metric_day_file(root: &Path, day: u64) -> Result<MetricDayFile, Error> {
    let dir = root.join(Signal::Metrics.as_str());
    let mut file = MetricDayFile {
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

/// The Points of one metrics day, in stored order and in pages, within one read transaction.
pub struct MetricDay {
    conn: Connection,
    /// `None` once there is nothing left to read.
    layout: Option<Layout>,
    /// The key of the last row read.
    after: Vec<i64>,
}

impl MetricDay {
    pub fn open(root: &Path, day: u64) -> Result<Self, Error> {
        let main = root
            .join(Signal::Metrics.as_str())
            .join(format!("{}.{MAIN_EXT}", day_name(day)));
        let conn = Connection::open_with_flags(
            read_uri(&main)?,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        )?;
        conn.execute_batch("BEGIN")?;
        let layout = layout(&conn)?;
        let key_columns = if layout == Some(Layout::Rowid) { 1 } else { 3 };
        Ok(Self {
            conn,
            layout,
            after: vec![i64::MIN; key_columns],
        })
    }

    /// The rows of `points`, counted even when the layout is one that yields no Point.
    pub fn rows(&self) -> Result<u64, Error> {
        if !has_table(&self.conn, "points")? {
            return Ok(0);
        }
        let rows = self
            .conn
            .query_row("SELECT count(*) FROM points", [], |row| {
                row.get::<_, i64>(0)
            })?;
        Ok(u64::try_from(rows)?)
    }

    // ponytail: the attributes are decoded for every row; keep the last Series if it shows up.
    fn page(&mut self) -> Result<Vec<Point>, Error> {
        let Some(layout) = self.layout else {
            return Ok(Vec::new());
        };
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
        let mut select = self.conn.prepare(&format!(
            "SELECT s.name, s.unit, s.kind, s.monotonic, s.temporality, s.resource_attributes,
                s.attributes, p.start_time, p.time, p.flags, p.value, {bounds}, {key}
             FROM points p CROSS JOIN series s ON s.id = p.series {join}
             WHERE ({key}) > ({after}) ORDER BY {key} LIMIT {PAGE_ROWS}"
        ))?;
        let mut rows = select.query(params_from_iter(&self.after))?;
        let (mut page, mut bytes) = (Vec::new(), 0);
        while bytes < PAGE_BYTES {
            let Some(row) = rows.next()? else {
                break;
            };
            page.push(read_point(row)?);
            for column in [0, 1, 5, 6, 10, 11] {
                if let ValueRef::Blob(data) | ValueRef::Text(data) = row.get_ref(column)? {
                    bytes += data.len();
                }
            }
            for (index, value) in self.after.iter_mut().enumerate() {
                *value = row.get(POINT_COLUMNS + index)?;
            }
        }
        Ok(page)
    }
}

impl Iterator for MetricDay {
    type Item = Result<Vec<Point>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let page = self.page();
        if !matches!(&page, Ok(points) if !points.is_empty()) {
            self.layout = None;
        }
        match page {
            Ok(points) if points.is_empty() => None,
            page => Some(page),
        }
    }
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
