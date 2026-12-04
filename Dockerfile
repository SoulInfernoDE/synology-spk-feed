# syntax=docker/dockerfile:1
# Static musl build, shipped in an empty image: no shell, no package manager,
# only the binary, CA certificates and an empty cache directory.

FROM rust:1-alpine@sha256:8d0e82abfdf9a38071e07cabc5afba4ddbe077631a80e4e742a760c38beadc33 AS build
RUN apk add --no-cache musl-dev cmake make clang perl ca-certificates
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src src
COPY locales locales
RUN cargo build --release --locked \
 && mkdir -p /out/var/cache/spkfeed /out/etc/spkfeed /out/etc/ssl/certs \
 && cp target/release/spkfeed /out/spkfeed \
 && cp /etc/ssl/certs/ca-certificates.crt /out/etc/ssl/certs/

# `docker build --target binary -o out .` writes just the static binary to ./out.
FROM scratch AS binary
COPY --from=build /out/spkfeed /spkfeed

FROM scratch
COPY --from=build --chown=0:0 /out/spkfeed /usr/local/bin/spkfeed
COPY --from=build --chown=0:0 /out/etc /etc
COPY --from=build --chown=65532:65532 /out/var/cache/spkfeed /var/cache/spkfeed
# Without a configuration file the SPKFEED_* variables describe the setup. They
# are listed here so that Container Manager offers them; "-" means "not set".
ENV SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt \
    SPKFEED_CONFIG=/etc/spkfeed/config.toml \
    SPKFEED_SOURCE_URL=- \
    SPKFEED_REPOS=- \
    SPKFEED_TOKEN=- \
    SPKFEED_PUBLIC_URL=- \
    SPKFEED_EXCLUDE_VERSIONS=- \
    SPKFEED_PRERELEASES=false \
    SPKFEED_PRIVATE=true \
    SPKFEED_BETA=channel
# No USER: container managers without a user setting start it as root. spkfeed
# then makes its data folder its own and gives up root before anything else
# (src/privileges.rs). With `user: "65532:65532"` it starts unprivileged.
EXPOSE 8080
VOLUME ["/var/cache/spkfeed"]
# No HEALTHCHECK: it would start a process every few seconds and can read from
# disk. `spkfeed healthcheck` is there for those who want one.
ENTRYPOINT ["/usr/local/bin/spkfeed"]
CMD ["serve"]
