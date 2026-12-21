#!/usr/bin/env python3
"""Check bundled BAAM direct-install pins against public GitHub release assets.

Run with Python 3. With --candidate REGISTRY_ID, print one proposed pin for
maintainer review. The default verifies existing pins only. Both modes make
unauthenticated HTTPS requests and leave all repository files untouched.
"""

import argparse
import hashlib
import io
import json
from pathlib import Path
import re
import stat
import sys
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, ProxyHandler, build_opener
import zipfile


ROOT = Path(__file__).resolve().parents[1]
CATALOG = ROOT / "landing/registry.json"
PINS = ROOT / "crates/biorouter/src/extension_install/baam-archive-digests.json"
DOWNLOAD = re.compile(
    r"https://github\.com/(BaranziniLab/[A-Za-z0-9][A-Za-z0-9.-]{0,99})"
    r"/releases/download/([A-Za-z0-9][A-Za-z0-9.+_-]{0,127})"
    r"/([A-Za-z0-9][A-Za-z0-9_.-]{0,127}\.brxt)"
)
MAX_RELEASE = 1024 * 1024
MAX_ARCHIVE = 12 * 1024 * 1024
MAX_MANIFEST = 256 * 1024


class Rejected(Exception):
    pass


class ReleaseRedirects(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        target = urlsplit(newurl)
        if urlsplit(req.full_url).hostname not in {
            "github.com", "release-assets.githubusercontent.com",
            "objects.githubusercontent.com",
        } or target.scheme != "https" or target.netloc not in {
            "release-assets.githubusercontent.com", "objects.githubusercontent.com",
        }:
            raise Rejected("unexpected GitHub redirect")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def fetch(url, limit):
    opener = build_opener(ProxyHandler({}), ReleaseRedirects())
    with opener.open(url, timeout=15) as response:
        data = response.read(limit + 1)
    if len(data) > limit:
        raise Rejected("GitHub response exceeded the size limit")
    return data


def unique_object(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise Rejected("duplicate JSON fields")
    return result


def decode(data):
    return json.loads(data, object_pairs_hook=unique_object)


def root_file(archive, name):
    matches = [info for info in archive.infolist() if info.filename == name]
    if len(matches) != 1:
        raise Rejected(f"expected one root {name}")
    info = matches[0]
    file_type = stat.S_IFMT(info.external_attr >> 16)
    if (info.orig_filename != name or file_type not in (0, stat.S_IFREG)
            or info.external_attr & 0x10 or not info.file_size):
        raise Rejected(f"expected a nonempty regular {name}")
    return info


def manifest_name(data):
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        root_file(archive, "uv.lock")
        manifest_file = root_file(archive, "manifest.json")
        if manifest_file.file_size > MAX_MANIFEST:
            raise Rejected("manifest exceeds the size limit")
        with archive.open(manifest_file) as stream:
            manifest = decode(stream.read(MAX_MANIFEST + 1))

    name = manifest["name"]
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,127}", name):
        raise Rejected("invalid manifest name")
    settings = manifest.get("env_vars", [])
    if not isinstance(settings, list) or any(
        not isinstance(setting, dict) or setting.get("required", False) is not False
        for setting in settings
    ):
        raise Rejected("manifest has required or invalid settings")
    return name


def verify(entry, expected=None):
    url = entry.get("download", "")
    match = DOWNLOAD.fullmatch(url)
    if entry.get("privacy") != "public" or not match:
        raise Rejected("entry is outside the public first-party catalog")
    repo, tag, filename = match.groups()
    if entry.get("github") != f"https://github.com/{repo}" or entry.get("filename") != filename:
        raise Rejected("catalog repository or filename disagrees with the release URL")

    release = decode(fetch(f"https://api.github.com/repos/{repo}/releases/tags/{tag}", MAX_RELEASE))
    if (release["tag_name"] != tag or release["draft"] is not False
            or release["prerelease"] is not False):
        raise Rejected("expected the exact public stable release tag")
    assets = [asset for asset in release["assets"] if asset["name"] == filename]
    if (len(assets) != 1 or assets[0]["browser_download_url"] != url
            or assets[0]["state"] != "uploaded"):
        raise Rejected("expected one uploaded asset with the catalog name and URL")

    digest = assets[0].get("digest", "")
    if not isinstance(digest, str) or not re.fullmatch(r"sha256:[0-9a-f]{64}", digest):
        raise Rejected("GitHub asset lacks a canonical SHA-256 digest")
    sha256 = digest.removeprefix("sha256:")
    if expected is not None and expected["sha256"] != sha256:
        raise Rejected("bundled pin differs from the GitHub asset digest")

    archive = fetch(url, MAX_ARCHIVE)
    if hashlib.sha256(archive).hexdigest() != sha256:
        raise Rejected("downloaded archive differs from the GitHub asset digest")
    pin = {"name": manifest_name(archive), "sha256": sha256}
    if expected is not None and pin != expected:
        raise Rejected("bundled pin differs from the verified archive")
    return {url: pin}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--candidate", metavar="REGISTRY_ID", help="print a candidate for review")
    args = parser.parse_args()
    try:
        entries = decode(CATALOG.read_bytes())["extensions"]
        if args.candidate is not None:
            matches = [entry for entry in entries if entry["id"] == args.candidate]
            if len(matches) != 1:
                raise Rejected("expected one bundled catalog entry with that ID")
            print(json.dumps(verify(matches[0]), sort_keys=True, indent=2))
        else:
            pins = decode(PINS.read_bytes())
            if not pins:
                raise Rejected("no bundled pins to check")
            for url, expected in sorted(pins.items()):
                matches = [entry for entry in entries if entry.get("download") == url]
                if len(matches) != 1 or not isinstance(expected, dict):
                    raise Rejected("expected one bundled catalog entry per pin")
                verify(matches[0], expected)
            print(f"Verified {len(pins)} bundled BAAM direct-install pins.")
    except Rejected as error:
        print(f"BAAM pin verification failed. {error}", file=sys.stderr)
        return 1
    except Exception:
        # GitHub redirect URLs and parser exceptions can contain untrusted data.
        print("BAAM pin verification failed to read or validate the inputs.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
