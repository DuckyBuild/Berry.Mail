#!/bin/sh
set -eu

target_arch=$1
case "$target_arch" in
    amd64) triple=x86_64-linux-gnu; target=x86_64-unknown-linux-gnu; compiler=gcc-x86-64-linux-gnu ;;
    arm64) triple=aarch64-linux-gnu; target=aarch64-unknown-linux-gnu; compiler=gcc-aarch64-linux-gnu ;;
    *) echo "Unsupported Linux target architecture: $target_arch" >&2; exit 1 ;;
esac
native_arch=$(dpkg --print-architecture)
if [ "$target_arch" = "$native_arch" ]; then
    cargo build --release --locked -p mailserver
    strip -o /tmp/mailserver target/release/mailserver
    exit 0
fi

case "$target_arch" in
    amd64) export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="$triple-gcc" ;;
    arm64) export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER="$triple-gcc" ;;
esac
apt-get update
apt-get install -y --no-install-recommends "$compiler" "libc6-dev-$target_arch-cross"
rustup target add "$target"
cargo build --release --locked --target "$target" -p mailserver
"$triple-strip" -o /tmp/mailserver "target/$target/release/mailserver"
