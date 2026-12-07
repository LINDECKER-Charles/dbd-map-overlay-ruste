# Pinned by digest; Dependabot (docker) moves it.
FROM gcr.io/oss-fuzz-base/base-builder-rust@sha256:6f8e76ed447d22b110c981db608e20d9cd4d3a805d4276f356d28f8462314164

# The image's nightly predates the workspace's rust-version: use a dated one.
ENV RUSTUP_TOOLCHAIN=nightly-2026-12-01
RUN rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal

COPY . $SRC/dbd-map-overlay
WORKDIR $SRC/dbd-map-overlay
COPY .clusterfuzzlite/build.sh $SRC/
