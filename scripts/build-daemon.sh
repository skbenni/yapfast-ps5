#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
sdk="${PS5_PAYLOAD_SDK:-/opt/ps5-payload-sdk}"

if [[ ! -x "$sdk/bin/prospero-clang" ]]; then
  echo "PS5 Payload SDK not found at $sdk (set PS5_PAYLOAD_SDK)" >&2
  exit 1
fi

rustup toolchain install nightly --profile minimal --component rust-src >/dev/null
rustup component add rust-src --toolchain nightly >/dev/null

export CARGO_TARGET_X86_64_SIE_PS5_STD_LINKER="$sdk/bin/prospero-clang"
export "CC_x86_64-sie-ps5-std=$sdk/bin/prospero-clang"
export "AR_x86_64-sie-ps5-std=$sdk/bin/prospero-ar"

cd "$root"
cargo +nightly build \
  -p yapvoice-daemon \
  --features ps5 \
  --target targets/x86_64-sie-ps5-std.json \
  -Z build-std=std,panic_abort \
  --release

elf="$root/target/x86_64-sie-ps5-std/release/yapvoice-daemon"
ls -lh "$elf"
file "$elf" || true
