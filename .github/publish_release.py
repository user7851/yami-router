"""Publish or resume one tagged Yami Router release using GitHub's REST API."""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
from urllib.parse import quote, urlencode


ARCHIVES = ("yami-router-linux-x86_64.tar.gz", "yami-router-windows-x86_64.zip")
ASSETS = (
    *ARCHIVES,
    *(f"{name}.sha256" for name in ARCHIVES),
    "router_transition.proto",
    "router-transition-reference.md",
    "release-bundle-manifest.json",
)


def gh_api(endpoint, *options):
    return subprocess.run(
        ["gh", "api", endpoint, *options], check=True, stdout=subprocess.PIPE,
    ).stdout


def list_items(api, endpoint):
    for page in json.loads(api(endpoint, "--paginate", "--slurp")):
        yield from page


def verify_tag(api, repo, tag, revision):
    path = f"{repo}/git/ref/tags/{quote(tag, safe='')}"
    ref = json.loads(api(path))
    if ref["ref"] != f"refs/tags/{tag}":
        raise ValueError(f"unexpected ref while resolving tag {tag}")
    target = ref["object"]
    while target["type"] == "tag":
        target = json.loads(api(f"{repo}/git/tags/{target['sha']}"))["object"]
    if target["type"] != "commit" or target["sha"] != revision:
        raise ValueError(f"tag {tag} does not point to workflow revision {revision}")


def local_digests(dist):
    staged = {path.name for path in dist.iterdir()}
    expected = set(ASSETS)
    if staged != expected:
        missing = ", ".join(sorted(expected - staged)) or "none"
        unexpected = ", ".join(sorted(staged - expected)) or "none"
        raise ValueError(f"staged assets do not match the release manifest: "
                         f"missing: {missing}; unexpected: {unexpected}")
    digests = {}
    for name in ASSETS:
        with (dist / name).open("rb") as data:
            digests[name] = hashlib.file_digest(data, "sha256").hexdigest()
    for name in ARCHIVES:
        checksum = (dist / f"{name}.sha256").read_text(encoding="ascii").split()
        if len(checksum) != 2 or checksum[0].lower() != digests[name] or checksum[1] != name:
            raise ValueError(f"invalid checksum file for {name}")
    return digests


def missing_assets(api, repo, release_id, digests):
    verified = set()
    for asset in list_items(api, f"{repo}/releases/{release_id}/assets"):
        name = asset["name"]
        if name in verified or name not in digests:
            raise ValueError(f"release {release_id}: duplicate or unexpected asset {name}")
        if asset["state"] != "uploaded":
            raise ValueError(f"release {release_id}: {name} is in state {asset['state']}")
        digest = asset.get("digest")
        if digest is None:
            data = api(
                f"{repo}/releases/assets/{asset['id']}", "-H", "Accept: application/octet-stream",
            )
            digest = "sha256:" + hashlib.sha256(data).hexdigest()
        if digest != "sha256:" + digests[name]:
            raise ValueError(f"release {release_id}: content differs for {name}")
        verified.add(name)
    return [name for name in ASSETS if name not in verified]


def publish(api, repository, tag, revision, dist):
    if tag != "v0.3.0":
        raise ValueError(f"router-only publication requires tag v0.3.0, got {tag}")
    repo = f"repos/{repository}"
    releases = f"{repo}/releases"
    digests = local_digests(dist)
    verify_tag(api, repo, tag, revision)
    matches = [release for release in list_items(api, releases) if release["tag_name"] == tag]
    if len(matches) > 1:
        raise ValueError(f"multiple releases for tag {tag}")
    if matches:
        release = matches[0]
    else:
        release = json.loads(api(
            releases, "--method", "POST", "-f", f"tag_name={tag}",
            "-f", f"name=Yami Router {tag}", "-F", "draft=true",
            "-F", "generate_release_notes=true",
        ))
        if release["tag_name"] != tag or release["draft"] is not True:
            raise ValueError(f"GitHub did not return the expected draft for {tag}")

    release_id = release["id"]
    missing = missing_assets(api, repo, release_id, digests)
    if release["draft"] is False:
        if missing:
            raise ValueError(f"published release {release_id} for {tag} is missing: "
                             f"{', '.join(missing)}; see the manual recovery in "
                             "development/IMPLEMENTATION-RELEASE-RETRY.md")
        print(f"Release {release_id} for {tag} already has the verified assets")
        return
    if release["draft"] is not True:
        raise ValueError(f"release {release_id} has an invalid draft status")

    upload_url = f"https://uploads.github.com/{releases}/{release_id}/assets"
    for name in missing:
        api(f"{upload_url}?{urlencode({'name': name})}", "--method", "POST",
            "-H", "Content-Type: application/octet-stream", "--input", str(dist / name))
    if missing and missing_assets(api, repo, release_id, digests):
        raise ValueError(f"draft {release_id} is still missing assets after upload")
    verify_tag(api, repo, tag, revision)
    result = json.loads(api(f"{releases}/{release_id}", "--method", "PATCH", "-F", "draft=false"))
    if result["id"] != release_id or result["draft"] is not False or result["tag_name"] != tag:
        raise ValueError(f"GitHub did not confirm publication of release {release_id} for {tag}")
    print(f"Published release {release_id} for {tag}")


if __name__ == "__main__":
    try:
        publish(gh_api, os.environ["GITHUB_REPOSITORY"], os.environ["GITHUB_REF_NAME"],
                os.environ["GITHUB_SHA"], Path(sys.argv[1]))
    except (ValueError, OSError, KeyError, subprocess.CalledProcessError) as error:
        sys.exit(f"Release publication stopped: {error}")
