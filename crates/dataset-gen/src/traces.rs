use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use prost::Message;
use tinyobserve_telemetry_otlp::{
    ExportTraceServiceRequest, InstrumentationScope, KeyValue, Resource, ResourceSpans, ScopeSpans,
    Span, SpanEvent, SpanStatus,
};

use crate::metrics::{APP_SERVICES, app_resource, int_kv, str_kv, traefik_resource};
use crate::{NANOS, Rng, Size, WINDOW_SECONDS};

pub const SPANS_PER_WINDOW: usize = 370;
const TRAEFIK_RESOURCES: usize = 2;
const KIND_INTERNAL: i32 = 1;
const KIND_SERVER: i32 = 2;
const KIND_CLIENT: i32 = 3;
const STATUS_OK: i32 = 1;
const STATUS_ERROR: i32 = 2;
const SIZES: [(usize, u32); 5] = [(1, 50), (2, 20), (3, 15), (5, 10), (8, 5)];
const METHODS: [(&str, u32); 4] = [("GET", 70), ("POST", 20), ("PUT", 6), ("DELETE", 4)];
const STATUSES: [(i64, u32); 5] = [(200, 85), (201, 5), (404, 5), (500, 3), (503, 2)];

#[derive(Debug, PartialEq, Eq)]
struct Plan {
    traefik: bool,
    size: usize,
}

// The size is drawn first, so a Trace that does not fit the budget becomes a smaller app one.
fn plan(rng: &mut Rng, remaining: usize) -> Plan {
    let traefik = rng.below(100) < 2;
    let size = if traefik { 2 } else { *rng.pick(&SIZES) };
    if size > remaining {
        Plan {
            traefik: false,
            size: remaining,
        }
    } else {
        Plan { traefik, size }
    }
}

/// What the generator counted while emitting, the single source of the printed summary.
#[derive(Default)]
pub struct Tally {
    pub spans: u64,
    pub traces: u64,
    pub bytes: u64,
}

pub struct Traces {
    resources: Vec<Resource>,
}

impl Traces {
    pub fn new(rng: &mut Rng) -> Self {
        let mut resources: Vec<Resource> = ["host-1", "host-2"]
            .iter()
            .map(|host| traefik_resource(host, rng))
            .collect();
        resources.extend(APP_SERVICES.iter().map(|s| app_resource(s, rng)));
        Self { resources }
    }

    fn child(trace_id: &[u8], parent: &Span, name: &str, kind: i32, rng: &mut Rng) -> Span {
        let (parent_start, parent_end) = (parent.start_time_unix_nano, parent.end_time_unix_nano);
        let start = parent_start + rng.below_u64(((parent_end - parent_start) / 2).max(1));
        let end = start + 1 + rng.below_u64(parent_end - start);
        let parent_id = parent.span_id.clone();
        Self::build(trace_id, parent_id, name, kind, (start, end), rng)
    }

    fn build(
        trace_id: &[u8],
        parent_span_id: Vec<u8>,
        name: &str,
        kind: i32,
        (start, end): (u64, u64),
        rng: &mut Rng,
    ) -> Span {
        let status = if rng.below(100) < 2 {
            SpanStatus {
                message: "upstream failed".to_owned(),
                code: STATUS_ERROR,
            }
        } else {
            SpanStatus {
                message: String::new(),
                code: STATUS_OK,
            }
        };
        let method = *rng.pick(&METHODS);
        let attributes: Vec<KeyValue> = vec![
            str_kv("http.request.method", method),
            str_kv("url.path", &format!("/api/{}", rng.hex(10))),
            int_kv("http.response.status_code", *rng.pick(&STATUSES)),
            str_kv(
                "server.address",
                &format!("host-{:03}.example.net", rng.below(151)),
            ),
        ];
        Span {
            trace_id: trace_id.to_vec(),
            span_id: rng.id(8),
            trace_state: String::new(),
            parent_span_id,
            name: name.to_owned(),
            kind,
            start_time_unix_nano: start,
            end_time_unix_nano: end,
            attributes,
            events: Vec::new(),
            links: Vec::new(),
            status: Some(status),
            flags: 0,
        }
    }

    fn trace(plan: &Plan, begin: u64, rng: &mut Rng) -> Vec<Span> {
        let trace_id = rng.id(16);
        let start = begin + 1 + rng.below_u64((WINDOW_SECONDS - 1) * NANOS - 1);
        let end = start + 1_000_000 + rng.below_u64(900_000_000);
        let root_name = if plan.traefik { "POST" } else { "GET /api" };
        let mut root = Self::build(
            &trace_id,
            Vec::new(),
            root_name,
            KIND_SERVER,
            (start, end),
            rng,
        );
        root.events.push(SpanEvent {
            time_unix_nano: start + rng.below_u64(end - start),
            name: "request.received".to_owned(),
            attributes: Vec::new(),
        });
        let mut spans = vec![root];
        for i in 1..plan.size {
            let parent = &spans[rng.below(i)];
            let (name, kind) = if plan.traefik {
                ("ReverseProxy".to_owned(), KIND_CLIENT)
            } else {
                (format!("op-{i}"), KIND_INTERNAL)
            };
            let child = Self::child(&trace_id, parent, &name, kind, rng);
            spans.push(child);
        }
        spans
    }

