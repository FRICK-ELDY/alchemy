# SPDX-License-Identifier: Apache-2.0
# x0168: alchemy-wt-gateway (live-wt) + fixture JWKS serve for Compose site smoke.
# Build context: repository root.
ARG RUST_IMAGE=rust:1-bookworm
ARG RUNTIME_IMAGE=debian:trixie-slim

FROM ${RUST_IMAGE} AS build

RUN apt-get update \
  && apt-get install -y --no-install-recommends pkg-config libssl-dev \
  && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY protocol /src/protocol
COPY wt-gateway /src/wt-gateway

WORKDIR /src/wt-gateway
# sharing=locked: parallel image builds must not race unpacking the same crate cache.
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,target=/src/wt-gateway/target \
    cargo build --release --locked --features live-wt \
      --bin alchemy-wt-gateway \
      --bin alchemy-wt-jwks-serve \
    && cp target/release/alchemy-wt-gateway /tmp/alchemy-wt-gateway \
    && cp target/release/alchemy-wt-jwks-serve /tmp/alchemy-wt-jwks-serve

FROM ${RUNTIME_IMAGE} AS runtime

# curl: smoke waits for loopback agent health via `compose exec wt-gateway`.
# Root retained: Compose bind-mounts host work dirs for certhash / mTLS scratch (UID mismatch).
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates openssl curl \
  && rm -rf /var/lib/apt/lists/*

COPY --from=build /tmp/alchemy-wt-gateway /usr/local/bin/alchemy-wt-gateway
COPY --from=build /tmp/alchemy-wt-jwks-serve /usr/local/bin/alchemy-wt-jwks-serve

ENV WT_GATEWAY_BIND=0.0.0.0:24433
WORKDIR /var/lib/alchemy

CMD ["alchemy-wt-gateway"]
