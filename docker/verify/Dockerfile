# The image scripts/verify-linux.sh runs scripts/verify-mvp.sh in (M7 slice 6). linux/arm64 on this Mac's Docker.
# It holds the tools; the repository, the caches and the Docker socket are mounted at run time.
FROM debian:stable

ENV DEBIAN_FRONTEND=noninteractive \
    RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH

# build tools (JM, libFuzzer's C++), cmake/make/git/patch (scripts/h264/build-*.sh), curl/unzip/python3
# (fetch-conformance.sh, make-synthetic.sh), ffmpeg (the oracle of cargo test and make-g711-vectors.sh),
# the Docker CLI (the harness's docker exec and docker inspect), procps (pkill in the harness).
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      bash build-essential ca-certificates cmake curl docker-cli ffmpeg git make patch pkg-config procps \
      python3 unzip xz-utils \
 && rm -rf /var/lib/apt/lists/* \
 && git config --system --add safe.directory '*'

# The stable toolchain of rust-toolchain.toml (with its components), and nightly for cargo-fuzz.
RUN curl -fsSL --retry 3 https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal \
      --default-toolchain stable -c clippy -c rustfmt \
 && rustup toolchain install nightly --profile minimal \
 && cargo install --locked cargo-fuzz@0.13.2 cargo-deny@0.20.2 \
 && rm -rf "$CARGO_HOME/registry" "$CARGO_HOME/git" \
 && chmod -R a+rwX "$RUSTUP_HOME" "$CARGO_HOME"

# The run's user is the host's, so what the image holds for it to write is open to all.
RUN mkdir -p /work && chmod 0777 /work
WORKDIR /work
CMD ["bash"]
