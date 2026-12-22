use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod logs;
mod metrics;
mod traces;

pub(crate) const NANOS: u64 = 1_000_000_000;
pub(crate) const WINDOW_SECONDS: u64 = 60;
const DEFAULT_START: u64 = 1_796_860_800;
// Keeps every time inside i64 nanoseconds, a day of run included.
const MAX_START: u64 = 9_223_285_636;
const USAGE: &str = "usage: tinyobserve-dataset-gen --out DIR [--seed N] [--size day|6h|small] [--start UNIX_SECONDS]";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Day,
    SixHours,
    Small,
}

impl Size {
    #[must_use]
    pub fn minutes(self) -> u64 {
        match self {
            Self::Day => 1440,
            Self::SixHours => 360,
            Self::Small => 15,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Opts {
    out: PathBuf,
    seed: u64,
    size: Size,
    start: u64,
}

#[derive(Debug)]
enum Failure {
    Usage(String),
    Io(String),
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

/// splitmix64: integer-only, so the same seed gives the same bytes on every platform.
pub struct Rng(u64);

impl Rng {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below_u64(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    pub(crate) fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.below_u64(n as u64)).expect("below n fits usize")
    }

    /// Uniform in [0, 1), built from the top 53 bits.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / 9_007_199_254_740_992.0
    }

    pub(crate) fn hex(&mut self, len: usize) -> String {
        let mut out = String::with_capacity(len + 16);
        while out.len() < len {
            out.extend(format!("{:016x}", self.next_u64()).chars());
        }
        out.truncate(len);
        out
    }

    /// A random ID of `len` bytes that is never all zero.
    pub(crate) fn id(&mut self, len: usize) -> Vec<u8> {
        let mut bytes: Vec<u8> = std::iter::from_fn(|| Some(self.next_u64().to_le_bytes()))
            .flatten()
            .take(len)
            .collect();
        bytes[len - 1] |= 1;
        bytes
    }

    pub(crate) fn pick<'a, T>(&mut self, items: &'a [(T, u32)]) -> &'a T {
        let mut left = self.below_u64(items.iter().map(|(_, w)| u64::from(*w)).sum());
        &items
            .iter()
            .find(|(_, w)| {
                let w = u64::from(*w);
                let hit = left < w;
                left -= w.min(left);
                hit
            })
            .expect("weights sum to the total")
            .0
    }
}

fn next_value(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next().ok_or_else(|| format!("{flag} needs a value"))
}

