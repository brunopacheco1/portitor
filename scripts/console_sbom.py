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
from pathlib import Path

DOCKERFILE = Path("Dockerfile")
CONSOLE = Path("console")
# FROM <repository>:<tag>@sha256:<digest> AS portitor-console
FROM_LINE = re.compile(r"^FROM\s+(?P<repository>[^\s:@]+(?:/[^\s:@]+)*):(?P<tag>[^\s@]+)@(?P<digest>sha256:[0-9a-f]{64})\s+AS\s+portitor-console\s*$")


def base_image():
    """The repository, tag and digest of the console's base image."""
    for line in DOCKERFILE.read_text(encoding="utf-8").splitlines():
        found = FROM_LINE.match(line)
        if found:
            return found.group("repository"), found.group("tag"), found.group("digest")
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
    bom = {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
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
