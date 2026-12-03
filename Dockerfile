# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
#
# One Dockerfile for every Portitor image (ADR 0003). Each image is a build
# target named after its component:
#   docker build --target portitor-connector -t portitor-connector .
#   docker build --target portitor-identity -t portitor-identity .
#   docker build --target portitor-issuer -t portitor-issuer .
#   docker build --target portitor-console -t portitor-console .
# Without --target, Docker builds the last one, portitor-connector.
#
# The binaries are built beforehand as static musl executables and copied to
# dist/<arch>/ (amd64 or arm64), for example:
#   cargo build --release --target x86_64-unknown-linux-musl -p portitor-connector -p portitor-identity -p portitor-issuer
#   mkdir -p dist/amd64 && cp target/x86_64-unknown-linux-musl/release/portitor-{connector,identity,issuer} dist/amd64/
# An image holds only its binary and the CA certificate bundle: no shell, no
# package manager, no libc. The console is the exception: it is files on
# nginx (see its target). With nothing to run inside the image, buildx
# builds every platform without emulation.
#
# Health (ADR 0023): each binary's `health` subcommand calls its own
# GET /api/check/readiness on the management port (PORTITOR_MANAGEMENT_BIND;
# 0.0.0.0 is called as 127.0.0.1) and exits 0 on HTTP 200, 1 otherwise, so
# HEALTHCHECK needs no shell or curl. The management port always listens,
# with or without PORTITOR_MANAGEMENT_API_KEY_FILE. While starting
# (--start-period), a check runs every 2 s (--start-interval) and a failure
# does not count; the connector's start check of its own identity may take
# up to about 30 s.

# CA certificates (Mozilla's bundle as packaged by Debian, MPL-2.0) so the
# components can verify https addresses. Taken from distroless static,
# pinned by digest and updated by Dependabot; nothing runs in it.
FROM gcr.io/distroless/static-debian12:latest@sha256:d75cdd72874d4790092fcb1b058493ecf6bb5bf2b2b897045b00ff01d91843f2 AS certs

# What every image shares: labels, CA bundle, a writable /data, the user.
FROM scratch AS base
# Set by the release workflow; "dev" and empty values mark a local build.
ARG VERSION=dev
ARG REVISION=""
ARG CREATED=""
# OCI image annotations (pre-defined keys):
# https://github.com/opencontainers/image-spec/blob/main/annotations.md
# Each component sets its own title and description below.
LABEL org.opencontainers.image.authors="Portitor contributors" \
      org.opencontainers.image.vendor="Portitor contributors" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.url="https://github.com/brunopacheco1/portitor" \
      org.opencontainers.image.source="https://github.com/brunopacheco1/portitor" \
      org.opencontainers.image.documentation="https://github.com/brunopacheco1/portitor/tree/main/docs" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}" \
      org.opencontainers.image.created="${CREATED}"
COPY --from=certs /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
# State is kept in a SQLite file. /data is owned by the runtime user;
# mount a volume there so the file survives a new container.
COPY --from=certs --chown=65532:65532 /home/nonroot /data
VOLUME /data
USER 65532:65532

# Identity: DID document, Secure Token Service and credential service (DCP, ADR 0015).
FROM base AS portitor-identity
ARG TARGETARCH
LABEL org.opencontainers.image.title="portitor-identity" \
      org.opencontainers.image.description="Portitor identity: DID document, STS and credential service (DCP 1.0)"
COPY dist/${TARGETARCH}/portitor-identity /portitor-identity
# no PORTITOR_DB_FILE here: it would conflict with PORTITOR_DATABASE_URL (ADR 0029);
# the SQLite default is already /data/portitor-identity.db
# 8090: DID document, STS and credential service. 8091: health checks, and the
# management API when PORTITOR_MANAGEMENT_API_KEY_FILE is set; it listens on
# 127.0.0.1 unless PORTITOR_MANAGEMENT_BIND says otherwise.
EXPOSE 8090 8091
HEALTHCHECK --interval=30s --timeout=5s --retries=3 --start-period=60s --start-interval=2s \
  CMD ["/portitor-identity", "health"]
ENTRYPOINT ["/portitor-identity"]

