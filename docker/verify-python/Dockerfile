# The image scripts/verify-python-linux.sh runs in (M6.5). linux/arm64 on this Mac's Docker.
# It holds the tools; the repository, the cache volume and the Docker socket are mounted at run time.
FROM debian:stable

ENV DEBIAN_FRONTEND=noninteractive \
    RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    UV_INSTALL_DIR=/usr/local/bin \
    PATH=/usr/local/cargo/bin:$PATH

# A C compiler (the ABI layout check and the crates' build scripts), the Docker CLI (the harness's docker
# exec and docker inspect of the PBX), procps (pkill), and the system Python that uv uses.
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      bash build-essential ca-certificates cmake curl docker-cli git make pkg-config procps \
      python3 python3-venv \
 && rm -rf /var/lib/apt/lists/* \
 && git config --system --add safe.directory '*'

RUN curl -fsSL --retry 3 https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal \
      --default-toolchain stable \
 && curl -LsSf --retry 3 https://astral.sh/uv/install.sh | sh \
 && chmod -R a+rwX "$RUSTUP_HOME" "$CARGO_HOME"

# The run's user is the host's, so what the image holds for it to write is open to all.
RUN mkdir -p /work && chmod 0777 /work
WORKDIR /work
CMD ["bash"]
