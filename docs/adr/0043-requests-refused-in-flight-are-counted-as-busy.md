# Requests refused in flight are counted as busy

Amends ADR 0014. The OTLP server refuses a request with 503 when too many requests are in flight, before it reads the body. That refusal was not counted, so a shed collector looked the same as an idle one in `tinyobserve.ingest.refused`.

1. **A fourth reason.** The OTLP server counts that refusal as `busy` through `Ingest`, which owns the counters. A full writer queue stays `storage_unavailable`.
2. **Still not counted.** Bodies that time out (408) or are too large (413) are client errors and stay uncounted.

Consequences:

- A dashboard or Monitor on `tinyobserve.ingest.refused` without a `reason` filter now also sees `busy`.
