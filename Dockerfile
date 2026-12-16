# syntax=docker/dockerfile:1
# Multi-stage build: compile in the Rust image, run in a slim image as a non-root user.
FROM rust:1.89-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p vpp-api --bin tpt-vpp

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --home-dir /data --shell /usr/sbin/nologin tpt-vpp \
 && mkdir -p /data && chown tpt-vpp /data
COPY --from=build /src/target/release/tpt-vpp /usr/local/bin/tpt-vpp
ENV TPT_VPP_SQLITE_PATH=/data/tpt-vpp.sqlite3 \
    TPT_VPP_LISTEN=0.0.0.0:8740 \
    TPT_VPP_LOG=info
USER tpt-vpp
WORKDIR /data
VOLUME ["/data"]
EXPOSE 8740
# The API token is supplied at run time (TPT_VPP_API_TOKEN); the image holds no secret.
ENTRYPOINT ["/usr/local/bin/tpt-vpp"]
