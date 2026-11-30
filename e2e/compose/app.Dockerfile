FROM alpine:3
ARG VERSION
LABEL org.opencontainers.image.version=${VERSION}
ENV APP_VERSION=${VERSION}
