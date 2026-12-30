# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0

# Builder image for ClusterFuzzLite: nightly Rust with cargo-fuzz.
# Pinned by digest; Dependabot proposes updates.
FROM gcr.io/oss-fuzz-base/base-builder-rust@sha256:503035e2840f0e084684762b6b1ba4e5bde4a9999f2246ce9d4772f670812ea2
COPY . $SRC/portitor
WORKDIR $SRC/portitor
COPY .clusterfuzzlite/build.sh $SRC/
