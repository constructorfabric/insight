FROM rust:1.99-bookworm@sha256:e6f2cff35d0f309acf8433b4f05878ed77092602c5065cc81801177da0bb3a9c

ARG CARGO_WATCH_VERSION=8.5.3

RUN apt-get update && \
    apt-get install -y --no-install-recommends protobuf-compiler libprotobuf-dev pkg-config libssl-dev && \
    rm -rf /var/lib/apt/lists/* && \
    cargo install cargo-watch --locked --version "${CARGO_WATCH_VERSION}"

WORKDIR /workspace

# /target and the cargo caches are named volumes. Docker seeds a fresh volume
# from the image path, ownership included, so these must belong to the runtime
# user before the volume is created.
RUN useradd -U -u 1000 -m appuser \
    && mkdir -p /target /usr/local/cargo/registry /usr/local/cargo/git \
    && chown -R 1000:1000 /target /usr/local/cargo/registry /usr/local/cargo/git
USER 1000
