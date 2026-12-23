# syntax=docker/dockerfile:1.4
# BioRouter CLI and Server Docker Image
# Multi-stage build for minimal final image size

# Biorouter Copilot's engine (agent-desktop) is part of the CLI image even when no
# desktop is attached. It is built from vendor/agent-desktop in the bullseye image
# the release pins for Linux (glibc 2.31), natively for the image's architecture,
# so the payload is the same one the Linux packages carry and passes the same
# glibc-floor check in `computer-use-runtime.py verify`.
FROM rust:1.92-bullseye AS computer-use-builder
ARG TARGETARCH
WORKDIR /build
# ⚠ Both scripts. `computer-use-runtime.py` loads `vendor-computer-use-source.py`
# by path to verify the vendored tree against its manifest before building, so
# copying only the first leaves the build failing on a missing module. It also
# reads the toolchain channel from rust-toolchain.toml and the workspace version
# from Cargo.toml, which the payload manifest records.
COPY rust-toolchain.toml Cargo.toml ./
COPY scripts/computer-use-runtime.py scripts/computer-use-runtime.py
COPY scripts/vendor-computer-use-source.py scripts/vendor-computer-use-source.py
COPY vendor/agent-desktop vendor/agent-desktop
RUN case "$TARGETARCH" in amd64) HELPER_TARGET=linux-x64 ;; arm64) HELPER_TARGET=linux-arm64 ;; *) echo "Unsupported native helper architecture: $TARGETARCH" >&2; exit 1 ;; esac && \
    rustup toolchain install --no-self-update && \
    BIOROUTER_BUILD_JOBS=2 python3 scripts/computer-use-runtime.py build "$HELPER_TARGET" && \
    cp -a "target/computer-use/$HELPER_TARGET" /computer-use && \
    touch /computer-use.ready

# The small ready files make the native compiler stages run in order.
FROM rust:1.92-bookworm AS builder
COPY --from=computer-use-builder /computer-use.ready /tmp/computer-use.ready

# Install build dependencies. cmake builds the local dictation engine (whisper.cpp) inside
# the biorouter-dictation crate's build script; scripts/check-dictation-build-prereqs.sh
# fails in CI if it goes missing from this stage.
RUN apt-get update && \
    apt-get install -y --no-install-recommends \
    build-essential \
    cmake \
    pkg-config \
    libssl-dev \
    libdbus-1-dev \
    protobuf-compiler \
    libprotobuf-dev \
    ca-certificates \
    && rm -rf /var/lib/apt/lists/*

# Create app directory
WORKDIR /build

# Copy source code
COPY . .

# Build release binaries with optimizations.
# ⚠ Thin LTO, and only the two binaries the runtime stage copies. Fat LTO
# (`CARGO_PROFILE_RELEASE_LTO=true`) held 17 GB to 18 GB in ONE rustc process for
# each of biorouter and biorouterd on linux/arm64, and without `--bin` the
# server package also linked generate_schema and knowledge_ingest_probe, so up
# to three of those links overlapped: 24.6 GB measured in a 4 CPU builder on
# 2026-11-16. The 16 GB arm64 runner was killed there in every nightly run.
# With thin LTO the same builder peaked at 12.3 GB (the core crate's own compile;
# the largest link held 8.4 GB), and the two binaries came out 12% larger.
# scripts/check-docker-build.sh holds both lines.
ENV CARGO_REGISTRIES_CRATES_IO_PROTOCOL=sparse
ENV CARGO_BUILD_JOBS=3
ENV CMAKE_BUILD_PARALLEL_LEVEL=3
ENV CARGO_INCREMENTAL=0
ENV CARGO_PROFILE_RELEASE_DEBUG=0
ENV CARGO_PROFILE_RELEASE_LTO=thin
ENV CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
ENV CARGO_PROFILE_RELEASE_OPT_LEVEL=z
ENV CARGO_PROFILE_RELEASE_STRIP=true
RUN printf 'CMAKE_BUILD_TYPE=Release (checked by scripts/check-dictation-build-prereqs.sh)\n' && \
    cargo build --release --locked --package biorouter-cli --package biorouter-server \
      --bin biorouter --bin biorouterd && \
    touch /build/rust.ready

FROM node:24-bookworm AS web-builder
COPY --from=builder /build/rust.ready /tmp/rust.ready
WORKDIR /build/ui/desktop
COPY ui/desktop/ ./
# Every file outside ui/desktop that the web build reads, each at its place in the
# repository. scripts/check-docker-build.sh runs on every pull request, and its rule 3
# fails when a source in ui/desktop reads a file that is not copied here.
COPY crates/biorouter-mcp/src/a2ui/catalog.json /build/crates/biorouter-mcp/src/a2ui/catalog.json
COPY crates/biorouter-mcp/src/autovisualiser/templates/ /build/crates/biorouter-mcp/src/autovisualiser/templates/
COPY crates/biorouter-mcp/src/autovisualiser/legacy-leaflet.json /build/crates/biorouter-mcp/src/autovisualiser/legacy-leaflet.json
COPY crates/biorouter-mcp/src/autovisualiser/figure/figure-core.mjs \
     crates/biorouter-mcp/src/autovisualiser/figure/figure-style.json \
     crates/biorouter-mcp/src/autovisualiser/figure/look.mjs \
     crates/biorouter-mcp/src/autovisualiser/figure/look-adapters.json \
     crates/biorouter-mcp/src/autovisualiser/figure/look-words.json \
     /build/crates/biorouter-mcp/src/autovisualiser/figure/
COPY crates/biorouter-mcp/src/protected_fields/words.json /build/crates/biorouter-mcp/src/protected_fields/words.json
RUN npm ci && npm run build:web

# Runtime stage - minimal Debian
FROM debian:bookworm-slim@sha256:b1a741487078b369e78119849663d7f1a5341ef2768798f7b7406c4240f86aef

# Install only runtime dependencies
RUN apt-get update && \
    apt-get install -y --no-install-recommends \
    ca-certificates \
    libssl3 \
    libdbus-1-3 \
    libxcb1 \
    at-spi2-core \
    curl \
    git \
    && apt-get clean \
    && rm -rf /var/lib/apt/lists/*

# Copy binary from builder
COPY --from=builder /build/target/release/biorouter /usr/local/bin/biorouter
COPY --from=builder /build/target/release/biorouterd /usr/local/bin/biorouterd
COPY --from=computer-use-builder /computer-use /usr/libexec/biorouter/computer-use
COPY --from=web-builder /build/ui/desktop/src/web /usr/share/biorouter/web

# Create non-root user
RUN useradd -m -u 1000 -s /bin/bash biorouter && \
    mkdir -p /home/biorouter/.config/biorouter /home/biorouter/.local/share/biorouter && \
    chown -R biorouter:biorouter /home/biorouter

# Set up environment
ENV PATH="/usr/local/bin:${PATH}"
ENV HOME="/home/biorouter"

# Switch to non-root user
USER biorouter
WORKDIR /home/biorouter
EXPOSE 8765

# Default to biorouter CLI
ENTRYPOINT ["/usr/local/bin/biorouter"]
CMD ["--help"]

# Labels for metadata
LABEL org.opencontainers.image.title="biorouter"
LABEL org.opencontainers.image.description="Biorouter CLI and browser server"
LABEL org.opencontainers.image.vendor="UCSF Baranzini Lab"
LABEL org.opencontainers.image.source="https://github.com/BaranziniLab/biorouter"
