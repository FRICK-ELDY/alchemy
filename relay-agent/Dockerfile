# SPDX-License-Identifier: Apache-2.0
# x0168: relay-agent runtime image (Allocation / WT ticket → short-lived mTLS certs).
# Build context: repository root.
ARG RUST_IMAGE=rust:1-bookworm
ARG RUNTIME_IMAGE=debian:trixie-slim

FROM ${RUST_IMAGE} AS build

RUN apt-get update \
  && apt-get install -y --no-install-recommends pkg-config libssl-dev \
  && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY protocol /src/protocol
COPY relay-agent /src/relay-agent

WORKDIR /src/relay-agent
# sharing=locked: parallel image builds must not race unpacking the same crate cache.
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,target=/src/relay-agent/target \
    cargo build --release --locked --bin alchemy-relay-agent \
    && cp target/release/alchemy-relay-agent /tmp/alchemy-relay-agent

FROM ${RUNTIME_IMAGE} AS runtime

# OpenSSL 3.4+ required (x509 -not_before / -not_after). trixie ships 3.5.x.
# Root retained: Compose bind-mounts host TLS/work dirs (UID mismatch on e2e mounts).
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates openssl \
  && rm -rf /var/lib/apt/lists/* \
  && openssl version

COPY --from=build /tmp/alchemy-relay-agent /usr/local/bin/alchemy-relay-agent

ENV RELAY_AGENT_LISTEN=127.0.0.1:27450
WORKDIR /var/lib/alchemy

CMD ["alchemy-relay-agent"]
