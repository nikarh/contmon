#!/usr/bin/env bash
# Release builds of Contmon (with the frontend embedded) in out/, which are also the binaries of the two images. Built
# twice, with zig as the linker: contmon-<arch>-linux-gnu, linked against glibc, which needs glibc 2.31 or later (Debian
# 11, Ubuntu 20.04) and gets glibc's allocator, for the default image; and contmon-<arch>-linux-musl, static, with
# mimalloc in place of musl's allocator (slow, and it keeps the memory a long-running program frees), for the -musl
# image. Each also comes as a .tar.gz with the README and the licenses.
#
#   scripts/package.sh [x86_64|aarch64]
#
# The arch is x86_64 by default; aarch64 is cross-built on any host.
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

# Built for the arch it was run on, the binaries checked the version above; for any, that each is an ELF of the arch,
# the glibc one dynamic (its loader is in the image) and the musl one static with mimalloc in it.
case "${arch}" in
  x86_64) machine=x86-64 loader=/lib64/ld-linux-x86-64.so.2 ;;
  aarch64) machine="ARM aarch64" loader=/lib/ld-linux-aarch64.so.1 ;;
esac
check() {
  local description
  description=$(file -b "$1")
  [[ "${description}" == *", ${machine},"* && "${description}" == *"$2"* ]] || {
    echo "$1 isn't ${machine}, $2: ${description}" >&2
    exit 1
  }
}
check "${bin_gnu}" "dynamically linked, interpreter ${loader},"
check "${bin_musl}" "statically linked"
# Stripped, so no symbols: mimalloc's messages are in the binary only if it is.
grep -qa 'mimalloc: error' "${bin_musl}" || { echo "${bin_musl} has no mimalloc" >&2; exit 1; }

# Only this arch's files are replaced: the other arch's stay.
mkdir -p out
rm -f out/contmon-"${arch}"-linux-*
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
echo "${version}:" out/contmon-"${arch}"-linux-*
