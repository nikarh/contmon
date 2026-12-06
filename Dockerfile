# syntax=docker/dockerfile:1

# VARIANT=gnu (the default): Contmon linked against glibc, with glibc's loader and the libraries it needs, and nothing
# else. VARIANT=musl: a static musl binary alone, with mimalloc in place of musl's allocator.
ARG VARIANT=gnu

# The frontend is the same for every architecture: build it once, natively.
FROM --platform=$BUILDPLATFORM node:26.13.1-alpine AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

# A static musl binary, built natively for each target platform, with mimalloc in place of musl's allocator.
FROM rust:1.100.0-alpine AS build-musl
RUN apk add --no-cache musl-dev gcc
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml build.rs ./
COPY .cargo .cargo
COPY .sqlx .sqlx
COPY migrations migrations
COPY src src
COPY --from=web /src/web/dist web/dist
# Appended to the version (`--version`), e.g. -dev.205+abc1234 for a build of main (commits up to it, and the commit).
ARG CONTMON_VERSION_SUFFIX=""
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,id=target-musl \
    set -eux; \
    cargo build --locked --release; \
    mkdir -p /rootfs/data; \
    chmod 1777 /rootfs/data; \
    cp target/release/contmon /rootfs/contmon

# Linked against Debian's glibc, built natively for each target platform; the libraries it needs go along, at the
# paths its loader looks in.
FROM rust:1.100.0-slim-trixie AS build-gnu
RUN apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml build.rs ./
COPY .cargo .cargo
COPY .sqlx .sqlx
COPY migrations migrations
COPY src src
COPY --from=web /src/web/dist web/dist
ARG CONTMON_VERSION_SUFFIX=""
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,id=target-gnu \
    set -eux; \
    cargo build --locked --release; \
    mkdir -p /rootfs/data; \
    chmod 1777 /rootfs/data; \
    cp target/release/contmon /rootfs/contmon; \
    for lib in $(ldd /rootfs/contmon | awk '$2 == "=>" {print $3} $1 ~ /^\// {print $1}'); do \
      cp -L --parents "$lib" /rootfs/; \
    done; \
    chroot /rootfs /contmon --version

# /data (1777, copied as contents) holds the database: a new named volume takes its mode, so any uid may write it.
FROM scratch AS musl
COPY --from=build-musl /rootfs/ /

FROM scratch AS gnu
COPY --from=build-gnu /rootfs/ /

FROM ${VARIANT}
LABEL org.opencontainers.image.source="https://github.com/nikarh/contmon" \
      org.opencontainers.image.description="Watches Docker containers: health, restart loops, recreations, image and configuration changes" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0"
USER 65534:65534
EXPOSE 8080
VOLUME /data
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --start-interval=1s CMD ["/contmon", "healthcheck"]
ENTRYPOINT ["/contmon"]
