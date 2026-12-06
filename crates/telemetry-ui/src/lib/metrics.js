import { readUrl } from "./logs.js";

const MAX_RANGE = 31 * 86400 * 1000;
const STEPS = [60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 21600, 43200, 86400];
const BY_KIND = {
  gauge: ["avg", "min", "max", "last", "sum"],
  counter: ["rate", "last"],
  updowncounter: ["last", "avg", "min", "max", "sum", "rate"],
  histogram: ["p95", "p50", "p99", "quantile"],
  summary: ["p95", "p50", "p99", "quantile", "avg", "rate"],
};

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
    quantile: /^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?$/i.test(quantile) ? quantile : "",
    step: STEP_OPTIONS.some(([seconds]) => String(seconds) === step) ? step : "0",
    by: params.get("by") ?? "",
  };
}
