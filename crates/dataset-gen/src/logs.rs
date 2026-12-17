use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use prost::Message;
use tinyobserve_telemetry_otlp::{
    AnyValue, ExportLogsServiceRequest, InstrumentationScope, KeyValue, LogRecord, Resource,
    ResourceLogs, ScopeLogs, any_value,
};

use crate::metrics::{app_resource, collector_resource, int_kv, str_kv, to_i64, traefik_resource};
use crate::{NANOS, Rng, Size, WINDOW_SECONDS};

pub const LOGS_PER_WINDOW: u64 = 19;
const INFO: i32 = 9;
const WARN: i32 = 13;

#[derive(Clone, Copy)]
enum Class {
    Traefik,
    Unset,
    Level,
}

// Service, host and severity class. An empty service is a resource with no service.name.
type Source = (&'static str, &'static str, Class);

const SOURCES: [Source; 10] = [
    ("traefik", "host-1", Class::Traefik),
    ("traefik", "host-2", Class::Traefik),
    ("CRON", "host-6", Class::Unset),
    ("crowdsec", "host-1", Class::Level),
    ("sshd-session", "host-5", Class::Unset),
    ("app-1", "host-3", Class::Level),
    ("otelcol-contrib", "host-6", Class::Level),
    ("systemd", "host-4", Class::Unset),
    ("fail2ban", "host-2", Class::Level),
    ("", "host-5", Class::Unset),
];
const WEIGHTS: [(usize, u32); 10] = [
    (0, 37),
    (1, 36),
    (2, 8),
    (3, 6),
    (4, 4),
    (5, 3),
    (6, 2),
    (7, 1),
    (8, 1),
    (9, 2),
];

const TRAEFIK_KEYS: [&str; 35] = [
    "ClientAddr",
    "ClientHost",
    "ClientPort",
    "ClientUsername",
    "DownstreamContentSize",
    "DownstreamStatus",
    "Duration",
    "OriginContentSize",
    "OriginDuration",
    "OriginStatus",
    "Overhead",
    "RequestAddr",
    "RequestContentSize",
    "RequestCount",
    "RequestHost",
    "RequestMethod",
    "RequestPath",
    "RequestPort",
    "RequestProtocol",
    "RequestScheme",
    "RetryAttempts",
    "RouterName",
    "ServiceAddr",
    "ServiceName",
    "ServiceURL",
    "StartLocal",
    "StartUTC",
    "TLSCipher",
    "TLSVersion",
    "entryPointName",
    "level",
    "msg",
    "request_User-Agent",
    "request_Referer",
    "time",
];
const OTHER_KEYS: [&str; 6] = [
    "log.file.name",
    "syslog.facility",
    "process.pid",
    "unit",
    "user",
    "source.address",
];
const WORDS: [&str; 12] = [
    "session",
    "opened",
    "for",
    "user",
    "from",
    "port",
    "accepted",
    "connection",
    "closed",
    "ban",
    "scheduled",
    "reload",
];

fn resource_of(&(service, host, _): &Source, rng: &mut Rng) -> Resource {
    match service {
        "traefik" => traefik_resource(host, rng),
        "app-1" => app_resource(service, rng),
        "" => Resource {
            attributes: vec![
                str_kv("host.name", host),
                str_kv("os.type", "linux"),
                str_kv("os.description", "Debian GNU/Linux 12 (bookworm)"),
                str_kv("deployment.environment", "production"),
            ],
        },
        service => collector_resource(host, service, ""),
    }
}

fn string_body(text: String) -> Option<AnyValue> {
    Some(AnyValue {
        value: Some(any_value::Value::StringValue(text)),
    })
}

