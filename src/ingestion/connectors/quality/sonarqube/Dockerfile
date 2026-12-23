FROM ghcr.io/astral-sh/uv:0.12.17@sha256:10787c682e4184e4f290de1171fd4703dc63de99221f10fe1c99002ce7fa9acc AS lock
WORKDIR /src
COPY pyproject.toml uv.lock ./
RUN ["/uv", "export", "--frozen", "--no-dev", "--no-emit-project", "--output-file", "/requirements.txt"]

FROM airbyte/python-connector-base:4.1.1@sha256:a268b44c733ae699a60f5fbc06a324945dba98945c6e2ab7f8609f2f895b0d28

ARG SECURITY_EPOCH=2026-12-11
RUN echo "security epoch ${SECURITY_EPOCH}" \
    && apt-get update \
    && apt-get upgrade -y --no-install-recommends \
    && rm -rf /var/lib/apt/lists/*

COPY --from=lock /requirements.txt /tmp/requirements.txt
RUN pip install --no-cache-dir --no-deps --require-hashes -r /tmp/requirements.txt \
    && rm /tmp/requirements.txt

COPY pyproject.toml /airbyte/integration_code/
COPY source_sonarqube /airbyte/integration_code/source_sonarqube
RUN pip install --no-cache-dir --no-deps --no-build-isolation /airbyte/integration_code \
    && pip uninstall -y poetry dulwich poetry-plugin-export cachecontrol virtualenv filelock msgpack \
    && ! pip check --no-cache-dir 2>&1 | grep -v \
        -e '^No broken requirements found\.$' \
        -e '^airbyte-cdk [^ ]* has requirement nltk==3\.9\.4, but you have nltk 3\.10\.4\.$' \
        -e '^airbyte-cdk [^ ]* requires orjson, which is not installed\.$'

RUN useradd --create-home --no-log-init --shell /bin/bash airbyte_user
USER airbyte_user

ENV AIRBYTE_ENTRYPOINT="source-sonarqube"
ENTRYPOINT ["source-sonarqube"]
