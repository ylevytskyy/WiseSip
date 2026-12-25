# The CLI built for linux/arm64 and a container on the PBX's own Docker network to run it in. Sourced.
#
# A DTLS call needs this: Asterisk sends its side of the handshake to the address in the client's SDP and learns no
# other from handshake packets, so a client behind Docker Desktop's port forwarding never gets an answer.
# Image: docker/verify-python/Dockerfile, shared with scripts/conformance-in-network.sh, and so is the cache volume.
LINUX_IMAGE="${WISESIP_PYTHON_LINUX_IMAGE:-wisesip-python-linux:latest}"
LINUX_VOLUME="${WISESIP_CONFORMANCE_NET_VOLUME:-wisesip-conformance-net-cache}"
LINUX_BIN=/work/target/release/wisesip

# The image's own toolchain: rust-toolchain.toml would have each new container download components again.
linux_run() {  # <docker run option>... <image> <command>...: with the repository and the caches mounted
  docker run --rm --init --platform linux/arm64 --user "$(id -u):$(id -g)" -v "$PWD:/work" \
    --mount "type=volume,src=$LINUX_VOLUME,dst=/work/target,volume-subpath=target" \
    --mount "type=volume,src=$LINUX_VOLUME,dst=/usr/local/cargo/registry,volume-subpath=cargo-registry" \
    --mount "type=volume,src=$LINUX_VOLUME,dst=/usr/local/cargo/git,volume-subpath=cargo-git" \
    -e HOME=/tmp -e RUSTUP_TOOLCHAIN=stable -e CARGO_TARGET_DIR=/work/target "$@"
}

build_linux_cli() {
  docker build --quiet --platform linux/arm64 -t "$LINUX_IMAGE" docker/verify-python >/dev/null \
    && docker run --rm --platform linux/arm64 -v "$LINUX_VOLUME:/v" "$LINUX_IMAGE" sh -c \
      'cd /v && mkdir -p target cargo-registry cargo-git && chmod a+rwx . target cargo-registry cargo-git' \
    && linux_run "$LINUX_IMAGE" cargo build --quiet --locked --release -p wisesip-cli -p wisesip-testproxy --bin wisesip --bin wisesip-testproxy
}
