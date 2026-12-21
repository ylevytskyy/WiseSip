# The Push Gateway and the push sender in one image (M9.5). Build it from the repository root:
#   docker build -f docker/gateway/Dockerfile -t wisesip-gateway .
# or through compose (docker/gateway/compose.yml). Nothing secret goes into the image: the configuration and the
# key files are mounted when it runs.

FROM rust:1-bookworm AS build
# cmake and clang: aws-lc-sys, under the push sender's TLS, builds with them when it has no prebuilt bindings.
RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake clang \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
# The gateway is a member of the root workspace; the push sender is a Cargo workspace of its own (decision D4).
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    --mount=type=cache,target=/src/push-sender/target \
    cargo build --release --locked -p wisesip-gateway \
 && cargo build --release --locked --manifest-path push-sender/Cargo.toml \
 && install -D target/release/wisesip-gateway /out/wisesip-gateway \
 && install -D push-sender/target/release/wisesip-push-sender /out/wisesip-push-sender

FROM debian:bookworm-slim
# ca-certificates: the push sender trusts the system's roots when it talks to Apple and Google (without them every
# push fails on the certificate). curl: the health checks of compose.yml.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin wisesip \
 && mkdir -p /var/lib/wisesip-gateway /etc/wisesip \
 && chown wisesip:wisesip /var/lib/wisesip-gateway
COPY --from=build /out/wisesip-gateway /out/wisesip-push-sender /usr/local/bin/
USER wisesip
ENTRYPOINT ["wisesip-gateway"]
CMD ["--config", "/etc/wisesip/gateway.toml"]
