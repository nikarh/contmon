# syntax=docker/dockerfile:1

# The frontend is the same for every architecture: build it once, natively.
FROM --platform=$BUILDPLATFORM node:26.13.1-alpine AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

# A static musl binary, the frontend embedded.
FROM rust:1.100.0-alpine AS build
RUN apk add --no-cache musl-dev gcc
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml build.rs ./
COPY .cargo .cargo
COPY .sqlx .sqlx
COPY migrations migrations
COPY src src
COPY --from=web /src/web/dist web/dist
# Appended to the version (`--version`), e.g. -dev+abc1234 for a build of a branch.
ARG CONTMON_VERSION_SUFFIX=""
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    set -eux; \
    cargo build --locked --release; \
    mkdir -p /rootfs/data; \
    chmod 1777 /rootfs/data; \
    cp target/release/contmon /rootfs/contmon

FROM scratch
# /data comes with mode 1777: a new named volume takes it, so any uid can write the database.
COPY --from=build /rootfs/ /
LABEL org.opencontainers.image.source="https://github.com/nikarh/contmon" \
      org.opencontainers.image.description="Watches Docker containers: health, restart loops, recreations, image and configuration changes" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0"
USER 65534:65534
EXPOSE 8080
VOLUME /data
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --start-interval=1s CMD ["/contmon", "healthcheck"]
ENTRYPOINT ["/contmon"]
