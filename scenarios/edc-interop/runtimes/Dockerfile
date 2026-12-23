# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
#
# The EDC runtimes of the EDC interop test, built from the released EDC
# modules on Maven Central (see gradle.properties). Test-only images.
# One build stage makes the four jars; pick a runtime with --target:
#   docker build --target controlplane -t portitor-scenarios/edc-interop-controlplane .
# The Compose file (../compose.yaml) does this for each service.

# Gradle 9 with JDK 21 (the shadow plugin 9 needs Gradle 9)
FROM docker.io/library/gradle:9.9.4-jdk21@sha256:19299915aea1616dbc8d366516f60ca5f7c0d6f150b36146c9ba00bb801e2ed2 AS build
WORKDIR /src
COPY . .
RUN gradle --no-daemon --quiet shadowJar

FROM docker.io/library/eclipse-temurin:21.0.13.1_2-jre-noble@sha256:24993b031606539deb2743c4623a63285995177fcabbf8f99378a241dddab5f7 AS runtime
WORKDIR /app
# EDC reads its settings from this file (configuration-filesystem); the
# Compose file mounts it
ENV EDC_FS_CONFIG=/config/runtime.properties
ENTRYPOINT ["java", "-jar", "/app/runtime.jar"]

FROM runtime AS controlplane
COPY --from=build /src/controlplane/build/libs/controlplane.jar /app/runtime.jar

FROM runtime AS dataplane
COPY --from=build /src/dataplane/build/libs/dataplane.jar /app/runtime.jar

FROM runtime AS identityhub
COPY --from=build /src/identityhub/build/libs/identityhub.jar /app/runtime.jar

FROM runtime AS issuerservice
COPY --from=build /src/issuerservice/build/libs/issuerservice.jar /app/runtime.jar
