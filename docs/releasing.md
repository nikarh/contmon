# Releasing

## How a release happens

1. Run the **Create a release PR** workflow (Actions → Create a release PR → patch / minor / major). It bumps the
   version in `Cargo.toml`, regenerates `CHANGELOG.md` with git-cliff from the conventional commits, and opens a pull
   request titled `Release vX.Y.Z` with the release notes as its body.
2. Review and merge it. The **Release** workflow tags the merge commit and creates the GitHub release with the notes.
3. The **Publish** workflow builds the binaries for x86_64 and aarch64, in parallel jobs, with the frontend embedded
   (`mise run package x86_64` and `mise run package aarch64`, with zig and cargo-auditable, which embeds the list of
   crates in each binary: for each arch, one linked against glibc 2.28, one static with musl and mimalloc), wraps each
   in a `FROM scratch` image (the glibc one with glibc's loader and libraries, and the `libc6` package's dpkg record for
   scanners), checks the amd64 ones run read-only without capabilities and reach Docker and that the glibc ones have
   every library their binary needs, pushes them for linux/amd64 and linux/arm64 to `ghcr.io/nikarh/contmon` as `X.Y.Z`,
   `X.Y` and `latest` (glibc) and the same with `-musl`, with BuildKit's SBOM and provenance attestations, signs GitHub
   attestations of the provenance and the SBOM of each image (pushed to the registry too) and each archive, writes
   `SHA256SUMS` and its GPG signature, and uploads everything to the release.

Every push to `main` also updates the `latest` pre-release (the **Latest** workflow): the tag moves to the new
commit, the notes list the unreleased changes, and Publish uploads the same files, signed the same way, with the
version marked as a build of main (`0.1.1-dev.205+abc1234`: the number of commits up to it, then the commit, from
`CONTMON_VERSION_SUFFIX`), and pushes the images as `main`, `sha-<commit>` and the version with `-` for `+`
(`0.1.1-dev.205-abc1234`), and the same with `-musl`. The pre-release is never marked as GitHub's latest release, so
`releases/latest` keeps pointing at the newest `vX.Y.Z`.

Asset names never change, so `https://github.com/nikarh/contmon/releases/latest/download/<name>` always points at the
newest file:

| Asset | Contents |
| --- | --- |
| `contmon-x86_64-linux-gnu.tar.gz`, `contmon-aarch64-linux-gnu.tar.gz` | The binary linked against glibc (2.28 or later) |
| `contmon-x86_64-linux-musl.tar.gz`, `contmon-aarch64-linux-musl.tar.gz` | The static binary (musl, with mimalloc) |
| `contmon-<arch>-linux-<gnu\|musl>.tar.gz.spdx.json` | The SBOM of each archive (SPDX 2.3 JSON, by Syft): the crates its binary is built from |
| `SHA256SUMS`, `SHA256SUMS.asc` | Checksums of all of the above and their detached GPG signature |

Each archive is flat: `contmon` (mode 0755), `README.md`, `CHANGELOG.md`, `LICENSE-MIT` and `LICENSE-APACHE`, so
`curl -L <url> | tar xz contmon` extracts the executable. There are no bare binaries next to them.

Dependabot's pull requests are merged by the **Auto-merge** workflow once every required check is green.

## One-time setup

### Release bot and the `release` environment

The release workflows act as a GitHub App (`nikarh-release-bot`), like the other nikarh repositories: the app needs
*Contents* and *Pull requests* read & write, and to be installed on the repository. The `release` environment
(Settings → Environments) only allows the `main` and `release` branches and `v*` tags, and holds these secrets:

| Secret | Value |
| --- | --- |
| `APP_CLIENT_ID` | The app's client ID (`Iv…`, on the app's settings page) |
| `APP_PRIVATE_KEY` | A private key of the app (PEM) |
| `GPG_PRIVATE_KEY` | ASCII armored private key that signs `SHA256SUMS` |
| `GPG_PASSPHRASE` | Its passphrase |

```sh
gh secret set APP_CLIENT_ID --env release --repo nikarh/contmon --body <client id>
gh secret set APP_PRIVATE_KEY --env release --repo nikarh/contmon < release-bot.private-key.pem
```

### GPG signing key

"contmon releases" (`0713017E40A7EAB192F21513721DD30CD2484D59`, ed25519, until 2029-11-29) is in the maintainer's GPG
keyring, its passphrase in the desktop keyring (`secret-tool lookup service contmon-release-gpg`). The public key is
[`signing-key.asc`](signing-key.asc). To set the secrets again:

```sh
secret-tool lookup service contmon-release-gpg | gh secret set GPG_PASSPHRASE --env release --repo nikarh/contmon
secret-tool lookup service contmon-release-gpg \
  | gpg --batch --pinentry-mode loopback --passphrase-fd 0 --armor \
    --export-secret-keys 0713017E40A7EAB192F21513721DD30CD2484D59 \
  | gh secret set GPG_PRIVATE_KEY --env release --repo nikarh/contmon
```
