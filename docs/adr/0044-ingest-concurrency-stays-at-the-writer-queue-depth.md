# Ingest concurrency stays at the writer queue depth

The OTLP server processes at most 4 requests at once and refuses the next one with 503 before it reads the body. The value had no measurement behind it. [docs/ingest-concurrency.md](../ingest-concurrency.md) measured caps from 1 to 32 on a VM like the production host, with the systemd memory limit of 256 MiB.

1. **The default stays 4.** It matches the storage writer queue of 4 jobs (ADR 0010). From 4 up, throughput no longer grows, because the single writer is the limit. Above 4, a full writer queue refuses the request after its body was read and decoded, so a CPU-starved host spends work on refused data. Below 4, throughput drops and log requests lose against metric requests.
2. **Memory bounds it too.** With batches near the 4 MiB body cap, the memory peak was 168 MiB at 4 and 205 MiB at 8, against a budget of 200 MiB.
3. **`ingest.max_in_flight` sets it.** The key defaults to 4 and must be at least 1. It lets the stress test sweep the cap without a rebuild, and lets a larger host raise it. Raising it alone moves refusals from `busy` to `storage_unavailable`.

Consequences:

- A host that refuses requests as `busy` lacks CPU or disk speed. A higher cap does not fix that.
- The measurements depend on the VM's CPU share, which changes over time. Repeat them with `scripts/stress-sweep.sh` after a change to the writer or the decoder.

## Considered Options

- **A higher default, such as 8 or 16**: rejected. Same throughput, more memory, and the extra refusals come after decoding.
- **A cap per signal, so logs and metrics cannot starve each other**: not needed at 4, where both signals were refused at the same rate.
- **Queueing a request for a short time instead of refusing it**: not done. The collector already retries a refused batch after 1 second.