fn number(flag: &str, value: &str) -> Result<u64, String> {
    value
        .parse()
        .map_err(|_| format!("{flag} needs a whole number, got {value}"))
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Opts, String> {
    let mut out = None;
    let mut seed = 1;
    let mut size = Size::Day;
    let mut start = DEFAULT_START;
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--out" => out = Some(PathBuf::from(next_value(&mut args, &flag)?)),
            "--seed" => seed = number(&flag, &next_value(&mut args, &flag)?)?,
            "--size" => {
                size = match next_value(&mut args, &flag)?.as_str() {
                    "day" => Size::Day,
                    "6h" => Size::SixHours,
                    "small" => Size::Small,
                    other => return Err(format!("--size is day, 6h or small, got {other}")),
                };
            }
            "--start" => {
                start = number(&flag, &next_value(&mut args, &flag)?)?;
                if start > MAX_START {
                    return Err(format!("--start is at most {MAX_START}"));
                }
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let out = out.ok_or("--out is required")?;
    Ok(Opts {
        out,
        seed,
        size,
        start,
    })
}

fn percent(part: u64, total: u64) -> f64 {
    part as f64 * 100.0 / total as f64
}

fn per_day(total: u64, size: Size) -> u64 {
    total * 1440 / size.minutes()
}

fn print_summary(
    stdout: &mut impl Write,
    size: Size,
    metrics: &metrics::Tally,
    logs: &logs::Tally,
    traces: &traces::Tally,
) -> std::io::Result<()> {
    let total: u64 = metrics.series.iter().sum();
    let kinds: Vec<String> = metrics::KIND_NAMES
        .iter()
        .zip(metrics.series)
        .map(|(name, n)| format!("{name} {n} {:.1}%", percent(n, total)))
        .collect();
    let minutes = size.minutes();
    let (logs_per_day, spans_per_day) = (per_day(logs.records, size), per_day(traces.spans, size));
    let share = |part| percent(part, logs.records);
    let (info, unset, warn, traefik) = (
        share(logs.info),
        share(logs.unset),
        share(logs.warn),
        share(logs.traefik),
    );
    let lines = [
        format!("series {total} ({})", kinds.join(", ")),
        format!("points {} over {minutes} minutes", metrics.points),
        format!("metrics bytes {}", metrics.bytes),
        format!(
            "logs {} over {minutes} minutes, {logs_per_day} per day \
             (info {info:.1}%, unset {unset:.1}%, warn {warn:.1}%; traefik {traefik:.1}%)",
            logs.records
        ),
        format!("logs bytes {}", logs.bytes),
        format!(
            "spans {} in {} traces over {minutes} minutes, {spans_per_day} per day",
            traces.spans, traces.traces
        ),
        format!("traces bytes {}", traces.bytes),
    ];
    writeln!(stdout, "{}", lines.join("\n"))
}

fn ensure_empty(out: &Path) -> Result<(), Failure> {
    match fs::read_dir(out) {
        Ok(mut entries) => match entries.next().transpose() {
            Ok(None) => Ok(()),
            Ok(Some(_)) => Err(Failure::Usage(format!("{} is not empty", out.display()))),
            Err(e) => Err(Failure::Io(format!("{}: {e}", out.display()))),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Failure::Io(format!("{}: {e}", out.display()))),
    }
}

// Creating each directory without `_all` makes a competing run fail instead of overwriting.
fn claim(out: &Path) -> Result<(), Failure> {
    fs::create_dir_all(out).map_err(|e| Failure::Io(format!("{}: {e}", out.display())))?;
    for sub in ["metrics", "logs", "traces"] {
        let dir = out.join(sub);
        fs::create_dir(&dir).map_err(|e| match e.kind() {
            ErrorKind::AlreadyExists => Failure::Usage(format!("{} already exists", dir.display())),
            _ => Failure::Io(format!("{}: {e}", dir.display())),
        })?;
    }
    Ok(())
}

fn run(args: impl Iterator<Item = String>, stdout: &mut impl Write) -> Result<(), Failure> {
    let opts = parse(args).map_err(Failure::Usage)?;
    ensure_empty(&opts.out)?;
    claim(&opts.out)?;
    let mut root = Rng::new(opts.seed);
    let metrics = metrics::generate(
        &opts.out.join("metrics"),
        Rng::new(root.next_u64()),
        opts.size,
        opts.start,
    )?;
    let logs = logs::generate(
        &opts.out.join("logs"),
        Rng::new(root.next_u64()),
        opts.size,
        opts.start,
    )?;
    let traces = traces::generate(
        &opts.out.join("traces"),
        Rng::new(root.next_u64()),
        opts.size,
        opts.start,
    )?;
    print_summary(stdout, opts.size, &metrics, &logs, &traces)?;
    Ok(())
}

fn exit_status(result: Result<(), Failure>, stderr: &mut impl Write) -> u8 {
    match result {
        Ok(()) => 0,
        Err(Failure::Usage(message)) => {
            let _ = writeln!(stderr, "{message}\n{USAGE}");
            2
        }
        Err(Failure::Io(message)) => {
            let _ = writeln!(stderr, "{message}");
            1
        }
    }
}

fn main() -> ExitCode {
    let result = run(std::env::args().skip(1), &mut std::io::stdout());
    ExitCode::from(exit_status(result, &mut std::io::stderr()))
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    use prost::Message;
    use tinyobserve_telemetry_otlp::{
        AnyValue, ExportLogsServiceRequest, ExportMetricsServiceRequest, ExportTraceServiceRequest,
        KeyValue, MAX_BODY_BYTES, any_value, decode, decode_metrics, decode_traces, into_points,
        into_records, into_spans, metric,
    };

    use super::*;
    use crate::metrics::{Catalogue, KIND_NAMES};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(test: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("dataset-gen-{}-{test}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn args(list: &[&str]) -> std::vec::IntoIter<String> {
        list.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .into_iter()
    }

    fn generate(dir: &Path, seed: u64, start: u64) -> String {
        let (seed, start) = (seed.to_string(), start.to_string());
        let mut stdout = Vec::new();
        let list = [
            "--out",
            dir.to_str().unwrap(),
            "--size",
            "small",
            "--seed",
            &seed,
            "--start",
            &start,
        ];
        run(args(&list), &mut stdout).unwrap();
        String::from_utf8(stdout).unwrap()
    }

    fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut found = Vec::new();
        for sub in fs::read_dir(dir).unwrap() {
            let sub = sub.unwrap().path();
            for file in fs::read_dir(&sub).unwrap() {
                let file = file.unwrap().path();
                let name = format!(
                    "{}/{}",
                    sub.file_name().unwrap().to_str().unwrap(),
                    file.file_name().unwrap().to_str().unwrap()
                );
                found.push((name, fs::read(&file).unwrap()));
            }
        }
        found.sort();
        found
    }

    fn files_in(dir: &Path, sub: &str) -> Vec<(String, Vec<u8>)> {
        let prefix = format!("{sub}/");
        let mut found = files(dir);
        found.retain(|(name, _)| name.starts_with(&prefix));
        found
    }

    fn requests(dir: &Path) -> Vec<(usize, ExportMetricsServiceRequest)> {
        files_in(dir, "metrics")
            .into_iter()
            .map(|(_, bytes)| {
                (
                    bytes.len(),
                    decode_metrics(&bytes, false).expect("file decodes within ingest limits"),
                )
            })
            .collect()
    }

    fn text(attributes: &[KeyValue], key: &str) -> String {
        attributes
            .iter()
            .find(|kv| kv.key == key)
            .and_then(|kv| match &kv.value {
                Some(AnyValue {
                    value: Some(any_value::Value::StringValue(s)),
                }) => Some(s.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    type SeriesKey = (Vec<u8>, String, Vec<u8>);

    /// Each Series in a request with its kind index, host and environment.
    fn series_of(
        request: &ExportMetricsServiceRequest,
    ) -> Vec<(SeriesKey, (usize, String, String))> {
        let mut found = Vec::new();
        for rm in &request.resource_metrics {
            let resource = rm.resource.clone().unwrap_or_default();
            let host = text(&resource.attributes, "host.name");
            let env = text(&resource.attributes, "deployment.environment");
            for m in rm.scope_metrics.iter().flat_map(|s| &s.metrics) {
                let (kind, attributes): (usize, Vec<&Vec<KeyValue>>) =
                    match m.data.as_ref().unwrap() {
                        metric::Data::Gauge(g) => {
                            (2, g.data_points.iter().map(|p| &p.attributes).collect())
                        }
                        metric::Data::Sum(s) => (
                            usize::from(!s.is_monotonic),
                            s.data_points.iter().map(|p| &p.attributes).collect(),
                        ),
                        metric::Data::Histogram(h) => {
                            (3, h.data_points.iter().map(|p| &p.attributes).collect())
                        }
                        metric::Data::Summary(s) => {
                            (4, s.data_points.iter().map(|p| &p.attributes).collect())
                        }
                        metric::Data::ExponentialHistogram(_) => unreachable!(),
                    };
                for attributes in attributes {
                    let encoded = attributes.iter().flat_map(Message::encode_to_vec).collect();
                    found.push((
                        (resource.encode_to_vec(), m.name.clone(), encoded),
                        (kind, host.clone(), env.clone()),
                    ));
                }
            }
        }
        found
    }

    #[test]
    fn same_seed_and_size_write_identical_bytes() {
        let (a, b, c) = (
            TempDir::new("same-a"),
            TempDir::new("same-b"),
            TempDir::new("same-c"),
        );
        generate(&a.0, 1, DEFAULT_START);
        generate(&b.0, 1, DEFAULT_START);
        generate(&c.0, 2, DEFAULT_START);
        assert_eq!(files(&a.0), files(&b.0));
        for (sub, count) in [("metrics", 30), ("logs", 15), ("traces", 15)] {
            assert_eq!(files_in(&a.0, sub).len(), count, "{sub} files");
            assert_ne!(files_in(&a.0, sub), files_in(&c.0, sub), "{sub} seed 2");
        }
    }

    #[test]
    fn start_never_shifts_the_generated_values() {
        let (a, b) = (TempDir::new("start-a"), TempDir::new("start-b"));
        let (start_a, start_b) = (1_000_000, 2_000_000);
        generate(&a.0, 1, start_a);
        generate(&b.0, 1, start_b);
        let shift = |mut request: ExportMetricsServiceRequest, start: u64| {
            let nanos = start * 1_000_000_000;
            for data in request
                .resource_metrics
                .iter_mut()
                .flat_map(|r| r.scope_metrics.iter_mut())
                .flat_map(|s| s.metrics.iter_mut())
                .filter_map(|m| m.data.as_mut())
            {
                match data {
                    metric::Data::Gauge(g) => g.data_points.iter_mut().for_each(|p| {
                        p.start_time_unix_nano -= nanos;
                        p.time_unix_nano -= nanos;
                    }),
                    metric::Data::Sum(s) => s.data_points.iter_mut().for_each(|p| {
                        p.start_time_unix_nano -= nanos;
                        p.time_unix_nano -= nanos;
                    }),
                    metric::Data::Histogram(h) => h.data_points.iter_mut().for_each(|p| {
                        p.start_time_unix_nano -= nanos;
                        p.time_unix_nano -= nanos;
                    }),
                    metric::Data::Summary(s) => s.data_points.iter_mut().for_each(|p| {
                        p.start_time_unix_nano -= nanos;
                        p.time_unix_nano -= nanos;
                    }),
                    metric::Data::ExponentialHistogram(_) => unreachable!(),
                }
            }
            request
        };
        let left = requests(&a.0);
        let right = requests(&b.0);
        assert_eq!(left.len(), right.len());
        for ((_, l), (_, r)) in left.into_iter().zip(right) {
            assert_eq!(shift(l, start_a), shift(r, start_b));
        }
    }

    #[test]
    fn start_never_shifts_the_generated_logs_and_traces() {
        let (a, b) = (TempDir::new("start-logs-a"), TempDir::new("start-logs-b"));
        let (start_a, start_b) = (1_000_000, 2_000_000);
        generate(&a.0, 1, start_a);
        generate(&b.0, 1, start_b);
        let shift_logs = |bytes: &[u8], start: u64| {
            let nanos = start * NANOS;
            let mut request = decode(bytes, false).unwrap();
            for record in request
                .resource_logs
                .iter_mut()
                .flat_map(|r| r.scope_logs.iter_mut())
                .flat_map(|s| s.log_records.iter_mut())
            {
                record.time_unix_nano -= nanos;
                record.observed_time_unix_nano -= nanos;
            }
            request
        };
        let shift_traces = |bytes: &[u8], start: u64| {
            let nanos = start * NANOS;
            let mut request = decode_traces(bytes, false).unwrap();
            for span in request
                .resource_spans
                .iter_mut()
                .flat_map(|r| r.scope_spans.iter_mut())
                .flat_map(|s| s.spans.iter_mut())
            {
                span.start_time_unix_nano -= nanos;
                span.end_time_unix_nano -= nanos;
                for event in &mut span.events {
                    event.time_unix_nano -= nanos;
                }
            }
            request
        };
        let (logs_a, logs_b) = (files_in(&a.0, "logs"), files_in(&b.0, "logs"));
        assert_eq!((logs_a.len(), logs_b.len()), (15, 15));
        let logs = logs_a.into_iter().zip(logs_b);
        for ((_, l), (_, r)) in logs {
            assert_eq!(shift_logs(&l, start_a), shift_logs(&r, start_b));
        }
        let (traces_a, traces_b) = (files_in(&a.0, "traces"), files_in(&b.0, "traces"));
        assert_eq!((traces_a.len(), traces_b.len()), (15, 15));
        let traces = traces_a.into_iter().zip(traces_b);
        for ((_, l), (_, r)) in traces {
            assert_eq!(shift_traces(&l, start_a), shift_traces(&r, start_b));
        }
    }

    #[test]
    fn every_generated_time_lies_inside_the_run() {
        let dir = TempDir::new("times");
        let start = 5_000_000;
        generate(&dir.0, 1, start);
        let (low, high) = (start * NANOS, (start + Size::Small.minutes() * 60) * NANOS);
        let inside = |time: u64| (low..high).contains(&time);
        let mut seen = 0;
        for (_, request) in requests(&dir.0) {
            for point in into_points(request).unwrap().0 {
                assert!(inside(point.start_time_unix_nano) && inside(point.time_unix_nano));
                seen += 1;
            }
        }
        for (_, bytes) in files_in(&dir.0, "logs") {
            for record in into_records(decode(&bytes, false).unwrap()).unwrap() {
                assert!(inside(record.time_unix_nano) && inside(record.observed_time_unix_nano));
                seen += 1;
            }
        }
        for (_, bytes) in files_in(&dir.0, "traces") {
            for span in into_spans(decode_traces(&bytes, false).unwrap()).unwrap().0 {
                assert!(inside(span.start_time_unix_nano) && inside(span.end_time_unix_nano));
                assert!(span.events.iter().all(|e| inside(e.time_unix_nano)));
                seen += 1;
            }
        }
        assert!(seen > 100_000);
    }

    #[test]
    fn a_run_from_time_zero_never_emits_a_zero_timestamp() {
        let dir = TempDir::new("zero-start");
        generate(&dir.0, 18_152_459_292_015_899_259, 0);
        let mut records = 0;
        for (_, bytes) in files_in(&dir.0, "logs") {
            for record in into_records(decode(&bytes, false).unwrap()).unwrap() {
                assert!(record.time_unix_nano > 0 && record.observed_time_unix_nano > 0);
                records += 1;
            }
        }
        assert_eq!(records, 19 * 15);
    }

    #[test]
    fn a_trace_run_from_time_zero_never_emits_a_zero_span_time() {
        let dir = TempDir::new("zero-start-traces");
        generate(&dir.0, 13_430_787_464_181_920_106, 0);
        let mut spans = 0;
        for (_, bytes) in files_in(&dir.0, "traces") {
            for span in into_spans(decode_traces(&bytes, false).unwrap()).unwrap().0 {
                assert!(span.start_time_unix_nano > 0 && span.end_time_unix_nano > 0);
                assert!(span.events.iter().all(|e| e.time_unix_nano > 0));
                spans += 1;
            }
        }
        assert_eq!(spans, 370 * 15);
    }

    #[test]
    fn a_metric_run_from_time_zero_clamps_only_cumulative_starts() {
        let dir = TempDir::new("zero-start-metrics");
        generate(&dir.0, 7, 0);
        let mut seen = [0; 4];
        for (_, request) in requests(&dir.0) {
            for data in request
                .resource_metrics
                .iter()
                .flat_map(|r| &r.scope_metrics)
                .flat_map(|s| &s.metrics)
                .filter_map(|m| m.data.as_ref())
            {
                let (kind, times): (usize, Vec<(u64, u64)>) = match data {
                    metric::Data::Gauge(g) => (
                        0,
                        g.data_points
                            .iter()
                            .map(|p| (p.start_time_unix_nano, p.time_unix_nano))
                            .collect(),
                    ),
                    metric::Data::Sum(s) => (
                        1,
                        s.data_points
                            .iter()
                            .map(|p| (p.start_time_unix_nano, p.time_unix_nano))
                            .collect(),
                    ),
                    metric::Data::Histogram(h) => (
                        2,
                        h.data_points
                            .iter()
                            .map(|p| (p.start_time_unix_nano, p.time_unix_nano))
                            .collect(),
                    ),
                    metric::Data::Summary(s) => (
                        3,
                        s.data_points
                            .iter()
                            .map(|p| (p.start_time_unix_nano, p.time_unix_nano))
                            .collect(),
                    ),
                    metric::Data::ExponentialHistogram(_) => unreachable!(),
                };
                for (start, time) in times {
                    if kind == 0 {
                        assert_eq!(start, 0, "gauge start");
                    } else {
                        assert!(0 < start && start <= time, "start {start} time {time}");
                    }
                    seen[kind] += 1;
                }
            }
        }
        assert!(seen.iter().all(|n| *n > 0), "{seen:?}");
    }

    fn fnv1a(digest: &mut u64, bytes: &[u8]) {
        for byte in bytes {
            *digest = (*digest ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn metrics_digest(start: u64) -> u64 {
        let dir = TempDir::new(&format!("pinned-{start}"));
        generate(&dir.0, 1, start);
        let mut digest = 0xcbf2_9ce4_8422_2325;
        for (name, bytes) in files_in(&dir.0, "metrics") {
            fnv1a(&mut digest, name.as_bytes());
            fnv1a(&mut digest, &bytes);
        }
        digest
    }

    #[test]
    fn default_start_output_is_pinned() {
        assert_eq!(metrics_digest(DEFAULT_START), 4_646_371_238_700_960_494);
        assert_eq!(metrics_digest(1), 14_688_176_654_646_109_436);
    }

    #[test]
    fn small_log_and_trace_files_decode_within_ingest_limits() {
        let dir = TempDir::new("log-trace-limits");
        let stdout = generate(&dir.0, 1, DEFAULT_START);
        let begin = DEFAULT_START * NANOS;
        let mut logs = 0;
        for (_, bytes) in files_in(&dir.0, "logs") {
            assert!(bytes.len() <= MAX_BODY_BYTES);
            let request: ExportLogsServiceRequest = decode(&bytes, false).unwrap();
            for record in into_records(request).unwrap() {
                assert!(record.time_unix_nano >= begin && record.observed_time_unix_nano >= begin);
                logs += 1;
            }
        }
        assert_eq!(logs, 19 * 15);
        let (mut spans, mut roots) = (0, 0);
        for (_, bytes) in files_in(&dir.0, "traces") {
            assert!(bytes.len() <= MAX_BODY_BYTES);
            let request: ExportTraceServiceRequest = decode_traces(&bytes, false).unwrap();
            let (decoded, set_aside) = into_spans(request).unwrap();
            assert_eq!(set_aside, 0);
            for span in &decoded {
                assert!(span.start_time_unix_nano >= begin && span.end_time_unix_nano > begin);
                roots += usize::from(span.parent_span_id.is_empty());
            }
            spans += decoded.len();
        }
        assert_eq!(spans, 370 * 15);
        assert!(stdout.contains(&format!(
            "logs {logs} over 15 minutes, 27360 per day (info "
        )));
        assert!(stdout.contains(&format!(
            "spans {spans} in {roots} traces over 15 minutes, 532800 per day"
        )));
        assert!(stdout.contains("logs bytes "));
        assert!(stdout.contains("traces bytes "));
    }

    #[test]
    fn small_metrics_decode_within_ingest_limits_and_match_the_catalogue() {
        let dir = TempDir::new("limits");
        let stdout = generate(&dir.0, 1, DEFAULT_START);
        // The Series counts do not depend on the seed, so any seed builds the same catalogue.
        let catalogue = Catalogue::new(&mut Rng::new(1));
        let mut points = 0;
        let mut series = BTreeMap::new();
        for (len, request) in requests(&dir.0) {
            assert!(len <= MAX_BODY_BYTES);
            let (decoded, set_aside, invalid, named) = into_points(request.clone()).unwrap();
            assert_eq!((set_aside, invalid, named.len()), (0, 0, 0));
            points += decoded.len() as u64;
            series.extend(series_of(&request));
        }
        assert_eq!(points, catalogue.planned_points(Size::Small));
        assert_eq!(series.len(), 5359);

        let mut kinds = [0u64; 5];
        let mut staging = 0;
        let mut hosts = BTreeSet::new();
        for (kind, host, env) in series.values() {
            kinds[*kind] += 1;
            staging += usize::from(env == "staging");
            hosts.insert(host.clone());
        }
        assert_eq!(kinds, [3309, 662, 625, 760, 3]);
        assert_eq!(kinds, catalogue.kind_counts());
        assert!((54..=214).contains(&staging), "staging series {staging}");
        assert_eq!(hosts.len(), 6);

        assert!(stdout.contains(&format!(
            "series 5359 ({} 3309 61.7%, {} 662 12.4%, {} 625 11.7%, {} 760 14.2%, {} 3 0.1%)",
            KIND_NAMES[0], KIND_NAMES[1], KIND_NAMES[2], KIND_NAMES[3], KIND_NAMES[4]
        )));
        assert!(stdout.contains(&format!("points {points} over 15 minutes")));
    }

    #[test]
    fn request_duration_series_split_by_service_and_resource_shape() {
        let dir = TempDir::new("services");
        generate(&dir.0, 1, DEFAULT_START);
        let mut duration: BTreeMap<String, BTreeSet<Vec<u8>>> = BTreeMap::new();
        let mut resource_sizes: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
        let mut on_host_3 = BTreeSet::new();
        for (_, request) in requests(&dir.0) {
            for rm in &request.resource_metrics {
                let resource = rm.resource.as_ref().unwrap();
                let service = text(&resource.attributes, "service.name");
                let host_3 = text(&resource.attributes, "host.name") == "host-3";
                resource_sizes
                    .entry(service.clone())
                    .or_default()
                    .insert(resource.attributes.len());
                for m in rm.scope_metrics.iter().flat_map(|s| &s.metrics) {
                    let Some(metric::Data::Histogram(h)) = &m.data else {
                        continue;
                    };
                    if m.name == "http.server.request.duration" {
                        duration.entry(service.clone()).or_default().extend(
                            h.data_points.iter().map(|p| {
                                let mut key = resource.encode_to_vec();
                                key.extend(p.attributes.iter().flat_map(Message::encode_to_vec));
                                if host_3 {
                                    on_host_3.insert(key.clone());
                                }
                                key
                            }),
                        );
                    }
                }
            }
        }
        let counts: Vec<(&str, usize)> = duration
            .iter()
            .map(|(s, a)| (s.as_str(), a.len()))
            .collect();
        assert_eq!(
            counts,
            [
                ("app-1", 5),
                ("app-2", 5),
                ("app-3", 5),
                ("app-4", 5),
                ("app-5", 5),
                ("app-6", 5),
                ("app-7", 5),
                ("app-8", 5),
                ("traefik", 568),
            ]
        );
        // The load suite's week metrics query filters on host-3 to stay under the Point read cap.
        assert_eq!(on_host_3.len(), 40);
        for (service, sizes) in &resource_sizes {
            let expected = match service.as_str() {
                "traefik" => 18..=18,
                s if s.starts_with("app-") => 8..=8,
                _ => 4..=5,
            };
            assert!(
                sizes.iter().all(|n| expected.contains(n)),
                "{service}: {sizes:?}"
            );
        }
    }

    #[test]
    fn every_histogram_sum_fits_its_bucket_counts() {
        let dir = TempDir::new("histograms");
        generate(&dir.0, 1, DEFAULT_START);
        let mut checked = 0;
        for (_, request) in requests(&dir.0) {
            for data in request
                .resource_metrics
                .iter()
                .flat_map(|r| &r.scope_metrics)
                .flat_map(|s| &s.metrics)
                .filter_map(|m| m.data.as_ref())
            {
                let metric::Data::Histogram(histogram) = data else {
                    continue;
                };
                for point in &histogram.data_points {
                    let bounds = &point.explicit_bounds;
                    let (mut low, mut high) = (0.0, 0.0);
                    for (i, count) in point.bucket_counts.iter().enumerate() {
                        let lower = if i == 0 { 0.0 } else { bounds[i - 1] };
                        let upper = bounds
                            .get(i)
                            .copied()
                            .unwrap_or(bounds[bounds.len() - 1] * 2.0);
                        low += *count as f64 * lower;
                        high += *count as f64 * upper;
                    }
                    let sum = point.sum.unwrap();
                    assert!(
                        (low - 1e-6..=high + 1e-6).contains(&sum),
                        "sum {sum} outside [{low}, {high}]"
                    );
                    assert_eq!(point.count, point.bucket_counts.iter().sum::<u64>());
                    checked += 1;
                }
            }
        }
        assert!(checked > 10_000, "{checked} histogram points");
    }

    #[test]
    fn host_and_service_names_come_from_the_synthetic_allowlist() {
        const PUBLIC: [&str; 11] = [
            "traefik",
            "CRON",
            "crowdsec",
            "sshd-session",
            "otelcol-contrib",
            "systemd",
            "fail2ban",
            "docker_stats",
            "hostmetrics",
            "redis",
            "postgresql",
        ];
        let dir = TempDir::new("names");
        generate(&dir.0, 1, DEFAULT_START);
        let mut resources = Vec::new();
        for (_, request) in requests(&dir.0) {
            resources.extend(
                request
                    .resource_metrics
                    .into_iter()
                    .filter_map(|r| r.resource),
            );
        }
        for (_, bytes) in files_in(&dir.0, "logs") {
            let request: ExportLogsServiceRequest = decode(&bytes, false).unwrap();
            resources.extend(request.resource_logs.into_iter().filter_map(|r| r.resource));
        }
        for (_, bytes) in files_in(&dir.0, "traces") {
            let request: ExportTraceServiceRequest = decode_traces(&bytes, false).unwrap();
            resources.extend(
                request
                    .resource_spans
                    .into_iter()
                    .filter_map(|r| r.resource),
            );
        }
        assert!(resources.len() > 100);
        for resource in &resources {
            let host = text(&resource.attributes, "host.name");
            assert!(metrics::HOSTS.contains(&host.as_str()), "host.name {host}");
            let service = text(&resource.attributes, "service.name");
            assert!(
                service.is_empty()
                    || PUBLIC.contains(&service.as_str())
                    || metrics::APP_SERVICES.contains(&service.as_str()),
                "service.name {service}"
            );
        }
    }

    #[test]
    fn parse_accepts_every_option() {
        let opts = parse(args(&[
            "--out", "d", "--size", "small", "--seed", "7", "--start", "9",
        ]));
        let expected = Opts {
            out: PathBuf::from("d"),
            seed: 7,
            size: Size::Small,
            start: 9,
        };
        assert_eq!(opts, Ok(expected));
        let six_hours = parse(args(&["--out", "d", "--size", "6h"])).unwrap();
        assert_eq!(six_hours.size, Size::SixHours);
        let latest = parse(args(&["--out", "d", "--start", "9223285636"])).unwrap();
        assert_eq!(latest.start, MAX_START);
        let defaults = parse(args(&["--out", "d", "--size", "day"])).unwrap();
        assert_eq!(
            (defaults.seed, defaults.size, defaults.start),
            (1, Size::Day, DEFAULT_START)
        );
    }

    #[test]
    fn parse_rejects_bad_arguments() {
        let cases: [(&[&str], &str); 7] = [
            (&[], "--out is required"),
            (&["--out", "d", "--nope"], "unknown argument --nope"),
            (&["--out", "d", "--seed"], "--seed needs a value"),
            (
                &["--out", "d", "--seed", "x"],
                "--seed needs a whole number",
            ),
            (
                &["--out", "d", "--size", "big"],
                "--size is day, 6h or small",
            ),
            (
                &["--out", "d", "--start", "9223285637"],
                "--start is at most",
            ),
            (
                &["--out", "d", "--start", "-1"],
                "--start needs a whole number",
            ),
        ];
        for (list, message) in cases {
            let error = parse(args(list)).unwrap_err();
            assert!(error.starts_with(message), "{list:?}: {error}");
        }
    }

    #[test]
    fn run_refuses_a_non_empty_directory_and_writes_nothing() {
        let dir = TempDir::new("occupied");
        fs::create_dir_all(&dir.0).unwrap();
        fs::write(dir.0.join("keep"), b"x").unwrap();
        let list = ["--out", dir.0.to_str().unwrap(), "--size", "small"];
        let result = run(args(&list), &mut Vec::new());
        assert!(matches!(result, Err(Failure::Usage(m)) if m.contains("is not empty")));
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[test]
    fn claim_fails_when_a_competing_run_already_made_a_subdirectory() {
        let dir = TempDir::new("claimed");
        fs::create_dir_all(dir.0.join("metrics")).unwrap();
        fs::write(dir.0.join("metrics/000000.pb"), b"theirs").unwrap();
        let result = claim(&dir.0);
        assert!(matches!(result, Err(Failure::Usage(m)) if m.contains("metrics")));
        assert_eq!(
            fs::read(dir.0.join("metrics/000000.pb")).unwrap(),
            b"theirs"
        );
    }

    #[test]
    fn an_empty_directory_is_claimed_with_its_three_subdirectories() {
        let dir = TempDir::new("claim-empty");
        fs::create_dir_all(&dir.0).unwrap();
        ensure_empty(&dir.0).unwrap();
        claim(&dir.0).unwrap();
        for sub in ["metrics", "logs", "traces"] {
            assert!(dir.0.join(sub).is_dir(), "{sub}");
        }
    }

    #[test]
    fn a_read_only_directory_cannot_be_claimed() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new("claim-read-only");
        fs::create_dir_all(&dir.0).unwrap();
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o500)).unwrap();
        let writable = fs::create_dir(dir.0.join("probe")).is_ok();
        let result = claim(&dir.0);
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o700)).unwrap();
        // Root ignores the mode bits, so the failure is required whenever the probe failed.
        assert!(
            writable || matches!(result, Err(Failure::Io(_))),
            "{result:?}"
        );
    }

    #[test]
    fn a_directory_that_cannot_be_read_is_an_io_failure() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new("unreadable");
        fs::create_dir_all(&dir.0).unwrap();
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o000)).unwrap();
        let readable = fs::read_dir(&dir.0).is_ok();
        let result = ensure_empty(&dir.0);
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            readable || matches!(result, Err(Failure::Io(_))),
            "{result:?}"
        );
    }

    #[test]
    fn run_reports_an_unwritable_output_directory() {
        let dir = TempDir::new("unwritable");
        fs::write(&dir.0, b"a regular file").unwrap();
        let under_a_file = dir.0.join("out");
        let list = ["--out", under_a_file.to_str().unwrap()];
        let result = run(args(&list), &mut Vec::new());
        assert!(matches!(result, Err(Failure::Io(_))));
    }

    struct FullDisk;

    impl Write for FullDisk {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk full"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn run_reports_a_summary_that_cannot_be_written() {
        let dir = TempDir::new("full-stdout");
        let list = ["--out", dir.0.to_str().unwrap(), "--size", "small"];
        let result = run(args(&list), &mut FullDisk);
        assert!(matches!(result, Err(Failure::Io(m)) if m == "disk full"));
    }

    #[test]
    fn exit_status_maps_failures_and_prints_them() {
        let mut stderr = Vec::new();
        assert_eq!(exit_status(Ok(()), &mut stderr), 0);
        assert_eq!(
            exit_status(Err(Failure::Usage("bad".into())), &mut stderr),
            2
        );
        assert_eq!(exit_status(Err(Failure::Io("disk".into())), &mut stderr), 1);
        let printed = String::from_utf8(stderr).unwrap();
        assert!(printed.contains("bad\nusage: tinyobserve-dataset-gen"));
        assert!(printed.contains("disk\n"));
    }
}