    pub fn window(
        &self,
        window: u64,
        start: u64,
        rng: &mut Rng,
        tally: &mut Tally,
    ) -> ExportTraceServiceRequest {
        let begin = (start + WINDOW_SECONDS * window) * NANOS;
        let mut grouped: BTreeMap<usize, Vec<Span>> = BTreeMap::new();
        let mut remaining = SPANS_PER_WINDOW;
        while remaining > 0 {
            let plan = plan(rng, remaining);
            let resource = if plan.traefik {
                rng.below(TRAEFIK_RESOURCES)
            } else {
                TRAEFIK_RESOURCES + rng.below(APP_SERVICES.len())
            };
            grouped
                .entry(resource)
                .or_default()
                .extend(Self::trace(&plan, begin, rng));
            remaining -= plan.size;
            tally.traces += 1;
            tally.spans += to_u64(plan.size);
        }
        ExportTraceServiceRequest {
            resource_spans: grouped
                .into_iter()
                .map(|(index, spans)| ResourceSpans {
                    resource: Some(self.resources[index].clone()),
                    scope_spans: vec![ScopeSpans {
                        scope: Some(InstrumentationScope {
                            name: "tinyobserve-dataset-gen".to_owned(),
                            version: String::new(),
                        }),
                        spans,
                    }],
                })
                .collect(),
        }
    }
}

fn to_u64(value: usize) -> u64 {
    u64::try_from(value).expect("usize fits u64")
}

/// Writes one file per 60 s window, named by window number so lexical order is time order.
pub fn generate(dir: &Path, mut rng: Rng, size: Size, start: u64) -> io::Result<Tally> {
    let traces = Traces::new(&mut rng);
    let mut tally = Tally::default();
    for window in 0..size.minutes() {
        let bytes = traces
            .window(window, start, &mut rng, &mut tally)
            .encode_to_vec();
        tally.bytes += bytes.len() as u64;
        fs::write(dir.join(format!("{window:06}.pb")), bytes)?;
    }
    Ok(tally)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    fn is_traefik(resource: &Resource) -> bool {
        resource.attributes.iter().any(|kv| kv.key == "process.pid")
    }

    #[test]
    fn day_size_matches_oracle1_within_20_percent() {
        let spans = SPANS_PER_WINDOW as f64 * Size::Day.minutes() as f64;
        assert!(
            (spans - 532_694.0).abs() <= 532_694.0 * 0.2,
            "spans per day {spans}"
        );
    }

    #[test]
    fn a_child_of_a_one_nanosecond_parent_stays_inside_it() {
        let mut rng = Rng::new(5);
        let parent = Traces::build(&[1; 16], Vec::new(), "p", KIND_SERVER, (10, 11), &mut rng);
        let child = Traces::child(&[1; 16], &parent, "c", KIND_INTERNAL, &mut rng);
        assert_eq!(
            (child.start_time_unix_nano, child.end_time_unix_nano),
            (10, 11)
        );
        assert_eq!(child.parent_span_id, parent.span_id);
    }

    #[test]
    fn a_trace_that_does_not_fit_becomes_a_smaller_app_trace() {
        let mut rng = Rng::new(3);
        for remaining in 1..=8 {
            for _ in 0..2000 {
                let planned = plan(&mut rng, remaining);
                assert!(planned.size <= remaining);
                assert!(!planned.traefik || planned.size == 2);
            }
        }
        assert_eq!(plan(&mut Rng::new(3), 1).size, 1);
    }

    #[test]
    fn trace_shapes_match_oracle1() {
        let mut rng = Rng::new(7);
        let traces = Traces::new(&mut rng);
        let mut tally = Tally::default();
        let mut by_trace: BTreeMap<Vec<u8>, Vec<Span>> = BTreeMap::new();
        let mut traefik_traces = BTreeSet::new();
        let mut span_ids = BTreeSet::new();
        for window in 0..60 {
            let request = traces.window(window, 0, &mut rng, &mut tally);
            let mut in_window = 0;
            for resource_spans in &request.resource_spans {
                let traefik = is_traefik(resource_spans.resource.as_ref().unwrap());
                for span in resource_spans.scope_spans.iter().flat_map(|s| &s.spans) {
                    in_window += 1;
                    assert!(span_ids.insert(span.span_id.clone()), "span ids are unique");
                    if traefik {
                        traefik_traces.insert(span.trace_id.clone());
                    }
                    by_trace
                        .entry(span.trace_id.clone())
                        .or_default()
                        .push(span.clone());
                }
            }
            assert_eq!(in_window, SPANS_PER_WINDOW);
        }
        assert_eq!(tally.traces, to_u64(by_trace.len()));
        assert_eq!(tally.spans, to_u64(60 * SPANS_PER_WINDOW));
        assert!(!traefik_traces.is_empty());
        for (id, spans) in &by_trace {
            let roots = spans.iter().filter(|s| s.parent_span_id.is_empty()).count();
            assert_eq!(roots, 1);
            if traefik_traces.contains(id) {
                assert_eq!(spans.len(), 2);
                assert_eq!(spans[1].name, "ReverseProxy");
            }
            for span in spans {
                assert!(
                    span.start_time_unix_nano > 0
                        && span.end_time_unix_nano >= span.start_time_unix_nano
                );
                if span.parent_span_id.is_empty() {
                    continue;
                }
                let parent = spans
                    .iter()
                    .find(|p| p.span_id == span.parent_span_id)
                    .expect("parent is in the same trace");
                assert!(parent.start_time_unix_nano <= span.start_time_unix_nano);
                assert!(span.end_time_unix_nano <= parent.end_time_unix_nano);
            }
        }
        let traefik_share = traefik_traces.len() as f64 * 100.0 / tally.traces as f64;
        assert!(
            (1.0..=3.0).contains(&traefik_share),
            "traefik {traefik_share}"
        );
        let mean = tally.spans as f64 / tally.traces as f64;
        assert!((2.0..=2.5).contains(&mean), "mean spans per trace {mean}");
    }
}
