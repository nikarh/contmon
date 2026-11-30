# The binary built on the host (a static one), as the release image has it.
FROM alpine:3 AS dirs
RUN mkdir -p /rootfs/data && chmod 1777 /rootfs/data

FROM scratch
COPY --from=dirs /rootfs/ /
COPY contmon /contmon
USER 65534:65534
EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=5s --start-period=10s --start-interval=1s CMD ["/contmon", "healthcheck"]
ENTRYPOINT ["/contmon"]
