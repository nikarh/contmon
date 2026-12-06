#!/usr/bin/env bash
# Release builds of Contmon (with the frontend embedded), which are also the binaries of the two images. Built twice,
# with zig as the linker: one linked against glibc, which needs glibc 2.28 or later (RHEL/Alma/Rocky 8, Debian 10,
# Ubuntu 18.10 and newer) and gets glibc's allocator, for the default image; and one static, with mimalloc in place of
# musl's allocator (slow, and it keeps the memory a long-running program frees), for the -musl image. The binaries are
# in target/<arch>-unknown-linux-<gnu|musl>/release/contmon; the release files, in out/, are an archive of each:
# contmon-<arch>-linux-gnu.tar.gz and contmon-<arch>-linux-musl.tar.gz, flat (`tar xz contmon` extracts the binary),
# with the binary, the README, the changelog and the licenses, and the SBOM of each, <archive>.spdx.json. Each binary
# carries the list of crates it was built from (cargo-auditable's .dep-v0 section), which `cargo audit bin`, Syft,
# Trivy and Grype read; the SBOM is Syft's reading of it.
#
#   scripts/package.sh [x86_64|aarch64]
#
# The arch is x86_64 by default; aarch64 is cross-built on any host.
#
# Needs zig, cargo-zigbuild, cargo-auditable and syft (mise run package installs them), jq and a built frontend (web/dist).
set -euo pipefail
arch=${1:-x86_64}
case "${arch}" in
  x86_64 | aarch64) ;;
  *) echo "unknown architecture: ${arch}" >&2 && exit 2 ;;
esac
cd "$(dirname "$0")/.."
[[ -f web/dist/index.html ]] || { echo "web/dist is missing: mise run web:build" >&2; exit 1; }
glibc=2.28
musl=${arch}-unknown-linux-musl
gnu=${arch}-unknown-linux-gnu
rustup target add "${musl}" "${gnu}" >/dev/null
# cargo auditable runs `cargo zigbuild` with itself as rustc's wrapper for this workspace's crates, which embeds the
# dependency list in the binary.
cargo auditable zigbuild --locked --release --target "${musl}"
# The suffix sets the oldest glibc the binary runs with.
cargo auditable zigbuild --locked --release --target "${gnu}.${glibc}"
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
# The glibc one asks for no symbol version newer than the floor, and links nothing but glibc's own libraries: a library
# found on the build machine wouldn't be in the image or on the machines it's run on.
newest=$(readelf -W -V "${bin_gnu}" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -1)
[[ "$(printf '%s\n' "${newest}" "${glibc}" | sort -V | tail -1)" == "${glibc}" ]] || {
  echo "${bin_gnu} needs glibc ${newest}, newer than ${glibc}" >&2
  exit 1
}
needed=$(readelf -d "${bin_gnu}" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')
others=$(grep -Ev '^(libc|libm|libpthread|libdl|librt)\.so\.[0-9]+$|^ld-linux' <<<"${needed}" || true)
[[ -z "${others}" ]] || { echo "${bin_gnu} links more than glibc: ${others//$'\n'/ }" >&2; exit 1; }
# Both carry their dependency list (stripping keeps the section).
for binary in "${bin_musl}" "${bin_gnu}"; do
  readelf -S -W "${binary}" | grep -q ' \.dep-v0 ' || { echo "${binary} has no dependency list" >&2; exit 1; }
done
# Stripped, so no symbols: mimalloc's messages are in the binary only if it is.
grep -qa 'mimalloc: error' "${bin_musl}" || { echo "${bin_musl} has no mimalloc" >&2; exit 1; }

# Only this arch's files are replaced: the other arch's stay.
mkdir -p out
rm -f out/contmon-"${arch}"-linux-*
for libc in gnu musl; do
  name=contmon-${arch}-linux-${libc}
  bin=bin_${libc}
  stage=target/package/${name}
  rm -rf "${stage}"
  mkdir -p "${stage}"
  install -m 0755 "${!bin}" "${stage}/contmon"
  install -m 0644 README.md CHANGELOG.md LICENSE-MIT LICENSE-APACHE "${stage}/"
  # The same files give the same archive: no owner, times or order of the machine it was made on.
  tar -C "${stage}" --owner=0 --group=0 --numeric-owner --sort=name --mtime=@0 -c contmon README.md CHANGELOG.md \
    LICENSE-MIT LICENSE-APACHE | gzip -n > "out/${name}.tar.gz"
  sbom=out/${name}.tar.gz.spdx.json
  SYFT_CHECK_FOR_APP_UPDATE=false syft scan -q "out/${name}.tar.gz" -o "spdx-json=${sbom}"
  jq -e '[.packages[] | select(.name == "contmon")] | length == 1' "${sbom}" > /dev/null \
    || { echo "${sbom} doesn't list the contmon crate" >&2; exit 1; }
done
echo "${version}:" out/contmon-"${arch}"-linux-*
