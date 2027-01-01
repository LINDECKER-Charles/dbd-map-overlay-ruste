# Pinned by digest; Dependabot (docker) moves it.
FROM gcr.io/oss-fuzz-base/base-builder-rust@sha256:b8b9f2da8f7e1a987ab1360e952c0a15caf63e028aa5603a6c335acce298a406

# The image's nightly predates the workspace's rust-version: use a dated one.
ENV RUSTUP_TOOLCHAIN=nightly-2026-12-01
RUN rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal

COPY . $SRC/dbd-map-overlay
WORKDIR $SRC/dbd-map-overlay
COPY .clusterfuzzlite/build.sh $SRC/
