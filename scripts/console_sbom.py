#!/usr/bin/env python3
# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
"""Writes the CycloneDX SBOM of the portitor-console image (ADR 0035).

The console has no Rust code, so cargo-cyclonedx does not describe it.
Its image is the console's own files (Apache-2.0) on the nginx image
named in the Dockerfile, pinned by digest. The SBOM names that base
image by its digest; it does not list the Alpine packages inside it.

Usage: console_sbom.py VERSION > portitor-console-VERSION.cdx.json
Run from the repository root.
"""
import json
import re
import sys
import uuid
from pathlib import Path

DOCKERFILE = Path("Dockerfile")
CONSOLE = Path("console")
# A digest is "sha256:" and 64 lower-case hex digits.
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")


def parse_from_line(line):
    """The repository, tag and digest of a line
    'FROM <repository>:<tag>@sha256:<digest> AS portitor-console', or None.

    Plain string splitting, no regular expression with nested repeats,
    so the time it takes grows only with the length of the line.
    """
    words = line.split()
    if len(words) != 4 or words[0] != "FROM" or words[2] != "AS" or words[3] != "portitor-console":
        return None
    image, _, digest = words[1].partition("@")
    repository, _, tag = image.rpartition(":")
    if not repository or not tag or "/" in tag or not DIGEST.fullmatch(digest):
        return None
    return repository, tag, digest


def base_image():
    """The repository, tag and digest of the console's base image."""
    for line in DOCKERFILE.read_text(encoding="utf-8").splitlines():
        found = parse_from_line(line)
        if found:
            return found
    raise SystemExit("No 'FROM <image>:<tag>@sha256:<digest> AS portitor-console' line in the Dockerfile")


def console_files():
    """The files the image copies from console/, in a stable order."""
    files = []
    for path in sorted(CONSOLE.rglob("*")):
        if path.is_file() and path.suffix in (".html", ".css", ".js", ".conf", ".sh"):
            files.append(path.as_posix())
    return files


def main(argv):
    if len(argv) != 1:
        print(__doc__)
        return 2
    version = argv[0]
    repository, tag, digest = base_image()
    # docker.io/nginxinc/nginx-unprivileged -> namespace nginxinc, name nginx-unprivileged
    path = repository.removeprefix("docker.io/")
    namespace, _, name = path.rpartition("/")
    purl = f"pkg:docker/{namespace}/{name}@{digest.replace(':', '%3A')}?tag={tag}"
    # CycloneDX 1.5 serialNumber: "urn:uuid:" and an RFC 4122 UUID.
    # actions/attest refuses a CycloneDX SBOM without one. A name-based
    # UUID (version 5) of the console version and the base image digest,
    # not a random one, so the same inputs give the same bytes.
    serial = uuid.uuid5(uuid.NAMESPACE_URL, f"https://github.com/brunopacheco1/portitor/portitor-console/{version}/{digest}")
    bom = {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "serialNumber": f"urn:uuid:{serial}",
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "bom-ref": "portitor-console",
                "name": "portitor-console",
                "version": version,
                "description": "Portitor console: web pages for the management APIs, behind oauth2-proxy",
                "licenses": [{"license": {"id": "Apache-2.0"}}],
                "properties": [{"name": "portitor:file", "value": file} for file in console_files()],
            }
        },
        "components": [
            {
                "type": "container",
                "bom-ref": purl,
                "name": name,
                "group": namespace,
                "version": tag,
                "purl": purl,
                "hashes": [{"alg": "SHA-256", "content": digest.removeprefix("sha256:")}],
                # nginx itself; the image's Dockerfiles are Apache-2.0, and the
                # Alpine packages inside keep their own licences (not listed)
                "licenses": [{"license": {"id": "BSD-2-Clause"}}],
                "description": "nginx on Alpine Linux, run as user 101; the packages inside the image are not listed here",
                "externalReferences": [
                    {"type": "website", "url": "https://nginx.org/"},
                    {"type": "vcs", "url": "https://github.com/nginx/docker-nginx-unprivileged"},
                ],
            }
        ],
        "dependencies": [{"ref": "portitor-console", "dependsOn": [purl]}],
    }
    json.dump(bom, sys.stdout, indent=2)
    print()
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
