# syntax=docker/dockerfile:1
#
# Runtime image for aperio-client. Prebuilt glibc binaries are staged into
# `dist-docker/aperio-client-<arch>` (amd64 | arm64) by the Release workflow.
FROM debian:bookworm-slim
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates \
  && rm -rf /var/lib/apt/lists/*

WORKDIR /app
ARG TARGETARCH
COPY --chmod=0755 dist-docker/aperio-client-${TARGETARCH} /app/aperio-client

# No setting is baked into the image: the environment beats a mounted
# aperio.yaml, so a default here would override the file it is run with.

CMD ["/app/aperio-client"]
