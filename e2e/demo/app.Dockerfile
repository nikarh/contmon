# The demo's own images (a shop's storefront, API and worker, and a few tools): the same stand-in under each name and
# version.
FROM alpine:3
ARG TITLE
ARG VERSION
COPY app.sh /usr/local/bin/app
# A layer of its own per version, so that each is built when it is (not when the layers it shares were).
RUN echo "${TITLE} ${VERSION}" > /etc/app-release
LABEL org.opencontainers.image.title="${TITLE}" \
      org.opencontainers.image.version="${VERSION}"
HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --start-interval=1s CMD ["test", "-f", "/tmp/healthy"]
ENTRYPOINT ["app"]
CMD ["serve"]
