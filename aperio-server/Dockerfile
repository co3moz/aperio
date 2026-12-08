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

# Runtime Stage
FROM debian:bookworm-slim
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates \
  && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /usr/src/aperio/target/release/aperio-server /app/aperio-server

EXPOSE 8080
ENV PORT=8080
# Every other setting lives in the database under /app/data: mount a volume
# there, and place optional `.so` modules under /app/data/modules/.

CMD ["/app/aperio-server"]