# Issuer: issues and revokes credentials for a dataspace authority (DCP, ADR 0018).
# One per dataspace, run by the authority; never on a participant's host.
FROM base AS portitor-issuer
ARG TARGETARCH
LABEL org.opencontainers.image.title="portitor-issuer" \
      org.opencontainers.image.description="Portitor issuer: issues and revokes credentials for a dataspace authority (DCP 1.0)"
COPY dist/${TARGETARCH}/portitor-issuer /portitor-issuer
# no PORTITOR_DB_FILE here: it would conflict with PORTITOR_DATABASE_URL (ADR 0029);
# the SQLite default is already /data/portitor-issuer.db
# 8070: DID document, issuer metadata, credential requests and status, status
# lists. 8071: health checks, and the management API when
# PORTITOR_MANAGEMENT_API_KEY_FILE is set; it listens on 127.0.0.1 unless
# PORTITOR_MANAGEMENT_BIND says otherwise.
EXPOSE 8070 8071
HEALTHCHECK --interval=30s --timeout=5s --retries=3 --start-period=60s --start-interval=2s \
  CMD ["/portitor-issuer", "health"]
ENTRYPOINT ["/portitor-issuer"]

# Console: the operator's web pages, served by nginx behind oauth2-proxy
# (ADR 0035). Not built on `base`: it needs nginx, so it starts from the
# unprivileged nginx image (user 101), pinned by digest and updated by
# Dependabot. Only files are copied in; nothing runs at build time, so
# buildx needs no emulation here either. It holds no key and no token.
# nginx's entrypoint runs 40-portitor-console.sh, which writes the
# forwarding rules to /tmp from the PORTITOR_CONSOLE_*_URL settings, so
# the root file system may be read-only (with a tmpfs on /tmp).
FROM docker.io/nginxinc/nginx-unprivileged:1.30.6-alpine-slim@sha256:5d8bb9437d74a600ec5dbf90c035451c724dc33eac8d3a71078f6f8612c345f6 AS portitor-console
ARG VERSION=dev
ARG REVISION=""
ARG CREATED=""
LABEL org.opencontainers.image.authors="Portitor contributors" \
      org.opencontainers.image.vendor="Portitor contributors" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.url="https://github.com/brunopacheco1/portitor" \
      org.opencontainers.image.source="https://github.com/brunopacheco1/portitor" \
      org.opencontainers.image.documentation="https://github.com/brunopacheco1/portitor/tree/main/docs" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}" \
      org.opencontainers.image.created="${CREATED}" \
      org.opencontainers.image.title="portitor-console" \
      org.opencontainers.image.description="Portitor console: web pages for the management APIs, behind oauth2-proxy"
COPY console/image/nginx.conf /etc/nginx/nginx.conf
COPY --chmod=0755 console/image/40-portitor-console.sh /docker-entrypoint.d/40-portitor-console.sh
COPY console/index.html console/connector.html console/identity.html console/issuer.html /usr/share/nginx/html/
COPY console/css/ /usr/share/nginx/html/css/
COPY console/js/ /usr/share/nginx/html/js/
USER 101:101
# 8080: the pages and /api/<component>/v1/; reach it through oauth2-proxy only.
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --retries=3 --start-period=10s \
  CMD ["wget", "-q", "-O", "/dev/null", "http://127.0.0.1:8080/console-health"]
ENTRYPOINT ["/docker-entrypoint.sh"]
CMD ["nginx", "-g", "daemon off;"]

# Connector: DSP control plane and the built-in data plane.
FROM base AS portitor-connector
ARG TARGETARCH
LABEL org.opencontainers.image.title="portitor-connector" \
      org.opencontainers.image.description="Portitor connector for the Dataspace Protocol (DSP 2025-1)"
COPY dist/${TARGETARCH}/portitor-connector /portitor-connector
# no PORTITOR_DB_FILE here: it would conflict with PORTITOR_DATABASE_URL (ADR 0029).
# The SQLite default "portitor.db" is relative to the working directory: /data.
WORKDIR /data
# 8080: DSP. 8081: health checks, and the management API when
# PORTITOR_MANAGEMENT_API_KEY_FILE is set; it listens on 127.0.0.1 unless
# PORTITOR_MANAGEMENT_BIND says otherwise.
EXPOSE 8080 8081
HEALTHCHECK --interval=30s --timeout=5s --retries=3 --start-period=60s --start-interval=2s \
  CMD ["/portitor-connector", "health"]
ENTRYPOINT ["/portitor-connector"]
