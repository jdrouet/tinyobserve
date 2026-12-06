import { check, exactKeys, readUrl, snapshot } from "./logs.js";

const MAX_RANGE = 31 * 86400 * 1000;
const STEPS = [60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 21600, 43200, 86400];
const BY_KIND = {
  gauge: ["avg", "min", "max", "last", "sum"],
  counter: ["rate", "last"],
  updowncounter: ["last", "avg", "min", "max", "sum", "rate"],
  histogram: ["p95", "p50", "p99", "quantile"],
  summary: ["p95", "p50", "p99", "quantile", "avg", "rate"],
};

const AGG_ERROR = "Error: This metric can't use this aggregation (server said: {}). Pick another one.";
const FIELD_ERRORS = [
  ["needs a sum metric", "agg", AGG_ERROR],
  ["need a histogram metric", "agg", AGG_ERROR],
  ["support only quantiles", "agg", AGG_ERROR],
  ["quantile, it has", "agg", AGG_ERROR],
  ["mixes summaries", "agg", AGG_ERROR],
  ["too many steps", "step", "Error: Too many points. Pick a larger step."],
  ["too many groups", "by", "Error: More than 100 groups. Remove a key or add an attribute filter."],
];

export const AGG = {
  avg: "Average",
  min: "Min",
  max: "Max",
  last: "Last value",
  sum: "Sum",
  rate: "Rate per second",
  p50: "p50 (median)",
  p95: "p95",
  p99: "p99",
  quantile: "Other quantile",
};

export const STEP_OPTIONS = [
  [10, "10 seconds"],
  [30, "30 seconds"],
  [60, "1 minute"],
  [300, "5 minutes"],
  [900, "15 minutes"],
  [3600, "1 hour"],
  [21600, "6 hours"],
  [86400, "1 day"],
];

export const aggregationsFor = (kind) => (Object.hasOwn(BY_KIND, kind) ? BY_KIND[kind] : Object.keys(AGG));

export function autoStep(rangeSec) {
  const least = Math.max(60, rangeSec / 200);
  return STEPS.find((step) => step >= least) ?? STEPS[STEPS.length - 1];
}

export function alignStart(start, end, step) {
  const down = Math.floor(start / step) * step;
  return end - down > MAX_RANGE ? Math.ceil(start / step) * step : down;
}

export function stepLabel(seconds) {
  const [size, unit] = [[86400, "day"], [3600, "hour"], [60, "minute"], [1, "second"]].find(([size]) => seconds % size === 0);
  const n = seconds / size;
  return `${n} ${unit}${n === 1 ? "" : "s"}`;
}

// The Logs-only fields are cleared so the shared checks add no Logs filters.
export function readMetricsUrl(search) {
  const params = new URLSearchParams(search);
  const step = params.get("step");
  const quantile = params.get("quantile") ?? "";
  return {
    ...readUrl(search),
    service: "",
    severity: "",
    text: "",
    name: (params.get("name") ?? "").trim(),
    agg: params.get("agg") ?? "",
    quantile: /^-?(\d+(\.\d+)?|\.\d+)(e[+-]?\d+)?$/i.test(quantile) ? quantile : "",
    step: STEP_OPTIONS.some(([seconds]) => String(seconds) === step) ? step : "0",
    by: params.get("by") ?? "",
  };
}

// The field a 400 reply is about and its message, or undefined for any other failure.
export function fieldError({ status, message }) {
  const hit = status === 400 && FIELD_ERRORS.find(([needle]) => message.includes(needle));
  return hit ? [hit[1], hit[2].replace("{}", () => message)] : undefined;
}

export const reviveGroups = (data) => data.groups.forEach((group) => exactKeys(group.labels));

// Returns { errors } or the request body, the URL parameters to keep, the step and the unaligned bounds.
export function buildQuery(form, now) {
  const found = check(form, now);
  const errors = { ...found.errors };
  const name = form.name.trim();
  if (!name) errors.name = "Error: Enter a metric name.";
  let step;
  let from;
  if (found.window) {
    const [start, end] = found.window;
    step = Number(form.step) || autoStep((end - start) / 1000);
    from = alignStart(start, end, step * 1000);
    if (Math.ceil((end - from) / (step * 1000)) > 1000) {
      errors.step = "Error: This step gives more than 1,000 points for this range. Pick a larger step.";
    }
  }
  const q = Number(form.quantile);
  if (form.agg === "quantile" && (form.quantile === "" || !(q >= 0 && q <= 1))) {
    errors.quantile = "Error: Enter a quantile from 0 to 1, for example 0.75.";
  }
  if (Object.keys(errors).length) return { errors };

  const nanos = (ms) => (BigInt(ms) * 1000000n).toString();
  const by = form.by.split(",").map((key) => key.trim()).filter(Boolean);
  const { start_unix_nano: startNano, end_unix_nano: endNano, attributes } = found.body;
  const body = {
    name,
    start_unix_nano: nanos(from),
    end_unix_nano: endNano,
    step_nanos: nanos(step * 1000),
    aggregation: form.agg === "quantile" ? { quantile: q } : form.agg,
  };
  if (attributes) body.attributes = attributes;
  if (by.length) body.by = by;
  const params = snapshot(form);
  params.set("name", name);
  params.set("agg", form.agg);
  if (form.agg === "quantile") params.set("quantile", form.quantile);
  if (form.step !== "0") params.set("step", form.step);
  if (by.length) params.set("by", by.join(","));
  return { body, params, step, bounds: [startNano, endNano] };
}
