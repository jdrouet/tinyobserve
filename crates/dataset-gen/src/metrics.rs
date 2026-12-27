use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::ops::Range;
use std::path::Path;

use prost::Message;
use tinyobserve_telemetry_otlp::{
    AnyValue, ExportMetricsServiceRequest, Gauge, Histogram, HistogramDataPoint,
    InstrumentationScope, KeyValue, Metric, NumberDataPoint, Resource, ResourceMetrics,
    ScopeMetrics, Sum, Summary, SummaryDataPoint, ValueAtQuantile, any_value, metric,
    number_data_point,
};

use crate::{Rng, Size};

pub const KIND_NAMES: [&str; 5] = ["counter", "updowncounter", "gauge", "histogram", "summary"];

const TICK_SECONDS: u64 = 30;
const CUMULATIVE: i32 = 2;
pub(crate) const HOSTS: [&str; 6] = ["host-1", "host-2", "host-3", "host-4", "host-5", "host-6"];
const DOCKER_HOSTS: [&str; 5] = ["host-1", "host-2", "host-3", "host-5", "host-6"];
pub(crate) const APP_SERVICES: [&str; 8] = [
    "app-1", "app-2", "app-3", "app-4", "app-5", "app-6", "app-7", "app-8",
];
const BOUNDS: [f64; 14] = [
    0.005, 0.01, 0.025, 0.05, 0.075, 0.1, 0.25, 0.5, 0.75, 1.0, 2.5, 5.0, 7.5, 10.0,
];
const STATUSES: [(i64, u32); 21] = [
    (200, 30),
    (201, 2),
    (202, 1),
    (204, 4),
    (206, 1),
    (301, 3),
    (302, 3),
    (304, 6),
    (400, 4),
    (401, 3),
    (403, 2),
    (404, 40),
    (405, 1),
    (408, 1),
    (409, 1),
    (429, 2),
    (500, 3),
    (501, 1),
    (502, 3),
    (503, 2),
    (504, 1),
];
const METHODS: [(&str, u32); 14] = [
    ("GET", 60),
    ("POST", 20),
    ("PUT", 4),
    ("DELETE", 3),
    ("PATCH", 3),
    ("HEAD", 5),
    ("OPTIONS", 3),
    ("CONNECT", 1),
    ("TRACE", 1),
    ("QUERY", 1),
    ("PROPFIND", 2),
    ("PROPPATCH", 1),
    ("MKCOL", 1),
    ("_OTHER", 1),
];
const SCHEMES: [(&str, u32); 2] = [("https", 9), ("http", 1)];
const VERSIONS: [(&str, u32); 2] = [("1.1", 3), ("2", 7)];
const ADDRESSES: usize = 151;
const TRAEFIK_HTTP_SERIES: usize = 568;

// Resource positions in the catalogue's resource list.
const TRAEFIK: usize = 0;
const APP: usize = 2;
const OTELCOL: usize = 10;
const DOCKER: usize = 11;
const HOSTMETRICS: usize = 16;
const CROWDSEC: usize = 22;
// The postgresql resource follows redis.
const REDIS: usize = 23;

#[derive(Clone, Copy)]
enum Kind {
    Counter,
    UpDown,
    Gauge,
    Histogram,
    Summary,
}

#[derive(Clone, Copy)]
enum Place {
    HttpServer,
    HttpClient,
    Otelcol,
    Traefik,
    Docker,
    Hostmetrics,
    Crowdsec,
    Db,
}

struct Row {
    stems: &'static [&'static str],
    names: usize,
    per_name: usize,
    kind: Kind,
    period: u64,
    place: Place,
}

fn row(
    stems: &'static [&'static str],
    names: usize,
    per_name: usize,
    kind: Kind,
    period: u64,
    place: Place,
) -> Row {
    Row {
        stems,
        names,
        per_name,
        kind,
        period,
        place,
    }
}

