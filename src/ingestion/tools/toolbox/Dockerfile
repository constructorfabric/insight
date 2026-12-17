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
    ver="v4.54.3"; \
    case "${arch}" in \
      amd64) YQ_SHA256=129534601871538efe0ba4c5e62a34fb1d5f469bcb975c4fddeb467d82974973 ;; \
      arm64) YQ_SHA256=89f69310b61b68d1245065a1241d1fc843f7a36cd6103ffd77ad987613bd1b67 ;; \
      *) echo "unsupported architecture ${arch}" >&2; exit 1 ;; \
    esac; \
    curl -fsSL -o /tmp/yq "https://github.com/mikefarah/yq/releases/download/${ver}/yq_linux_${arch}"; \
    echo "${YQ_SHA256}  /tmp/yq" | sha256sum -c -; \
    install -m 0755 /tmp/yq /usr/local/bin/yq; \
    rm /tmp/yq

# INVARIANT: change the version and both sha256 values together.
RUN set -eux; \
    arch="$(dpkg --print-architecture)"; \
    ver="v1.37.4"; \
    case "${arch}" in \
      amd64) KUBECTL_SHA256=dbb78632a3ce9f64c5dbe98bf4200d3063ef67f806745cdf95caf0e1497f4ca8 ;; \
      arm64) KUBECTL_SHA256=266da77a984d697e61062c7e37ddfee81b95804913ea7e564a9188a04784d871 ;; \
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
# only reaches the image through an explicit pin.
COPY scripts/bootstrap-db/pins.env /tmp/pins.env
RUN . /tmp/pins.env && \
    pip install --no-cache-dir "dbt-clickhouse==${DBT_CLICKHOUSE_VERSION}" "dbt-core==${DBT_CORE_VERSION}" "certifi==2026.10.19" "pydantic>=2,<3" && \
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
