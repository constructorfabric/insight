# INVARIANT: this default matches the major-7 row in
# deploy/gitops/environments/local/airbyte-manifest-versions.sql.
ARG BASE_IMAGE=airbyte/source-declarative-manifest:7.51.3@sha256:0a0d8aafeab32e19714a774dc909a52502d27b8fb99903c6eb61ef942b51c137
FROM ${BASE_IMAGE}
ARG AIRBYTE_COMMAND=source-declarative-manifest
ENV AIRBYTE_COMMAND=${AIRBYTE_COMMAND}

COPY entrypoint.sh /usr/local/bin/airbyte_entrypoint.sh

# Every mount this image is given is read-only and its output goes to stdout,
# so it needs no writable path of its own.
USER 1000

ENTRYPOINT ["/bin/sh", "/usr/local/bin/airbyte_entrypoint.sh"]
