ARG TARGETARCH

FROM --platform=$BUILDPLATFORM lukemathwalker/cargo-chef:0.1.78-rust-1.100.1-bookworm@sha256:1308c6c67cdc495e5ac02c7d6f650e6a406d152d7b1a15062b5a1d4d708c416c AS chef-base

# protobuf-compiler: grpc-hub -> prost-build. cmake + libcurl headers: the
# authenticator vendors librdkafka, whose OAUTHBEARER path needs curl/curl.h.
RUN apt-get update && \
    apt-get install -y --no-install-recommends protobuf-compiler libprotobuf-dev cmake libcurl4-openssl-dev && \
    rm -rf /var/lib/apt/lists/*

WORKDIR /build

ENV PKG_CONFIG_ALLOW_CROSS=1

FROM chef-base AS chef-amd64
ENV CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu \
    CROSS_PACKAGES="gcc-x86-64-linux-gnu g++-x86-64-linux-gnu libc6-dev-amd64-cross" \
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc \
    CC_x86_64_unknown_linux_gnu=x86_64-linux-gnu-gcc \
    CXX_x86_64_unknown_linux_gnu=x86_64-linux-gnu-g++ \
    AR_x86_64_unknown_linux_gnu=x86_64-linux-gnu-ar \
    PKG_CONFIG_LIBDIR_x86_64_unknown_linux_gnu=/usr/lib/x86_64-linux-gnu/pkgconfig:/usr/share/pkgconfig

FROM chef-base AS chef-arm64
ENV CARGO_BUILD_TARGET=aarch64-unknown-linux-gnu \
    CROSS_PACKAGES="gcc-aarch64-linux-gnu g++-aarch64-linux-gnu libc6-dev-arm64-cross" \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
    CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc \
    CXX_aarch64_unknown_linux_gnu=aarch64-linux-gnu-g++ \
    AR_aarch64_unknown_linux_gnu=aarch64-linux-gnu-ar \
    PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu=/usr/lib/aarch64-linux-gnu/pkgconfig:/usr/share/pkgconfig

# INVARIANT: the cross toolchain and target libraries come from the same Debian
# release as the runtime base, so the binary links against a glibc it finds.
FROM chef-${TARGETARCH} AS chef
ARG TARGETARCH
ARG BUILDARCH
RUN set -eux; \
    cross=""; \
    if [ "${TARGETARCH}" != "${BUILDARCH}" ]; then \
      dpkg --add-architecture "${TARGETARCH}"; \
      cross="${CROSS_PACKAGES}"; \
    fi; \
    apt-get update; \
    apt-get install -y --no-install-recommends ${cross} \
      "libssl-dev:${TARGETARCH}" "libcurl4-openssl-dev:${TARGETARCH}" "zlib1g-dev:${TARGETARCH}"; \
    rm -rf /var/lib/apt/lists/*; \
    rustup target add "${CARGO_BUILD_TARGET}"

FROM chef-base AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS cooker
COPY --from=planner /build/recipe.json recipe.json
RUN cargo chef cook --release --locked --target "${CARGO_BUILD_TARGET}" --recipe-path recipe.json

FROM cooker AS build-analytics
COPY . .
RUN cargo build --release --locked --bin analytics && \
    install -D "target/${CARGO_BUILD_TARGET}/release/analytics" /build/out/analytics

FROM cooker AS build-authenticator
COPY . .
RUN cargo build --release --locked --bin authenticator && \
    install -D "target/${CARGO_BUILD_TARGET}/release/authenticator" /build/out/authenticator

FROM cooker AS build-identity-resolution
COPY . .
RUN cargo build --release --locked --bin identity-resolution && \
    install -D "target/${CARGO_BUILD_TARGET}/release/identity-resolution" /build/out/identity-resolution

FROM cooker AS build-git-cli-proxy
COPY . .
RUN cargo build --release --locked --bin git-cli-proxy && \
    install -D "target/${CARGO_BUILD_TARGET}/release/git-cli-proxy" /build/out/git-cli-proxy

FROM cooker AS build-connectors
COPY . .
RUN cargo build --release --locked --bin connectors && \
    install -D "target/${CARGO_BUILD_TARGET}/release/connectors" /build/out/connectors

FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS watchexec

ARG TARGETARCH
ARG WATCHEXEC_VERSION=2.3.2

RUN set -eux; \
    case "${TARGETARCH:-amd64}" in \
      amd64) WX_ARCH=x86_64-unknown-linux-musl; WX_SHA256=2e72e56f722212558ce53d71c13d069f469c8113396da09d8ebf122ce6a655a5 ;; \
      arm64) WX_ARCH=aarch64-unknown-linux-musl; WX_SHA256=4e39391a2b75048cccfb7ab85e53241a8a8c9f88259dac0ee612b13d04e0e7e2 ;; \
      *) echo "unsupported TARGETARCH=${TARGETARCH}" >&2; exit 1 ;; \
    esac; \
    apt-get update; \
    apt-get install -y --no-install-recommends ca-certificates curl xz-utils; \
    curl -fsSL -o /tmp/watchexec.tar.xz "https://github.com/watchexec/watchexec/releases/download/v${WATCHEXEC_VERSION}/watchexec-${WATCHEXEC_VERSION}-${WX_ARCH}.tar.xz"; \
    echo "${WX_SHA256}  /tmp/watchexec.tar.xz" | sha256sum -c -; \
    tar -xJ -C /tmp -f /tmp/watchexec.tar.xz; \
    install -m 0755 "/tmp/watchexec-${WATCHEXEC_VERSION}-${WX_ARCH}/watchexec" /usr/local/bin/watchexec

FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS runtime

# WORKAROUND: the pinned base digest keeps this layer cached until the parent
# changes. Bump the epoch so the upgrade runs again when Debian ships a fix.
ARG SECURITY_EPOCH=2026-12-11
RUN echo "security epoch ${SECURITY_EPOCH}" \
    && apt-get update \
    && apt-get upgrade -y --no-install-recommends \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=watchexec /usr/local/bin/watchexec /usr/local/bin/watchexec
COPY --chmod=0755 docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
COPY --chmod=0755 docker-healthcheck.sh /usr/local/bin/docker-healthcheck.sh

WORKDIR /app
RUN useradd -U -u 10001 -m appuser && chown -R 10001:10001 /app
USER 10001

ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]

# WORKAROUND: git-cli-proxy's blob purge needs `git repack --filter --filter-to`
# (git >= 2.43); bookworm ships 2.39 with no backport, trixie ships 2.47. A
# binary built against bookworm's glibc runs on trixie's newer one.
FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS runtime-git

RUN apt-get update && \
    apt-get upgrade -y --no-install-recommends && \
    apt-get install -y --no-install-recommends ca-certificates git && \
    rm -rf /var/lib/apt/lists/*

COPY --from=watchexec /usr/local/bin/watchexec /usr/local/bin/watchexec
COPY --chmod=0755 docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
COPY --chmod=0755 docker-healthcheck.sh /usr/local/bin/docker-healthcheck.sh

WORKDIR /app
RUN useradd -U -u 10001 -m appuser && chown -R 10001:10001 /app
USER 10001

ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]

FROM runtime AS analytics
COPY --from=build-analytics --chown=10001:10001 /build/out/analytics /app/analytics
COPY --from=build-analytics --chown=10001:10001 /build/services/analytics/config/ /app/config/
EXPOSE 8081
HEALTHCHECK --interval=10s --timeout=5s --start-period=30s --retries=3 \
  CMD ["/usr/local/bin/docker-healthcheck.sh", "8081", "/health"]
CMD ["/app/analytics", "--", "/app/analytics", "-c", "/app/config/insight.yaml", "run"]

FROM runtime AS authenticator
COPY --from=build-authenticator --chown=10001:10001 /build/out/authenticator /app/authenticator
COPY --from=build-authenticator --chown=10001:10001 /build/services/authenticator/config/ /app/config/
EXPOSE 8083
HEALTHCHECK --interval=10s --timeout=5s --start-period=30s --retries=3 \
  CMD ["/usr/local/bin/docker-healthcheck.sh", "8083", "/health"]
CMD ["/app/authenticator", "--", "/app/authenticator", "-c", "/app/config/insight.yaml", "run"]

FROM runtime AS identity-resolution
COPY --from=build-identity-resolution --chown=10001:10001 /build/out/identity-resolution /app/identity-resolution
COPY --from=build-identity-resolution --chown=10001:10001 /build/services/identity-resolution/config/ /app/config/
EXPOSE 8082
HEALTHCHECK --interval=10s --timeout=5s --start-period=30s --retries=3 \
  CMD ["/usr/local/bin/docker-healthcheck.sh", "8082", "/health"]
CMD ["/app/identity-resolution", "--", "/app/identity-resolution", "-c", "/app/config/insight.yaml"]

FROM runtime-git AS git-cli-proxy
COPY --from=build-git-cli-proxy --chown=10001:10001 /build/out/git-cli-proxy /app/git-cli-proxy
COPY --from=build-git-cli-proxy --chown=10001:10001 /build/services/git-cli-proxy/config/ /app/config/
EXPOSE 8084
HEALTHCHECK --interval=10s --timeout=5s --start-period=30s --retries=3 \
  CMD ["/usr/local/bin/docker-healthcheck.sh", "8084", "/healthz"]
CMD ["/app/git-cli-proxy", "--", "/app/git-cli-proxy", "-c", "/app/config/insight.yaml"]

FROM runtime AS connectors
COPY --from=build-connectors --chown=10001:10001 /build/out/connectors /app/connectors
COPY --from=build-connectors --chown=10001:10001 /build/services/connectors/config/ /app/config/
EXPOSE 8088
HEALTHCHECK --interval=10s --timeout=5s --start-period=30s --retries=3 \
  CMD ["/usr/local/bin/docker-healthcheck.sh", "8088", "/health"]
CMD ["/app/connectors", "--", "/app/connectors", "-c", "/app/config/insight.yaml", "run"]
