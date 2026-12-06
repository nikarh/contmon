#!/usr/bin/env bash
# Release builds of Contmon (with the frontend embedded) in out/, which are also the binaries of the two images. Built
# twice, with zig as the linker: contmon-<arch>-linux-gnu, linked against glibc, which needs glibc 2.31 or later (Debian
# 11, Ubuntu 20.04) and gets glibc's allocator, for the default image; and contmon-<arch>-linux-musl, static, with
# mimalloc in place of musl's allocator (slow, and it keeps the memory a long-running program frees), for the -musl
# image. Each also comes as a .tar.gz with the README and the licenses.
#
#   scripts/package.sh [x86_64|aarch64]
#
# Needs zig and cargo-zigbuild (mise run package installs them) and a built frontend (web/dist).
set -euo pipefail
arch=${1:-x86_64}
case "${arch}" in
  x86_64 | aarch64) ;;
  *) echo "unknown architecture: ${arch}" >&2 && exit 2 ;;
esac
cd "$(dirname "$0")/.."
[[ -f web/dist/index.html ]] || { echo "web/dist is missing: mise run web:build" >&2; exit 1; }
glibc=2.31
musl=${arch}-unknown-linux-musl
gnu=${arch}-unknown-linux-gnu
rustup target add "${musl}" "${gnu}" >/dev/null
cargo zigbuild --locked --release --target "${musl}"
# The suffix sets the oldest glibc the binary runs with.
cargo zigbuild --locked --release --target "${gnu}.${glibc}"
bin_musl=target/${musl}/release/contmon
bin_gnu=target/${gnu}/release/contmon

version=$(cargo pkgid | sed 's/.*[#@]//')${CONTMON_VERSION_SUFFIX:-}
if [[ "${arch}" == "$(uname -m)" ]]; then
  for binary in "${bin_musl}" "${bin_gnu}"; do
    reported=$("${binary}" --version | awk '{print $2}')
    [[ "${reported}" == "${version}" ]] || { echo "${binary} is ${reported}, expected ${version}" >&2; exit 1; }
  done
fi

rm -rf out
mkdir -p out
for libc in gnu musl; do
  name=contmon-${arch}-linux-${libc}
  bin=bin_${libc}
  cp "${!bin}" "out/${name}"
  stage=target/package/contmon
  rm -rf "${stage}"
  mkdir -p "${stage}"
  cp "${!bin}" README.md LICENSE-MIT LICENSE-APACHE "${stage}/"
  tar -C target/package -czf "out/${name}.tar.gz" contmon
done
echo "${version}:" out/*
