# merk-indexer: ingestion (backfill/tail) and epoch scoring.
# Build from the repository root:
#   docker build -f deploy/indexer.Dockerfile -t merk-indexer .

FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates crates
RUN cargo build --release --locked -p merk-indexer

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/merk-indexer /usr/local/bin/merk-indexer
USER nobody
ENTRYPOINT ["merk-indexer"]
CMD ["tail"]
