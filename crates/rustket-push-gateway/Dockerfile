# The push gateway's container image (docs/push-gateway.md, Releases and images).
#
# Built only by .github/workflows/push-gateway.yml from the static musl binaries of its
# build jobs: the context holds bin/<TARGETARCH>/rustket-push-gateway and
# doc/<TARGETARCH>/{LICENSE,THIRD-PARTY-NOTICES.txt} (amd64, arm64) and nothing else. No
# RUN and no ADD: building an image for another architecture executes
# nothing, so no emulation is needed (the workflow refuses this file if it has either).
#
# The base image has no shell and no package manager; it brings the CA certificates
# (/etc/ssl/certs/ca-certificates.crt), which the gateway reads at start to verify
# Google and Rocket.Chat's gateway, and the user nonroot (65532).
#
# No secret and no configuration is in the image: the configuration file, the path
# secret file and the Firebase service-account key are mounted at run time.

# Pinned by digest (the index of 2026-12-18): look it up again for each release, since
# the CA certificates come from it
# (docker buildx imagetools inspect gcr.io/distroless/static-debian12:nonroot).
FROM gcr.io/distroless/static-debian12:nonroot@sha256:afa5c872c891853ca7fcf1f12c3edb23f7eeef36189728842dd51042ff57f7ab

ARG TARGETARCH
ARG VERSION=unknown
ARG REVISION=unknown
ARG SOURCE=https://github.com/sokolcloud/rustket

LABEL org.opencontainers.image.title="rustket-push-gateway" \
      org.opencontainers.image.description="Push gateway for Rocket.Chat servers: Rustket's Android tokens through Firebase, everything else relayed to Rocket.Chat's gateway" \
      org.opencontainers.image.licenses="MIT" \
      org.opencontainers.image.source="${SOURCE}" \
      org.opencontainers.image.documentation="${SOURCE}/blob/push-gateway-v${VERSION}/docs/push-gateway.md" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}"

# Owned by root, so the user that runs it cannot change it.
COPY --chown=0:0 bin/${TARGETARCH}/rustket-push-gateway /usr/local/bin/rustket-push-gateway
# Its licence and the notices of the software it is built from.
COPY --chown=0:0 doc/${TARGETARCH}/ /usr/share/doc/rustket-push-gateway/

USER 65532:65532
# The port of the documented configuration (listen = "0.0.0.0:8787"); the file decides.
EXPOSE 8787
# The gateway stops on SIGTERM and lets requests in work end for up to 18 s: give
# `docker stop` and Compose more than that (--stop-timeout 20, stop_grace_period: 20s).
STOPSIGNAL SIGTERM
ENTRYPOINT ["/usr/local/bin/rustket-push-gateway"]
CMD ["/etc/rustket-push-gateway/config.toml"]
