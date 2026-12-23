# syntax=docker/dockerfile:1.7

FROM rust:1-trixie AS builder
WORKDIR /app

RUN apt-get update \
    && apt-get install -y --no-install-recommends pkg-config libssl-dev ca-certificates cmake \
    && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY vendor ./vendor

RUN cargo build --locked --release --bin gateway-api

RUN groupadd --system --gid 10001 relayna \
    && useradd --system --uid 10001 --gid 10001 --home-dir /nonexistent --no-create-home relayna

# CVE-2026-146838 affects the CP1255 and CP1258 locale definitions. Distroless
# omits the locale data. Also omit both converters from every shipped layer,
# retaining the original Debian package records and checksums for inspection.
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd AS debian
# Create /app under the same nonroot account as the original image.
WORKDIR /app

# A filtered COPY can follow the base's dangling zoneinfo/localtime symlink
# on Docker's bundled BuildKit. Copy the whole tree and filter it outside
# the shipped layers. This stage only uses tools from the existing Rust image.
FROM rust:1-trixie AS runtime-files
COPY --from=debian / /rootfs/
RUN rm /rootfs/usr/lib/*/gconv/CP1255.so /rootfs/usr/lib/*/gconv/CP1258.so

FROM scratch AS runtime
COPY --from=runtime-files /rootfs/ /

WORKDIR /app

COPY --from=builder /etc/passwd /etc/group /etc/
COPY --from=builder /app/target/release/gateway-api /usr/local/bin/relayna-gateway

# Keep large request/KDF allocations independently reclaimable instead of
# allowing glibc's dynamic threshold to retain them in fragmented heap arenas.
ENV SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt \
    MALLOC_MMAP_THRESHOLD_=131072 \
    GATEWAY_BIND_ADDR=0.0.0.0:8080 \
    GATEWAY_CONTROL_BIND_ADDR=0.0.0.0:8081 \
    LOG_LEVEL=gateway_api=info,gateway_proxy=info

EXPOSE 8080 8081

USER 10001:10001
ENTRYPOINT ["/usr/local/bin/relayna-gateway"]
