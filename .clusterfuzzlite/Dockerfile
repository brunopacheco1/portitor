# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0

# Builder image for ClusterFuzzLite: nightly Rust with cargo-fuzz.
# Pinned by digest; Dependabot proposes updates.
FROM gcr.io/oss-fuzz-base/base-builder-rust@sha256:d1be371c4cfc63cb13da67c661c551f84817db1e0dca6508818edd180843de60
COPY . $SRC/portitor
WORKDIR $SRC/portitor
COPY .clusterfuzzlite/build.sh $SRC/
