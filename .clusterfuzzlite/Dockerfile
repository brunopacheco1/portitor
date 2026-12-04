# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0

# Builder image for ClusterFuzzLite: nightly Rust with cargo-fuzz.
# Pinned by digest; Dependabot proposes updates.
FROM gcr.io/oss-fuzz-base/base-builder-rust@sha256:04d8f7402b077287a508306c1c16a2eddef2bcf99f12b6bb0cf7b3e00d904b23
COPY . $SRC/portitor
WORKDIR $SRC/portitor
COPY .clusterfuzzlite/build.sh $SRC/
