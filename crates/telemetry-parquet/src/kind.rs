//! What differs between the signals a store holds, with the state they work on. The module is
//! private, which seals `Kind`.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tinyobserve_telemetry::{DayIdentity, Signal};

use crate::Error;
#[cfg(test)]
use crate::Fault;
use crate::footer::Merged;

pub trait Kind: Clone + Default + Send + Sync + 'static {
    /// Names the folder of the store, and its messages.
    const SIGNAL: Signal;
    const SEGMENT_PAGE_ROWS: usize;
    const COMPACT_PAGE_ROWS: usize;
    /// A row group is cut at either limit.
    const GROUP_ROWS: usize;
    const GROUP_BYTES: usize;

    /// What one append takes.
    type Batch: Send + 'static;
    /// One WAL record: a Batch's part for one day.
    type Record: prost::Message + Default;
    /// What the current WAL of a day holds, for the next segment.
    type Buffer: Default + Send;
    /// What a day keeps of everything stored in it, to drop duplicates.
    type State: Default + Send;
    /// What the footer of a merged file takes from the `State`.
    type Footer;
    /// What reads keep of a file, as it never changes once written.
    type Probe: Default + Clone + Send;
    /// The bounds of a read.
    type Limits: Default + Send;

    /// Adds the footer of a segment or day file to `state`, and returns what it replaces.
    fn load(state: &mut Self::State, path: &Path) -> Result<Option<Merged>, Error>;

    /// Splits a Batch by day and passes each new part to `Inner::log`.
    fn append(inner: &mut Inner<Self>, batch: Self::Batch) -> Result<(), Error>;

    /// Returns the estimated bytes the buffer grew by.
    fn buffer(state: &mut Self::State, buffer: &mut Self::Buffer, record: Self::Record) -> usize;

    fn is_empty(buffer: &Self::Buffer) -> bool;

    /// Returns the file for the caller to sync.
    fn write_segment(
        buffer: &Self::Buffer,
        path: &Path,
        page_rows: usize,
        group_rows: usize,
        group_bytes: usize,
    ) -> Result<File, Error>;

    fn footer(state: &Self::State) -> Self::Footer;

    /// Writes the `inputs` of a day, in arrival order, to one file for the caller to sync.
    fn merge(
        inputs: &[(Option<u64>, PathBuf)],
        footer: &Self::Footer,
        merged: Merged,
        path: &Path,
        page_rows: usize,
        group_rows: usize,
        group_bytes: usize,
    ) -> Result<File, Error>;
}

#[derive(Default)]
pub struct Day<K: Kind> {
    pub(crate) state: K::State,
    /// Number of the current WAL, above every segment number and `through`.
    pub(crate) next: u64,
    /// The segments up to this number are in `D.parquet`; any still on disk is stale.
    pub(crate) through: Option<u64>,
    /// The converted `SQLite` day, as `D.parquet` records it.
    pub(crate) converted: Option<DayIdentity>,
    /// The segments that the last merged segment replaced: a failed merge leaves some on disk.
    pub(crate) replaced: Range<u64>,
    pub(crate) wal: Option<File>,
    pub(crate) buffer: K::Buffer,
    /// By segment number, `None` for `D.parquet`.
    pub(crate) probes: HashMap<Option<u64>, K::Probe>,
    /// Estimated size of the buffer.
    pub(crate) bytes: usize,
}

impl<K: Kind> Day<K> {
    pub(crate) fn buffer(&mut self, record: K::Record) {
        self.bytes += K::buffer(&mut self.state, &mut self.buffer, record);
    }
}

pub struct Inner<K: Kind> {
    pub(crate) dir: PathBuf,
    pub(crate) days: BTreeMap<String, Day<K>>,
    pub(crate) flush_bytes: usize,
    pub(crate) page_rows: usize,
    pub(crate) compact_page_rows: usize,
    pub(crate) group_rows: usize,
    pub(crate) group_bytes: usize,
    pub(crate) limits: K::Limits,
    /// Segments written since the store opened.
    pub(crate) flushes: u64,
    /// How long one read may take.
    pub(crate) deadline: Duration,
    pub(crate) failed: bool,
    #[cfg(test)]
    pub(crate) fault: Fault,
}