// A JSON access log padded with random hex to the drawn length.
fn traefik_body(rng: &mut Rng) -> String {
    let length = 1000 + rng.below(301);
    let head = format!(
        "{{\"ClientAddr\":\"10.{}.{}.{}:{}\",\"RequestMethod\":\"GET\",\"RequestPath\":\"/api/{}\",\
         \"DownstreamStatus\":{},\"Duration\":{},\"RouterName\":\"router-{}@docker\",\"pad\":\"",
        rng.below(256),
        rng.below(256),
        rng.below(256),
        1024 + rng.below(60_000),
        rng.hex(12),
        200 + rng.below(5),
        rng.below(5_000_000),
        rng.below(40),
    );
    let pad = length - head.len() - 2;
    format!("{head}{}\"}}", rng.hex(pad))
}

fn text_body(rng: &mut Rng) -> String {
    let length = 17 + rng.below(114);
    let mut text = format!("{} ", rng.hex(8));
    while text.len() < length {
        text.push_str(WORDS[rng.below(WORDS.len())]);
        text.push(' ');
    }
    text.truncate(length);
    text
}

fn traefik_attributes(rng: &mut Rng) -> Vec<KeyValue> {
    TRAEFIK_KEYS
        .iter()
        .enumerate()
        .map(|(i, key)| {
            if i % 3 == 0 {
                int_kv(key, to_i64(rng.below_u64(100_000)))
            } else {
                str_kv(key, &rng.hex(8 + i % 5))
            }
        })
        .collect()
}

fn other_attributes(rng: &mut Rng) -> Vec<KeyValue> {
    OTHER_KEYS[..=rng.below(OTHER_KEYS.len())]
        .iter()
        .map(|key| str_kv(key, &rng.hex(6)))
        .collect()
}

/// What the generator counted while emitting, the single source of the printed summary.
#[derive(Default)]
pub struct Tally {
    pub records: u64,
    pub info: u64,
    pub unset: u64,
    pub warn: u64,
    pub traefik: u64,
    pub bytes: u64,
}

pub struct Logs {
    resources: Vec<Resource>,
}

impl Logs {
    pub fn new(rng: &mut Rng) -> Self {
        Self {
            resources: SOURCES.iter().map(|s| resource_of(s, rng)).collect(),
        }
    }

    fn record(index: usize, time: u64, rng: &mut Rng, tally: &mut Tally) -> LogRecord {
        let class = SOURCES[index].2;
        let (severity_number, severity_text) = match class {
            Class::Traefik => (INFO, "info"),
            Class::Unset => (0, ""),
            Class::Level if rng.below(100) < 2 => (WARN, "WARN"),
            Class::Level => (INFO, "INFO"),
        };
        match severity_number {
            INFO => tally.info += 1,
            WARN => tally.warn += 1,
            _ => tally.unset += 1,
        }
        tally.records += 1;
        let (body, attributes, trace_id, span_id) = if let Class::Traefik = class {
            tally.traefik += 1;
            (
                traefik_body(rng),
                traefik_attributes(rng),
                rng.id(16),
                rng.id(8),
            )
        } else {
            (
                text_body(rng),
                other_attributes(rng),
                Vec::new(),
                Vec::new(),
            )
        };
        LogRecord {
            time_unix_nano: time,
            severity_number,
            severity_text: severity_text.to_owned(),
            body: string_body(body),
            attributes,
            flags: 0,
            trace_id,
            span_id,
            observed_time_unix_nano: time,
        }
    }

    pub fn window(
        &self,
        window: u64,
        start: u64,
        rng: &mut Rng,
        tally: &mut Tally,
    ) -> ExportLogsServiceRequest {
        let begin = (start + WINDOW_SECONDS * window) * NANOS;
        let mut grouped: BTreeMap<usize, Vec<LogRecord>> = BTreeMap::new();
        for _ in 0..LOGS_PER_WINDOW {
            let index = *rng.pick(&WEIGHTS);
            // The offset starts at 1 ns so `--start 0` never yields the unset time 0.
            let time = begin + 1 + rng.below_u64(WINDOW_SECONDS * NANOS - 1);
            grouped
                .entry(index)
                .or_default()
                .push(Self::record(index, time, rng, tally));
        }
        ExportLogsServiceRequest {
            resource_logs: grouped
                .into_iter()
                .map(|(index, log_records)| ResourceLogs {
                    resource: Some(self.resources[index].clone()),
                    scope_logs: vec![ScopeLogs {
                        scope: Some(InstrumentationScope {
                            name: "tinyobserve-dataset-gen".to_owned(),
                            version: String::new(),
                        }),
                        log_records,
                    }],
                })
                .collect(),
        }
    }
}

