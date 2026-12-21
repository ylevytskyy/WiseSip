# The image scripts/dotnet.sh runs `dotnet` in (M8.1). linux/arm64 on this Mac's Docker.
# .NET 10 is the current long-term-support release (Microsoft's support policy page, read 2026-11-20); the SDK image
# tag is mcr.microsoft.com/dotnet/sdk:10.0. It holds the tools; the repository and the caches are mounted at run time.
FROM mcr.microsoft.com/dotnet/sdk:10.0

ENV DEBIAN_FRONTEND=noninteractive \
    RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH \
    DOTNET_NOLOGO=1 \
    DOTNET_CLI_TELEMETRY_OPTOUT=1 \
    DOTNET_SKIP_FIRST_TIME_EXPERIENCE=1

# A C compiler (gcc builds the layout program and the native library's linker step), curl for rustup, git for cargo.
RUN apt-get update \
 && apt-get install -y --no-install-recommends build-essential ca-certificates curl git pkg-config procps \
 && rm -rf /var/lib/apt/lists/* \
 && git config --system --add safe.directory '*'

# The stable toolchain of rust-toolchain.toml (with its components).
RUN curl -fsSL --retry 3 https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal \
      --default-toolchain stable -c clippy -c rustfmt \
 && chmod -R a+rwX "$RUSTUP_HOME" "$CARGO_HOME"

# The run's user is the host's, so what the image holds for it to write is open to all.
RUN mkdir -p /work && chmod 0777 /work
WORKDIR /work
CMD ["bash"]