// One row per family and kind. The period counts 30 s ticks between Points.
fn rows() -> [Row; 19] {
    [
        row(
            &["http.server.request.duration"],
            1,
            608,
            Kind::Histogram,
            1,
            Place::HttpServer,
        ),
        row(
            &["http.client.request.duration"],
            1,
            129,
            Kind::Histogram,
            2,
            Place::HttpClient,
        ),
        row(
            &["otelcol_processor_batch_batch_send_size"],
            1,
            23,
            Kind::Histogram,
            2,
            Place::Otelcol,
        ),
        row(&["traefik_"], 12, 110, Kind::Counter, 1, Place::Traefik),
        row(
            &["container.counter_"],
            12,
            80,
            Kind::Counter,
            2,
            Place::Docker,
        ),
        row(
            &["container.updown_"],
            4,
            80,
            Kind::UpDown,
            2,
            Place::Docker,
        ),
        row(&["container.gauge_"], 4, 80, Kind::Gauge, 2, Place::Docker),
        row(
            &["system.counter_"],
            20,
            18,
            Kind::Counter,
            2,
            Place::Hostmetrics,
        ),
        row(
            &["system.updown_"],
            12,
            18,
            Kind::UpDown,
            2,
            Place::Hostmetrics,
        ),
        row(
            &["system.gauge_"],
            5,
            30,
            Kind::Gauge,
            2,
            Place::Hostmetrics,
        ),
        row(
            &["otelcol_counter_"],
            60,
            6,
            Kind::Counter,
            2,
            Place::Otelcol,
        ),
        row(&["otelcol_updown_"], 20, 6, Kind::UpDown, 2, Place::Otelcol),
        row(&["otelcol_gauge_"], 4, 5, Kind::Gauge, 2, Place::Otelcol),
        row(
            &["crowdsec.counter_"],
            8,
            30,
            Kind::Counter,
            2,
            Place::Crowdsec,
        ),
        row(&["crowdsec.gauge_"], 4, 30, Kind::Gauge, 2, Place::Crowdsec),
        row(
            &["redis.counter_", "postgresql.counter_"],
            23,
            3,
            Kind::Counter,
            2,
            Place::Db,
        ),
        row(
            &["redis.updown_", "postgresql.updown_"],
            2,
            3,
            Kind::UpDown,
            2,
            Place::Db,
        ),
        row(
            &["redis.gauge_", "postgresql.gauge_"],
            5,
            3,
            Kind::Gauge,
            2,
            Place::Db,
        ),
        row(
            &["go_gc_duration_seconds"],
            1,
            3,
            Kind::Summary,
            2,
            Place::Otelcol,
        ),
    ]
}

enum State {
    Counter(u64),
    Level(i64),
    Gauge(f64),
    Histogram { counts: Vec<u64>, sum: f64 },
    Summary { count: u64, sum: f64 },
}

fn bucket_bounds(bucket: usize) -> (f64, f64) {
    let lower = if bucket == 0 { 0.0 } else { BOUNDS[bucket - 1] };
    let upper = BOUNDS
        .get(bucket)
        .copied()
        .unwrap_or(BOUNDS[BOUNDS.len() - 1] * 2.0);
    (lower, upper)
}

// A bucket holds (lower, upper], so the value never lands on the lower bound.
fn within(lower: f64, upper: f64, unit: f64) -> f64 {
    (upper - unit * (upper - lower)).max(lower.next_up())
}

// Each observation lands in a bucket and adds a value inside that bucket's bounds to the
// sum, so counts and sum always agree. The overflow bucket is capped at twice the last bound.
fn observe(counts: &mut [u64], sum: &mut f64, observations: u64, rng: &mut Rng) {
    for _ in 0..observations {
        let bucket = rng.below(counts.len());
        let (lower, upper) = bucket_bounds(bucket);
        counts[bucket] += 1;
        *sum += within(lower, upper, rng.unit());
    }
}

impl Kind {
    fn initial(self, rng: &mut Rng) -> State {
        match self {
            Self::Counter => State::Counter(rng.below_u64(1_000_000)),
            Self::UpDown => State::Level(to_i64(1000 + rng.below_u64(100_000))),
            Self::Gauge => State::Gauge(10.0 + rng.unit() * 10_000.0),
            Self::Histogram => {
                let mut counts = vec![0; BOUNDS.len() + 1];
                let mut sum = 0.0;
                observe(&mut counts, &mut sum, 750, rng);
                State::Histogram { counts, sum }
            }
            Self::Summary => State::Summary {
                count: rng.below_u64(1000),
                sum: rng.unit() * 1000.0,
            },
        }
    }
}

