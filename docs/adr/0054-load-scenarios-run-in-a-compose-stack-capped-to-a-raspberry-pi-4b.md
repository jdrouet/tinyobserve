# Load scenarios run in a Compose stack capped to a Raspberry Pi 4B

Amended by ADR 0055: with `FULL_STORE=1` a query run starts from a copy of a cached week snapshot instead of an empty store.
Amended by ADR 0056: with `FULL_STORE=1` an ingest or mixed run also starts from a copy of the snapshot.

The oracle2 runner (ADR 0048, ADR 0049) needs one host, ssh access, and a long session to drive it. The maintainer wants a load run that any machine with Docker can start, against a tinyobserve whose resources match the smallest target hardware, a Raspberry Pi 4B.

## Decision

1. **One Compose stack.** `load/compose.yaml` runs tinyobserve from the release Dockerfile, a one-shot `dataset` service that writes the dataset of ADR 0046 into a volume, and k6 from the image pinned in `scripts/load.sh`. k6 starts after the dataset service exits successfully.
2. **tinyobserve is capped, k6 is not.** tinyobserve gets `cpus: 1.2` and 4 GB of memory with no swap. A Pi 4B has 4 Cortex-A72 cores at 1.5 GHz, which together do about the work of 1.2 current x86 cores. `TINYOBSERVE_CPUS` and `TINYOBSERVE_MEMORY` override the caps. k6 runs uncapped so that it is not the limit.
3. **`scripts/load-stack.sh SCENARIO OUT`** sets `START` to now - 1 day, removes the volumes so the store is empty, runs k6 with `docker compose run`, and exits with k6's exit code. The scenario settings of `load/README.md` and `SIZE` pass through from the environment.
4. **The dataset tool is a Dockerfile stage.** The `dataset-gen` stage builds on `builder`, so it reuses the pinned Rust image and its cache. The release image never includes it.
5. **Either storage engine.** `ENGINE` is `sqlite`, the default, or `parquet`, and applies to all three Signals. Any other value exits 2. The suite index records it, and `compare` warns when the two sides differ. An index without the field counts as SQLite.

## Consequences

- A CPU quota is not a slower core. CFS throttles the whole container in 100 ms periods, so tail latency reads higher than on a real Pi. Disk speed is not capped: an SD card or USB disk is slower than most workstation disks.
- k6 and tinyobserve share the host, so a loaded host changes the numbers. Results from this stack are comparable only with runs on the same machine.
- The traffic stays on the Compose network, so latency excludes a real network.
- The oracle2 runner stays the source of committed results in docs/experiments/results/.

## Considered Options

- **An arm64 image under QEMU**: rejected. Emulation is many times slower than a real Pi and its speed depends on the host.
- **A QEMU VM with KVM**: rejected. Its CPU still needs a cgroup cap, so it is no closer to a Pi. It needs `/dev/kvm`, which many machines lack, and an image to build and pin. Its one gain is a disk throttle that works on any host.
- **`cpuset` to pin tinyobserve to cores**: rejected. Core numbers differ between machines.
- **A tmpfs store**: rejected. Its pages count toward the memory cap and it hides disk writes.
