# Dashboard Build Stage
FROM node:22-bookworm-slim AS dashboard
WORKDIR /usr/src/aperio/aperio-dashboard
COPY aperio-dashboard/package.json aperio-dashboard/package-lock.json ./
RUN npm ci
COPY aperio-dashboard/ ./
RUN npm run build

# Build Stage (glibc so dynamically loaded `.so` modules work via dlopen)
FROM rust:bookworm AS builder
RUN apt-get update \
  && apt-get install -y --no-install-recommends pkg-config libssl-dev \
  && rm -rf /var/lib/apt/lists/*

# The dashboard is built in the Node stage above; build.rs must not re-run npm.
ENV APERIO_SKIP_DASHBOARD_BUILD=1

WORKDIR /usr/src/aperio
COPY Cargo.toml Cargo.lock ./
COPY aperio-abi/ ./aperio-abi/
COPY aperio-sdk/ ./aperio-sdk/
COPY aperio-config/ ./aperio-config/
COPY aperio-server/ ./aperio-server/
COPY aperio-client/Cargo.toml ./aperio-client/
COPY modules/ ./modules/
COPY tests/mock-h2/Cargo.toml ./tests/mock-h2/
RUN mkdir -p aperio-client/src && echo "fn main() {}" > aperio-client/src/main.rs \
  && mkdir -p tests/mock-h2/src && echo "fn main() {}" > tests/mock-h2/src/main.rs

COPY --from=dashboard /usr/src/aperio/aperio-dashboard/dist/ ./aperio-dashboard/dist/
RUN cargo build --locked --release -p aperio-server
# The official modules, each a library of its own. A second invocation so that
# their features are not unified into the server's, as in release.yml.
RUN cargo build --locked --release $(ls modules | sed 's/^/-p /')
# With the checksum sidecar the server asks for before it loads one.
RUN mkdir -p /out/modules \
  && cp target/release/libaperio_mod_*.so /out/modules/ \
  && cd /out/modules \
  && for lib in *.so; do sha256sum "$lib" > "$lib.sha256"; done

# Runtime Stage
FROM debian:bookworm-slim
# `wget` is what a compose healthcheck probes `/aperio/healthz` with; the slim
# image has no HTTP client of its own.
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates wget \
  && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /usr/src/aperio/target/release/aperio-server /app/aperio-server
# Off until a `modules:` setting names them. Not under /app/data, which is a
# volume: what the image put there would be hidden, or outlive the image.
COPY --from=builder /out/modules/ /app/modules/

EXPOSE 8080
ENV PORT=8080
# Every other setting lives in the database under /app/data: mount a volume
# there. Modules of your own go under /app/data/modules/.

CMD ["/app/aperio-server"]
