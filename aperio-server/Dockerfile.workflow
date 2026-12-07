# syntax=docker/dockerfile:1
#
# Runtime image for aperio-server (single `aperio-server:<version>` distribution).
# Uses glibc (debian:bookworm-slim) so dynamically loaded `.so` modules work
# cleanly via dlopen. Prebuilt binaries are staged into
# `dist-docker/aperio-server-<arch>` (amd64 | arm64) by the Release workflow.
FROM debian:bookworm-slim
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates \
  && rm -rf /var/lib/apt/lists/*

WORKDIR /app
ARG TARGETARCH
COPY --chmod=0755 dist-docker/aperio-server-${TARGETARCH} /app/aperio-server

EXPOSE 8080
ENV PORT=8080
# Every other setting lives in the database under /app/data: mount a volume
# there (and place optional `.so` modules under /app/data/modules/).

CMD ["/app/aperio-server"]
