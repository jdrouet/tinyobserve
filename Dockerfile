ARG BINARY=builder

FROM --platform=$BUILDPLATFORM node:26.13.1-alpine@sha256:6bd9ab43c0ec0190ca7b2d193906cb8b7edf6e7f4afa43ddeccd6452710bffb5 AS ui
WORKDIR /ui
COPY crates/telemetry-ui/package.json crates/telemetry-ui/package-lock.json ./
RUN npm ci
COPY crates/telemetry-ui/ ./
RUN npm run build

# Exported on its own, so jobs that run cargo outside Docker can embed the bundle.
FROM scratch AS ui-bundle
COPY --from=ui /ui/build/ /

FROM rust:1.95.0-alpine@sha256:606fd313a0f49743ee2a7bd49a0914bab7deedb12791f3a846a34a4711db7ed2 AS builder
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
COPY --from=ui /ui/build crates/telemetry-ui/build
ENV TINYOBSERVE_REQUIRE_UI=1
# Cargo features added to the defaults, for a measurement of one that is not a default.
ARG FEATURES=
# target/ is a cache mount, so it is not in the layer: the binary is copied out in this RUN.
# Touching the workspace sources makes their crates rebuild; dependencies stay cached.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,sharing=locked \
    find crates -type f -exec touch {} + \
 && cargo build -p tinyobserve --release --locked --features "$FEATURES" \
 && cp target/release/tinyobserve /tinyobserve

# Dev tools for the load stack (ADR 0054, ADR 0055). The release image never includes them.
FROM builder AS dataset-gen
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,sharing=locked \
    cargo build -p tinyobserve-dataset-gen -p tinyobserve-storage-bench --release --locked \
 && cp target/release/tinyobserve-dataset-gen target/release/tinyobserve-storage-bench /usr/local/bin/

# CI builds the binaries first and drops them in prebuilt/<arch>/.
FROM scratch AS prebuilt
ARG TARGETARCH
COPY prebuilt/${TARGETARCH}/tinyobserve /tinyobserve

FROM ${BINARY} AS binary

FROM scratch
COPY --from=binary --chmod=0755 /tinyobserve /usr/bin/tinyobserve
LABEL org.opencontainers.image.source=https://github.com/jdrouet/tinyobserve
USER 10001:10001
WORKDIR /var/lib/tinyobserve
EXPOSE 4318 8080
ENTRYPOINT ["/usr/bin/tinyobserve"]
CMD ["--config", "/etc/tinyobserve/config.toml"]