impl State {
    fn kind_index(&self) -> usize {
        match self {
            Self::Counter(_) => 0,
            Self::Level(_) => 1,
            Self::Gauge(_) => 2,
            Self::Histogram { .. } => 3,
            Self::Summary { .. } => 4,
        }
    }
}

pub(crate) fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

pub(crate) fn str_kv(key: &str, value: &str) -> KeyValue {
    KeyValue {
        key: key.to_owned(),
        value: Some(AnyValue {
            value: Some(any_value::Value::StringValue(value.to_owned())),
        }),
    }
}

pub(crate) fn int_kv(key: &str, value: i64) -> KeyValue {
    KeyValue {
        key: key.to_owned(),
        value: Some(AnyValue {
            value: Some(any_value::Value::IntValue(value)),
        }),
    }
}

fn environment(host: &str) -> &'static str {
    if host == "host-4" {
        "staging"
    } else {
        "production"
    }
}

fn instance_id(rng: &mut Rng) -> String {
    format!("{:016x}", rng.next_u64())
}

pub(crate) fn traefik_resource(host: &str, rng: &mut Rng) -> Resource {
    let pid = to_i64(1000 + rng.below_u64(30_000));
    Resource {
        attributes: vec![
            str_kv("service.name", "traefik"),
            str_kv("service.version", "3.6.2"),
            str_kv("service.instance.id", &instance_id(rng)),
            str_kv("host.name", host),
            str_kv("os.type", "linux"),
            str_kv("os.description", "Debian GNU/Linux 12 (bookworm)"),
            str_kv("deployment.environment", environment(host)),
            int_kv("process.pid", pid),
            str_kv("process.executable.name", "traefik"),
            str_kv("process.executable.path", "/usr/local/bin/traefik"),
            str_kv(
                "process.command_args",
                "traefik --configFile=/etc/traefik/traefik.yml",
            ),
            str_kv("process.owner", "root"),
            str_kv("process.runtime.name", "go"),
            str_kv("process.runtime.version", "go1.24.1"),
            str_kv(
                "process.runtime.description",
                "go version go1.24.1 linux/amd64",
            ),
            str_kv("telemetry.sdk.name", "opentelemetry"),
            str_kv("telemetry.sdk.language", "go"),
            str_kv("telemetry.sdk.version", "1.35.0"),
        ],
    }
}

pub(crate) fn app_resource(service: &str, rng: &mut Rng) -> Resource {
    Resource {
        attributes: vec![
            str_kv("service.name", service),
            str_kv("service.version", "1.4.2"),
            str_kv("service.instance.id", &instance_id(rng)),
            str_kv("cp.plane", "control"),
            str_kv("host.name", "host-3"),
            str_kv("os.type", "linux"),
            str_kv("deployment.environment", "production"),
            str_kv("telemetry.sdk.language", "rust"),
        ],
    }
}

pub(crate) fn collector_resource(host: &str, service: &str, version: &str) -> Resource {
    let mut attributes = vec![
        str_kv("host.name", host),
        str_kv("os.type", "linux"),
        str_kv("deployment.environment", environment(host)),
        str_kv("service.name", service),
    ];
    if !version.is_empty() {
        attributes.push(str_kv("service.version", version));
    }
    Resource { attributes }
}

fn resources(rng: &mut Rng) -> Vec<Resource> {
    let mut out: Vec<Resource> = ["host-1", "host-2"]
        .iter()
        .map(|host| traefik_resource(host, rng))
        .collect();
    out.extend(
        APP_SERVICES
            .iter()
            .map(|service| app_resource(service, rng)),
    );
    out.push(collector_resource("host-6", "otelcol-contrib", "0.120.0"));
    out.extend(
        DOCKER_HOSTS
            .iter()
            .map(|host| collector_resource(host, "docker_stats", "")),
    );
    out.extend(
        HOSTS
            .iter()
            .map(|host| collector_resource(host, "hostmetrics", "")),
    );
    out.push(collector_resource("host-1", "crowdsec", ""));
    out.push(collector_resource("host-5", "redis", ""));
    out.push(collector_resource("host-5", "postgresql", ""));
    out
}

