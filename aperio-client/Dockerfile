# Build Stage
FROM rust:bookworm AS builder

WORKDIR /usr/src/aperio
COPY Cargo.toml Cargo.lock ./
COPY aperio-abi/Cargo.toml ./aperio-abi/
COPY aperio-sdk/Cargo.toml ./aperio-sdk/
COPY aperio-config/ ./aperio-config/
COPY aperio-client/ ./aperio-client/
COPY aperio-server/Cargo.toml ./aperio-server/
COPY modules/ ./modules/
COPY tests/mock-h2/Cargo.toml ./tests/mock-h2/
RUN mkdir -p aperio-abi/src && echo "" > aperio-abi/src/lib.rs \
  && mkdir -p aperio-sdk/src && echo "" > aperio-sdk/src/lib.rs \
  && mkdir -p aperio-server/src && echo "fn main() {}" > aperio-server/src/main.rs \
  && mkdir -p tests/mock-h2/src && echo "fn main() {}" > tests/mock-h2/src/main.rs

RUN cargo build --locked --release -p aperio-client

# Runtime Stage
FROM debian:bookworm-slim
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates \
  && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /usr/src/aperio/target/release/aperio-client /app/aperio-client

# No setting is baked into the image: the environment beats a mounted
# aperio.yaml, so a default here would override the file it is run with.

CMD ["/app/aperio-client"]
