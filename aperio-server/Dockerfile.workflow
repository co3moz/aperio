# syntax=docker/dockerfile:1
#
# Runtime image for aperio-server (single `aperio-server:<version>` distribution).
# Uses glibc (debian:bookworm-slim) so dynamically loaded `.so` modules work
# cleanly via dlopen. The Release workflow stages the prebuilt binaries into
# `dist-docker/aperio-server-<arch>` (amd64 | arm64), and the official modules
# with their checksum sidecars into `dist-docker/modules-<arch>/`.
FROM debian:bookworm-slim
# `wget` is what a compose healthcheck probes `/aperio/healthz` with; the slim
# image has no HTTP client of its own.
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates wget \
  && rm -rf /var/lib/apt/lists/*

WORKDIR /app
ARG TARGETARCH
COPY --chmod=0755 dist-docker/aperio-server-${TARGETARCH} /app/aperio-server
# Off until a `modules:` setting names them. Not under /app/data, which is a
# volume: what the image put there would be hidden, or outlive the image.
COPY dist-docker/modules-${TARGETARCH}/ /app/modules/

EXPOSE 8080
ENV PORT=8080
# Every other setting lives in the database under /app/data: mount a volume
# there. Modules of your own go under /app/data/modules/.

CMD ["/app/aperio-server"]