type HttpKey = (usize, usize, i64, &'static str, &'static str, &'static str);

// Draws until the combination is new for this resource, so every Series stays distinct.
fn http_attributes(resource: usize, rng: &mut Rng, seen: &mut BTreeSet<HttpKey>) -> Vec<KeyValue> {
    loop {
        let address = rng.below(ADDRESSES);
        let status = *rng.pick(&STATUSES);
        let method = *rng.pick(&METHODS);
        let scheme = *rng.pick(&SCHEMES);
        let version = *rng.pick(&VERSIONS);
        if seen.insert((resource, address, status, method, scheme, version)) {
            return vec![
                str_kv("server.address", &format!("host-{address:03}.example.net")),
                int_kv("http.response.status_code", status),
                str_kv("http.request.method", method),
                str_kv("url.scheme", scheme),
                str_kv("network.protocol.version", version),
            ];
        }
    }
}

impl Place {
    fn locate(
        self,
        name: usize,
        k: usize,
        rng: &mut Rng,
        seen: &mut BTreeSet<HttpKey>,
    ) -> (usize, Vec<KeyValue>) {
        match self {
            Self::HttpServer => {
                let resource = if k < TRAEFIK_HTTP_SERIES {
                    TRAEFIK + k % 2
                } else {
                    APP + (k - TRAEFIK_HTTP_SERIES) % APP_SERVICES.len()
                };
                (resource, http_attributes(resource, rng, seen))
            }
            Self::HttpClient => {
                let resource = APP + k % APP_SERVICES.len();
                (resource, http_attributes(resource, rng, seen))
            }
            Self::Traefik => (
                TRAEFIK + k % 2,
                vec![
                    str_kv("service", &format!("svc-{}", k / 2)),
                    str_kv("code", ["2xx", "4xx", "5xx"][k / 2 % 3]),
                ],
            ),
            Self::Docker => (
                DOCKER + k % DOCKER_HOSTS.len(),
                vec![str_kv(
                    "container.name",
                    &format!("ctr-{}", k / DOCKER_HOSTS.len()),
                )],
            ),
            Self::Hostmetrics => (
                HOSTMETRICS + k % HOSTS.len(),
                vec![str_kv("device", &format!("dev{}", k / HOSTS.len()))],
            ),
            Self::Otelcol => (OTELCOL, vec![str_kv("exporter", &format!("exp-{k}"))]),
            Self::Crowdsec => (CROWDSEC, vec![str_kv("origin", &format!("origin-{k}"))]),
            Self::Db => (REDIS + name % 2, vec![str_kv("db", &format!("db{k}"))]),
        }
    }
}

struct Series {
    resource: usize,
    name: usize,
    attributes: Vec<KeyValue>,
    period: u64,
    state: State,
    seen: bool,
}

/// What the generator counted while emitting, the single source of the printed summary.
#[derive(Default)]
pub struct Tally {
    pub series: [u64; 5],
    pub points: u64,
    pub bytes: u64,
}

#[derive(Default)]
struct Buffers {
    numbers: Vec<NumberDataPoint>,
    histograms: Vec<HistogramDataPoint>,
    summaries: Vec<SummaryDataPoint>,
}

impl Buffers {
    fn into_metric(self, name: &str, kind: usize) -> Metric {
        let data = match kind {
            0 | 1 => metric::Data::Sum(Sum {
                data_points: self.numbers,
                aggregation_temporality: CUMULATIVE,
                is_monotonic: kind == 0,
            }),
            2 => metric::Data::Gauge(Gauge {
                data_points: self.numbers,
            }),
            3 => metric::Data::Histogram(Histogram {
                data_points: self.histograms,
                aggregation_temporality: CUMULATIVE,
            }),
            _ => metric::Data::Summary(Summary {
                data_points: self.summaries,
            }),
        };
        Metric {
            name: name.to_owned(),
            unit: if kind == 3 { "s" } else { "" }.to_owned(),
            data: Some(data),
        }
    }
}

impl Series {
    // Values depend on the PRNG only, never on the times, so `--start` cannot change them.
    fn emit(
        &mut self,
        rng: &mut Rng,
        start: u64,
        time: u64,
        buffers: &mut Buffers,
        tally: &mut Tally,
    ) {
        let attributes = self.attributes.clone();
        // A cumulative start time of 0 is the epoch, so clamp it to 1 ns.
        let cumulative = start.max(1);
        let number = |start, value| NumberDataPoint {
            start_time_unix_nano: start,
            time_unix_nano: time,
            value: Some(value),
            attributes: attributes.clone(),
            flags: 0,
        };
        match &mut self.state {
            State::Counter(total) => {
                *total += rng.below_u64(1000);
                let value = number_data_point::Value::AsInt(to_i64(*total));
                buffers.numbers.push(number(cumulative, value));
            }
            State::Level(base) => {
                let value = *base + to_i64(rng.below_u64(201)) - 100;
                buffers
                    .numbers
                    .push(number(cumulative, number_data_point::Value::AsInt(value)));
            }
            State::Gauge(base) => {
                let value = *base + rng.unit() * *base * 0.1;
                buffers
                    .numbers
                    .push(number(start, number_data_point::Value::AsDouble(value)));
            }
            State::Histogram { counts, sum } => {
                let observations = rng.below_u64(40);
                observe(counts, sum, observations, rng);
                buffers.histograms.push(HistogramDataPoint {
                    start_time_unix_nano: cumulative,
                    time_unix_nano: time,
                    count: counts.iter().sum(),
                    sum: Some(*sum),
                    bucket_counts: counts.clone(),
                    explicit_bounds: BOUNDS.to_vec(),
                    attributes,
                    flags: 0,
                    min: None,
                    max: None,
                });
            }
            State::Summary { count, sum } => {
                *count += rng.below_u64(100);
                *sum += rng.unit() * 10.0;
                let mut value = 0.0;
                let quantile_values = [0.0, 0.25, 0.5, 0.75, 1.0]
                    .map(|quantile| {
                        value += rng.unit();
                        ValueAtQuantile { quantile, value }
                    })
                    .to_vec();
                buffers.summaries.push(SummaryDataPoint {
                    start_time_unix_nano: cumulative,
                    time_unix_nano: time,
                    count: *count,
                    sum: *sum,
                    quantile_values,
                    attributes,
                    flags: 0,
                });
            }
        }
        tally.points += 1;
        if !self.seen {
            self.seen = true;
            tally.series[self.state.kind_index()] += 1;
        }
    }
}

/// A run of Series that share a resource and a metric name, so one Metric holds their Points.
struct Group {
    resource: usize,
    name: usize,
    period: u64,
    kind: usize,
    series: Range<usize>,
}

pub struct Catalogue {
    resources: Vec<Resource>,
    names: Vec<String>,
    series: Vec<Series>,
    groups: Vec<Group>,
}

fn name_of(row: &Row, i: usize) -> String {
    if row.names == 1 {
        row.stems[0].to_owned()
    } else {
        format!("{}{i:02}", row.stems[i % row.stems.len()])
    }
}

impl Catalogue {
    pub fn new(rng: &mut Rng) -> Self {
        let resources = resources(rng);
        let mut names = Vec::new();
        let mut series = Vec::new();
        for row in &rows() {
            let mut seen = BTreeSet::new();
            for i in 0..row.names {
                let name = names.len();
                names.push(name_of(row, i));
                for k in 0..row.per_name {
                    let (resource, attributes) = row.place.locate(i, k, rng, &mut seen);
                    series.push(Series {
                        resource,
                        name,
                        attributes,
                        period: row.period,
                        state: row.kind.initial(rng),
                        seen: false,
                    });
                }
            }
        }
        series.sort_by_key(|s| (s.resource, s.name));
        let mut groups = Vec::new();
        let mut first = 0;
        for run in series.chunk_by(|a, b| (a.resource, a.name) == (b.resource, b.name)) {
            groups.push(Group {
                resource: run[0].resource,
                name: run[0].name,
                period: run[0].period,
                kind: run[0].state.kind_index(),
                series: first..first + run.len(),
            });
            first += run.len();
        }
        Self {
            resources,
            names,
            series,
            groups,
        }
    }

    fn tick(
        &mut self,
        tick: u64,
        start: u64,
        rng: &mut Rng,
        tally: &mut Tally,
    ) -> ExportMetricsServiceRequest {
        let start_nanos = start * 1_000_000_000;
        let time = (start + TICK_SECONDS * tick + 1) * 1_000_000_000;
        let Self {
            resources,
            names,
            series,
            groups,
        } = self;
        let mut resource_metrics = Vec::new();
        for run in groups.chunk_by(|a, b| a.resource == b.resource) {
            let metrics: Vec<Metric> = run
                .iter()
                .filter(|g| tick.is_multiple_of(g.period))
                .map(|g| {
                    let mut buffers = Buffers::default();
                    for s in &mut series[g.series.clone()] {
                        s.emit(rng, start_nanos, time, &mut buffers, tally);
                    }
                    buffers.into_metric(&names[g.name], g.kind)
                })
                .collect();
            if !metrics.is_empty() {
                resource_metrics.push(ResourceMetrics {
                    resource: Some(resources[run[0].resource].clone()),
                    scope_metrics: vec![ScopeMetrics {
                        scope: Some(InstrumentationScope {
                            name: "tinyobserve-dataset-gen".to_owned(),
                            version: String::new(),
                        }),
                        metrics,
                    }],
                });
            }
        }
        ExportMetricsServiceRequest { resource_metrics }
    }

    #[cfg(test)]
    pub fn planned_points(&self, size: Size) -> u64 {
        self.series.iter().map(|s| ticks(size) / s.period).sum()
    }

    #[cfg(test)]
    pub fn kind_counts(&self) -> [u64; 5] {
        let mut counts = [0; 5];
        for s in &self.series {
            counts[s.state.kind_index()] += 1;
        }
        counts
    }
}

fn ticks(size: Size) -> u64 {
    size.minutes() * 60 / TICK_SECONDS
}

/// Writes one file per 30 s tick, named by tick number so lexical order is time order.
pub fn generate(dir: &Path, mut rng: Rng, size: Size, start: u64) -> io::Result<Tally> {
    let mut catalogue = Catalogue::new(&mut rng);
    let mut tally = Tally::default();
    for tick in 0..ticks(size) {
        let bytes = catalogue
            .tick(tick, start, &mut rng, &mut tally)
            .encode_to_vec();
        tally.bytes += bytes.len() as u64;
        fs::write(dir.join(format!("{tick:06}.pb")), bytes)?;
    }
    Ok(tally)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_lies_inside_its_bucket_and_never_on_the_lower_bound() {
        let top = 1.0 - 1.0 / 9_007_199_254_740_992.0;
        for bucket in 0..=BOUNDS.len() {
            let (lower, upper) = bucket_bounds(bucket);
            for unit in [0.0, 1e-17, 0.5, top] {
                let value = within(lower, upper, unit);
                assert!(
                    lower < value && value <= upper,
                    "{value} outside ({lower}, {upper}] for unit {unit}"
                );
            }
        }
    }

    #[test]
    fn day_size_matches_oracle1_within_20_percent() {
        let catalogue = Catalogue::new(&mut Rng::new(1));
        let counts = catalogue.kind_counts();
        let series: u64 = counts.iter().sum();
        let within = |value: u64, target: f64| (value as f64 - target).abs() <= target * 0.2;
        assert!(within(series, 5356.0), "series {series}");
        let points = catalogue.planned_points(Size::Day);
        assert!(within(points, 10_160_000.0), "points per day {points}");
        for (count, target) in counts.iter().zip([62.0, 12.0, 12.0, 14.0, 0.0]) {
            let share = *count as f64 * 100.0 / series as f64;
            assert!(
                (share - target).abs() <= 3.0,
                "share {share} against {target}"
            );
        }
    }

    #[test]
    fn a_six_hour_run_writes_720_metrics_files() {
        assert_eq!(ticks(Size::SixHours), 720);
    }
}