/// Writes one file per 60 s window, named by window number so lexical order is time order.
pub fn generate(dir: &Path, mut rng: Rng, size: Size, start: u64) -> io::Result<Tally> {
    let logs = Logs::new(&mut rng);
    let mut tally = Tally::default();
    for window in 0..size.minutes() {
        let bytes = logs
            .window(window, start, &mut rng, &mut tally)
            .encode_to_vec();
        tally.bytes += bytes.len() as u64;
        fs::write(dir.join(format!("{window:06}.pb")), bytes)?;
    }
    Ok(tally)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(resource: &Resource) -> String {
        resource
            .attributes
            .iter()
            .find(|kv| kv.key == "service.name")
            .and_then(|kv| match &kv.value {
                Some(AnyValue {
                    value: Some(any_value::Value::StringValue(s)),
                }) => Some(s.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    #[test]
    fn day_size_matches_oracle1_within_20_percent() {
        let logs = LOGS_PER_WINDOW as f64 * Size::Day.minutes() as f64;
        assert!(
            (logs - 27_243.0).abs() <= 27_243.0 * 0.2,
            "logs per day {logs}"
        );
    }

    #[test]
    fn log_shapes_match_oracle1() {
        let mut rng = Rng::new(7);
        let logs = Logs::new(&mut rng);
        let mut tally = Tally::default();
        let (mut body_bytes, mut with_trace, mut no_service) = (0, 0, 0);
        for window in 0..240 {
            let request = logs.window(window, 0, &mut rng, &mut tally);
            for resource_logs in &request.resource_logs {
                let resource = resource_logs.resource.as_ref().unwrap();
                let name = service(resource);
                no_service += usize::from(name.is_empty());
                for record in resource_logs.scope_logs.iter().flat_map(|s| &s.log_records) {
                    let Some(AnyValue {
                        value: Some(any_value::Value::StringValue(body)),
                    }) = &record.body
                    else {
                        panic!("body is text");
                    };
                    body_bytes += body.len();
                    with_trace += usize::from(!record.trace_id.is_empty());
                    if name == "traefik" {
                        assert!((1000..=1300).contains(&body.len()), "{}", body.len());
                        assert_eq!(resource.attributes.len(), 18);
                        assert_eq!(record.attributes.len(), 35);
                        assert!(record.trace_id.len() == 16 && record.span_id.len() == 8);
                    } else {
                        assert!((17..=130).contains(&body.len()), "{}", body.len());
                        assert!((1..=6).contains(&record.attributes.len()));
                        assert!((4..=8).contains(&resource.attributes.len()));
                        assert!(record.trace_id.is_empty() && record.span_id.is_empty());
                    }
                    assert!(record.time_unix_nano > 0 && record.observed_time_unix_nano > 0);
                }
            }
        }
        let total = tally.records;
        assert_eq!(total, 240 * LOGS_PER_WINDOW);
        let share = |part: u64| part as f64 * 100.0 / total as f64;
        let (traefik, info, unset, warn) = (
            share(tally.traefik),
            share(tally.info),
            share(tally.unset),
            share(tally.warn),
        );
        assert!((65.0..=85.0).contains(&traefik), "traefik {traefik}");
        assert!((75.0..=90.0).contains(&info), "info {info}");
        assert!((10.0..=22.0).contains(&unset), "unset {unset}");
        assert!(tally.warn > 0 && warn < 3.0, "warn {warn}");
        assert_eq!(tally.info + tally.unset + tally.warn, total);
        let mean = body_bytes as f64 / total as f64;
        assert!((650.0..=950.0).contains(&mean), "mean body {mean}");
        assert!((65.0..=80.0).contains(&share(with_trace as u64)));
        assert!(no_service > 0);
    }
}
