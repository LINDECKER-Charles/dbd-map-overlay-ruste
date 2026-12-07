#!/bin/bash -eu
# Builds every cargo-fuzz target of fuzz/ into $OUT (ClusterFuzzLite layout).
cd "$SRC/dbd-map-overlay"
cargo fuzz build --release --debug-assertions
for target in $(cargo fuzz list); do
  cp "fuzz/target/x86_64-unknown-linux-gnu/release/$target" "$OUT/"
done
