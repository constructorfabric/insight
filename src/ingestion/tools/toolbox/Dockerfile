FROM python:3.12-slim@sha256:5b5fe805d367f8f5a359ded6ab2652b7f9a206453ee6ee789c0045ba6ec15016

RUN apt-get update && apt-get upgrade -y --no-install-recommends && \
    apt-get install -y --no-install-recommends \
    curl gettext-base jq gnupg lsb-release && \
    rm -rf /var/lib/apt/lists/*

# Node.js (for JWT token generation). Nothing in this image installs a package,
# and npm's own bundled dependency tree is what the image scan reports against.
RUN curl -fsSL https://deb.nodesource.com/setup_24.x | bash - && \
    apt-get install -y --no-install-recommends nodejs && \
    npm cache clean --force && \
    rm -rf /usr/lib/node_modules/npm /usr/bin/npm /usr/bin/npx && \
    rm -rf /var/lib/apt/lists/*

# INVARIANT: change the version and both sha256 values together.
RUN set -eux; \
    arch="$(dpkg --print-architecture)"; \
    ver="v4.55.1"; \
    case "${arch}" in \
      amd64) YQ_SHA256=6e92be74575f4a03255b0aff9f7fcba37071a26c955387d4f62ca21ed4e190e9 ;; \
      arm64) YQ_SHA256=69d0349df0e6b6bcedc7261d4672c09169505fbbbce277e4a20dcec8ee7580e9 ;; \
      *) echo "unsupported architecture ${arch}" >&2; exit 1 ;; \
    esac; \
    curl -fsSL -o /tmp/yq "https://github.com/mikefarah/yq/releases/download/${ver}/yq_linux_${arch}"; \
    echo "${YQ_SHA256}  /tmp/yq" | sha256sum -c -; \
    install -m 0755 /tmp/yq /usr/local/bin/yq; \
    rm /tmp/yq

# INVARIANT: change the version and both sha256 values together.
RUN set -eux; \
    arch="$(dpkg --print-architecture)"; \
    ver="v1.38.0"; \
    case "${arch}" in \
      amd64) KUBECTL_SHA256=1926169e7cc6b4db41157ea544fb523ef2bf610602d2685839e5628fea9c6cdd ;; \
      arm64) KUBECTL_SHA256=221b7e17e75568a6b65f8c73e8c2db5392784c0083328b83e9c80e603817eee0 ;; \
      *) echo "unsupported architecture ${arch}" >&2; exit 1 ;; \
    esac; \
    curl -fsSL -o /tmp/kubectl "https://dl.k8s.io/release/${ver}/bin/linux/${arch}/kubectl"; \
    echo "${KUBECTL_SHA256}  /tmp/kubectl" | sha256sum -c -; \
    install -m 0755 /tmp/kubectl /usr/local/bin/kubectl; \
    rm /tmp/kubectl

# dbt at the pin every dbt step reads (scripts/bootstrap-db/pins.env), so the
# adapter the cluster rig proves is the one the migrate hook runs. certifi is
# pinned beside it: this layer is served from the registry build cache until
# the pins or the line change, so a certifi advisory (GHSA-6q48-6c7w-9gw2)
# only reaches the image through an explicit pin. bullmq runs the BullMQ scripts
# of the tenant delete: keep it at a release whose scripts match the bullmq crate
# of insight-v3-core.
COPY scripts/bootstrap-db/pins.env /tmp/pins.env
RUN . /tmp/pins.env && \
    pip install --no-cache-dir "dbt-clickhouse==${DBT_CLICKHOUSE_VERSION}" "dbt-core==${DBT_CORE_VERSION}" "certifi==2026.10.19" "pydantic>=2,<3" "bullmq==3.6.4" && \
    printf 'PyMySQL==%s --hash=sha256:%s\n' "$PYMYSQL_VERSION" "$PYMYSQL_WHEEL_SHA256" > /tmp/schedule-requirements.txt && \
    pip install --no-cache-dir --no-deps --only-binary=:all: --require-hashes -r /tmp/schedule-requirements.txt && \
    rm /tmp/pins.env /tmp/schedule-requirements.txt

# Copy the ingestion project, minus the sample-data seeder: this image runs
# migrations against real stands, and a demo-data generator does not belong on
# one. The exclusion lives in Dockerfile.dockerignore beside this file, so it
# applies to THIS image only — the seeder's own image (tools/seed/Dockerfile)
# builds from the same context and does carry it.
COPY . /ingestion
WORKDIR /ingestion

# dbt writes logs/ and target/ under the project root, so the tree must belong
# to the runtime user.
RUN useradd -U -u 1000 -m appuser && chown -R 1000:1000 /ingestion
USER 1000
