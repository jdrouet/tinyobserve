//! Experimental sink that writes metric points and log records to Parquet files,
//! optionally behind a write-ahead log.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use parquet::{
    basic::{Compression, Encoding, ZstdLevel},
    column::{
        page::{CompressedPage, PageWriteSpec, PageWriter},
        writer::{ColumnCloseResult, ColumnWriter, get_column_writer},
    },
    file::{
        properties::{EnabledStatistics, WriterProperties, WriterPropertiesPtr},
        writer::{SerializedFileWriter, SerializedPageWriter, TrackedWrite},
    },
    schema::{
        parser::parse_message_type,
        types::{ColumnPath, SchemaDescPtr, SchemaDescriptor, Type},
    },
};
use prost::Message;
use tinyobserve_telemetry::{self as telemetry, LogRecord, Point};
use tokio::sync::oneshot;

mod rows;
mod table;

use rows::{log_row, metric_row};
use table::{LogTable, MetricTable, Table};

// Mirrors the SQLite adapter, so the ingest in-flight limit never overruns it.
const QUEUE_DEPTH: usize = 4;
// Rows held raw in memory before they are encoded into compressed pages.
const BATCH_ROWS: usize = 8_192;
const ROW_GROUP_ROWS: usize = 131_072;
const FILE_ROWS: usize = 1_048_576;
const FILE_AGE: Duration = Duration::from_mins(1);
const TICK: Duration = Duration::from_secs(1);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Parquet(#[from] parquet::errors::ParquetError),
    #[error(transparent)]
    Encode(#[from] prost::EncodeError),
}

type Reply = oneshot::Sender<Result<(), Error>>;

enum Job {
    Metrics(Vec<rows::MetricRow>, Reply),
    Logs(Vec<rows::LogRow>, Reply),
    Flush(Reply),
    Stop,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

type Sink = Arc<Mutex<TrackedWrite<Vec<u8>>>>;

/// Lets a column writer own its in-memory chunk, so open row groups can outlive one job.
struct Pages(Sink);

impl PageWriter for Pages {
    fn write_page(&mut self, page: CompressedPage) -> parquet::errors::Result<PageWriteSpec> {
        SerializedPageWriter::new(&mut lock(&self.0)).write_page(page)
    }

    fn close(&mut self) -> parquet::errors::Result<()> {
        SerializedPageWriter::new(&mut lock(&self.0)).close()
    }
}

type Chunks = Vec<(Vec<u8>, ColumnCloseResult)>;

/// A row group being filled: compressed column chunks held in memory.
struct Group {
    sinks: Vec<Sink>,
    writers: Vec<ColumnWriter<'static>>,
    rows: usize,
}

impl Group {
    fn open(schema: &SchemaDescriptor, props: &WriterPropertiesPtr) -> Self {
        let sinks: Vec<Sink> = (0..schema.num_columns())
            .map(|_| Arc::new(Mutex::new(TrackedWrite::new(Vec::new()))))
            .collect();
        let writers = sinks
            .iter()
            .zip(schema.columns())
            .map(|(sink, descr)| {
                get_column_writer(
                    descr.clone(),
                    props.clone(),
                    Box::new(Pages(Arc::clone(sink))),
                )
            })
            .collect();
        Self {
            sinks,
            writers,
            rows: 0,
        }
    }

    fn close(self) -> Result<Chunks, Error> {
        let closed = self
            .writers
            .into_iter()
            .map(ColumnWriter::close)
            .collect::<parquet::errors::Result<Vec<_>>>()?;
        self.sinks
            .into_iter()
            .zip(closed)
            .map(|(sink, close)| {
                let written = std::mem::replace(&mut *lock(&sink), TrackedWrite::new(Vec::new()));
                Ok((written.into_inner()?, close))
            })
            .collect()
    }
}

/// One signal: buffered rows, closed row groups waiting for their file, and an optional log.
struct Stream<T: Table> {
    dir: PathBuf,
    wal: Option<File>,
    table: T,
    pending: usize,
    group: Option<Group>,
    groups: Vec<Chunks>,
    rows: usize,
    first_row: Option<Instant>,
    root: Arc<Type>,
    schema: SchemaDescPtr,
    props: WriterPropertiesPtr,
}

impl<T: Table> Stream<T> {
    fn open(root: &Path, name: &str, wal: bool) -> Result<Self, Error> {
        let dir = root.join(name);
        fs::create_dir_all(&dir)?;
        // ponytail: replay is skipped, a crash loses the log's rows; add replay before real use.
        let wal = if wal {
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(root.join(format!("{name}.wal")))?;
            file.set_len(0)?;
            file.sync_data()?;
            Some(file)
        } else {
            None
        };
        let mut props = WriterProperties::builder()
            .set_compression(Compression::ZSTD(ZstdLevel::try_new(3)?))
            .set_statistics_enabled(EnabledStatistics::Page);
        for col in T::DELTA {
            props = props
                .set_column_dictionary_enabled(ColumnPath::from(*col), false)
                .set_column_encoding(ColumnPath::from(*col), Encoding::DELTA_BINARY_PACKED);
        }
        for col in T::SPLIT {
            props = props
                .set_column_dictionary_enabled(ColumnPath::from(*col), false)
                .set_column_encoding(ColumnPath::from(*col), Encoding::BYTE_STREAM_SPLIT);
        }
        let root = Arc::new(parse_message_type(T::SCHEMA)?);
        Ok(Self {
            dir,
            wal,
            table: T::default(),
            pending: 0,
            group: None,
            groups: Vec::new(),
            rows: 0,
            first_row: None,
            schema: Arc::new(SchemaDescriptor::new(Arc::clone(&root))),
            root,
            props: Arc::new(props.build()),
        })
    }

    fn append(&mut self, rows: Vec<T::Row>) -> Result<(), Error> {
        if let Some(wal) = &mut self.wal {
            let mut entries = Vec::new();
            for row in &rows {
                row.encode_length_delimited(&mut entries)?;
            }
            wal.write_all(&entries)?;
            wal.sync_data()?;
        }
        // ponytail: no per-Batch dedup (ADR 0016); a retried Batch is stored twice.
        // ponytail: rows stay unsorted, compaction would sort them.
        for row in rows {
            self.first_row.get_or_insert_with(Instant::now);
            self.table.push(row);
            self.pending += 1;
            self.rows += 1;
            if self.pending == BATCH_ROWS {
                self.encode()?;
            }
        }
        self.flush_if_due()
    }

    /// Encodes the buffered rows into the open row group, closing the group when it is full.
    fn encode(&mut self) -> Result<(), Error> {
        if self.pending == 0 {
            return Ok(());
        }
        let group = self
            .group
            .get_or_insert_with(|| Group::open(&self.schema, &self.props));
        self.table.write(&mut group.writers)?;
        group.rows += self.pending;
        self.pending = 0;
        if group.rows >= ROW_GROUP_ROWS
            && let Some(full) = self.group.take()
        {
            self.groups.push(full.close()?);
        }
        Ok(())
    }

    fn flush_if_due(&mut self) -> Result<(), Error> {
        if self.rows >= FILE_ROWS || self.first_row.is_some_and(|at| at.elapsed() >= FILE_AGE) {
            self.flush()?;
        }
        Ok(())
    }

    /// Writes everything buffered as one file, durably, then empties the log.
    fn flush(&mut self) -> Result<(), Error> {
        if self.rows == 0 {
            return Ok(());
        }
        self.encode()?;
        if let Some(open) = self.group.take() {
            self.groups.push(open.close()?);
        }
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let tmp = self.dir.join(format!("{nanos}.parquet.tmp"));
        let mut writer = SerializedFileWriter::new(
            File::create(&tmp)?,
            Arc::clone(&self.root),
            self.props.clone(),
        )?;
        for chunks in std::mem::take(&mut self.groups) {
            let mut group = writer.next_row_group()?;
            for (bytes, close) in chunks {
                group.append_column(&Bytes::from(bytes), close)?;
            }
            group.close()?;
        }
        writer.into_inner()?.sync_all()?;
        fs::rename(&tmp, self.dir.join(format!("{nanos}.parquet")))?;
        File::open(&self.dir)?.sync_all()?;
        self.rows = 0;
        self.first_row = None;
        if let Some(wal) = &self.wal {
            wal.set_len(0)?;
            wal.sync_data()?;
        }
        Ok(())
    }
}

fn run(
    jobs: &std::sync::mpsc::Receiver<Job>,
    metrics: &mut Stream<MetricTable>,
    logs: &mut Stream<LogTable>,
) {
    loop {
        match jobs.recv_timeout(TICK) {
            Ok(Job::Metrics(rows, reply)) => {
                let _ = reply.send(metrics.append(rows));
            }
            Ok(Job::Logs(rows, reply)) => {
                let _ = reply.send(logs.append(rows));
            }
            Ok(Job::Flush(reply)) => {
                let _ = reply.send(metrics.flush().and_then(|()| logs.flush()));
            }
            Ok(Job::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if let Err(err) = metrics.flush_if_due().and_then(|()| logs.flush_if_due()) {
            eprintln!("parquet flush failed: {err}");
        }
    }
}

/// Appends metric points and log records to Parquet files under `<data dir>/parquet`.
pub struct ParquetSink {
    jobs: SyncSender<Job>,
    thread: Option<JoinHandle<()>>,
}

impl ParquetSink {
    /// With `wal`, an append resolves only after its rows are in a synced write-ahead log.
    pub fn start(data_dir: &Path, wal: bool) -> Result<Self, Error> {
        let root = data_dir.join("parquet");
        let mut metrics = Stream::<MetricTable>::open(&root, "metrics", wal)?;
        let mut logs = Stream::<LogTable>::open(&root, "logs", wal)?;
        let (jobs, queue) = sync_channel(QUEUE_DEPTH);
        let thread = thread::Builder::new()
            .name("parquet-writer".into())
            .spawn(move || {
                run(&queue, &mut metrics, &mut logs);
                if let Err(err) = metrics.flush().and_then(|()| logs.flush()) {
                    eprintln!("parquet final flush failed: {err}");
                }
            })?;
        Ok(Self {
            jobs,
            thread: Some(thread),
        })
    }

    async fn submit(&self, job: impl FnOnce(Reply) -> Job) -> Result<(), telemetry::Error> {
        let (reply, done) = oneshot::channel();
        self.jobs
            .try_send(job(reply))
            .map_err(|_| telemetry::Error::StorageUnavailable)?;
        match done.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(telemetry::Error::WriteFailed(err.into())),
            Err(_) => Err(telemetry::Error::WriteFailed("writer stopped".into())),
        }
    }

    pub async fn append_metrics(&self, points: Vec<Point>) -> Result<(), telemetry::Error> {
        let rows = points.iter().map(metric_row).collect();
        self.submit(|reply| Job::Metrics(rows, reply)).await
    }

    pub async fn append_logs(
        &self,
        records: Vec<LogRecord>,
        received_unix_nano: u64,
    ) -> Result<(), telemetry::Error> {
        let rows = records
            .iter()
            .map(|record| log_row(record, received_unix_nano))
            .collect();
        self.submit(|reply| Job::Logs(rows, reply)).await
    }

    /// Writes every buffered row to files now, blocking.
    pub fn flush(&self) -> Result<(), Error> {
        let (reply, done) = oneshot::channel();
        self.jobs
            .send(Job::Flush(reply))
            .map_err(|_| std::io::Error::other("writer stopped"))?;
        done.blocking_recv()
            .map_err(|_| std::io::Error::other("writer stopped"))?
    }
}

impl Drop for ParquetSink {
    fn drop(&mut self) {
        let _ = self.jobs.send(Job::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parquet::file::reader::{FileReader, SerializedFileReader};
    use tinyobserve_telemetry::{
        AnyValue, Buckets, Histogram, KeyValue, Number, PointValue, Summary, Temporality,
    };

    use super::*;

    fn point(name: &str, value: PointValue) -> Point {
        Point {
            name: name.into(),
            unit: "1".into(),
            resource_attributes: Arc::from(vec![KeyValue {
                key: "service.name".into(),
                value: Some(AnyValue::String("api".into())),
            }]),
            attributes: vec![],
            start_time_unix_nano: 1,
            time_unix_nano: 2,
            flags: 0,
            value,
        }
    }

    fn log(time: u64) -> LogRecord {
        LogRecord {
            time_unix_nano: time,
            observed_time_unix_nano: 5,
            severity_number: 9,
            severity_text: "INFO".into(),
            body: Some(AnyValue::String("hello".into())),
            attributes: vec![],
            resource_attributes: Arc::from(vec![]),
            scope_name: "scope".into(),
            scope_version: "1".into(),
            trace_id: vec![],
            span_id: vec![],
            flags: 0,
        }
    }

    fn parquet_rows(dir: &Path) -> i64 {
        fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "parquet"))
            .map(|path| {
                let reader = SerializedFileReader::new(File::open(path).unwrap()).unwrap();
                reader.metadata().file_metadata().num_rows()
            })
            .sum()
    }

    fn round_trip(wal: bool) {
        let dir =
            std::env::temp_dir().join(format!("tinyobserve-parquet-{}-{wal}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let sink = ParquetSink::start(&dir, wal).unwrap();
        let histogram = Histogram {
            count: 3,
            sum: Some(4.5),
            min: Some(0.5),
            max: Some(2.0),
            buckets: Buckets::new("h", vec![1, 2], vec![1.0]).unwrap(),
        };
        let points = vec![
            point("g", PointValue::Gauge(Number::Double(1.5))),
            point(
                "s",
                PointValue::Sum {
                    value: Number::Int(7),
                    monotonic: true,
                    temporality: Temporality::Cumulative,
                },
            ),
            point(
                "h",
                PointValue::Histogram {
                    histogram,
                    temporality: Temporality::Delta,
                },
            ),
            point(
                "q",
                PointValue::Summary(Summary {
                    count: 1,
                    sum: 2.0,
                    quantiles: vec![(0.5, 1.0)],
                }),
            ),
        ];
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            sink.append_metrics(points).await.unwrap();
            sink.append_logs(vec![log(0), log(10)], 99).await.unwrap();
        });
        let wal_len = |name| fs::metadata(dir.join(format!("parquet/{name}.wal"))).map(|m| m.len());
        if wal {
            assert!(wal_len("metrics").unwrap() > 0);
            assert!(wal_len("logs").unwrap() > 0);
        }
        sink.flush().unwrap();
        assert_eq!(parquet_rows(&dir.join("parquet/metrics")), 4);
        assert_eq!(parquet_rows(&dir.join("parquet/logs")), 2);
        if wal {
            assert_eq!(wal_len("metrics").unwrap(), 0);
            assert_eq!(wal_len("logs").unwrap(), 0);
        }
        drop(sink);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rows_reach_parquet_files_without_a_log() {
        round_trip(false);
    }

    #[test]
    fn rows_reach_parquet_files_and_empty_the_log() {
        round_trip(true);
    }
}
