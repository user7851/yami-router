import hashlib
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest
from urllib.parse import parse_qs, urlsplit

from publish_release import ASSETS, publish


REPOSITORY = "example/router"
TAG = "v0.3.1"
SHA = "a" * 40
RELEASE = {"id": 17, "tag_name": TAG, "draft": True}
LINUX = "yami-router-linux-x86_64.tar.gz"
WINDOWS = "yami-router-windows-x86_64.zip"
EXPECTED = {LINUX, WINDOWS, f"{LINUX}.sha256", f"{WINDOWS}.sha256",
             "router_transition.proto", "router-transition-reference.md",
             "release-bundle-manifest.json"}


class FakeAPI:
    def __init__(self, files, *, draft=None, present=(), has_digest=True):
        self.files = files
        self.releases = [] if draft is None else [dict(RELEASE, draft=draft)]
        self.assets = {
            name: {"id": index, "name": name, "state": "uploaded",
                   "digest": self.digest(files[name]) if has_digest else None}
            for index, name in enumerate(present, start=1)
        }
        self.writes = []
        self.fail_on = None
        self.fail_after = None
        self.target = {"type": "commit", "sha": SHA}

    @staticmethod
    def digest(data):
        return "sha256:" + hashlib.sha256(data).hexdigest()

    def __call__(self, endpoint, *options):
        if endpoint == self.fail_on:
            raise subprocess.CalledProcessError(1, "gh api")
        base = f"repos/{REPOSITORY}"
        releases = f"{base}/releases"
        if endpoint == f"{base}/git/ref/tags/{TAG}":
            result = {"ref": f"refs/tags/{TAG}", "object": self.target}
        elif endpoint == f"{base}/git/tags/{'b' * 40}":
            result = {"object": {"type": "commit", "sha": SHA}}
        elif endpoint == releases and options == ("--paginate", "--slurp"):
            result = [[{"id": 11, "tag_name": "v1.2.2"}], self.releases]
        elif endpoint == releases and options == (
            "--method", "POST", "-f", f"tag_name={TAG}", "-f", f"name=Yami Router {TAG}",
            "-F", "draft=true", "-F", "generate_release_notes=true",
        ):
            assert not self.releases
            self.releases.append(RELEASE.copy())
            self.writes.append(("create", 17))
            result = self.releases[0]
        elif endpoint == f"{releases}/17/assets" and options == ("--paginate", "--slurp"):
            result = [[asset] for asset in self.assets.values()]
        elif endpoint.startswith(f"{releases}/assets/") and options == (
            "-H", "Accept: application/octet-stream",
        ):
            asset_id = int(endpoint.rsplit("/", 1)[-1])
            return next(self.files[asset["name"]] for asset in self.assets.values()
                        if asset["id"] == asset_id)
        elif endpoint == f"{releases}/17" and options == ("--method", "PATCH", "-F", "draft=false"):
            assert self.releases[0]["draft"] and set(self.assets) == EXPECTED
            self.releases[0]["draft"] = False
            self.writes.append(("publish", 17))
            result = self.releases[0]
        else:
            url = urlsplit(endpoint)
            assert url.netloc == "uploads.github.com" and url.path == f"/{releases}/17/assets"
            assert options[:-1] == ("--method", "POST", "-H",
                                    "Content-Type: application/octet-stream", "--input")
            name, = parse_qs(url.query)["name"]
            assert name not in self.assets and self.releases[0]["draft"]
            data = Path(options[-1]).read_bytes()
            assert data == self.files[name]
            result = {"name": name, "state": "uploaded", "digest": self.digest(data)}
            self.assets[name] = result
            self.writes.append(("upload", name))
        if self.writes and self.writes[-1] == self.fail_after:
            raise subprocess.CalledProcessError(1, "gh api")
        return json.dumps(result).encode()


class PublishTests(unittest.TestCase):
    def setUp(self):
        scratch = TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.dist = Path(scratch.name)
        self.files = {name: name.encode() for name in EXPECTED if not name.endswith(".sha256")}
        # The build jobs write LF on Linux and CRLF on Windows.
        for name, newline in ((LINUX, "\n"), (WINDOWS, "\r\n")):
            checksum = hashlib.sha256(self.files[name]).hexdigest()
            self.files[f"{name}.sha256"] = f"{checksum}  {name}{newline}".encode()
        for name, data in self.files.items():
            (self.dist / name).write_bytes(data)

    def run_publish(self, api):
        publish(api, REPOSITORY, TAG, SHA, self.dist)

    def test_new_release_then_full_retry_with_no_writes(self):
        self.assertEqual(set(ASSETS), EXPECTED)
        self.assertEqual(len(ASSETS), len(EXPECTED))
        api = FakeAPI(self.files)
        api.target = {"type": "tag", "sha": "b" * 40}
        self.run_publish(api)
        self.assertEqual(api.writes, [("create", 17), *(("upload", name) for name in ASSETS),
                                      ("publish", 17)])
        api.writes.clear()
        self.run_publish(api)
        self.assertEqual(api.writes, [])

    def test_interrupted_upload_preserves_draft_and_resumes_by_id(self):
        api = FakeAPI(self.files)
        idl = "router_transition.proto"
        uploaded = ASSETS[:ASSETS.index(idl) + 1]
        api.fail_after = ("upload", idl)
        with self.assertRaises(subprocess.CalledProcessError):
            self.run_publish(api)
        self.assertEqual(api.releases, [RELEASE])
        self.assertEqual(set(api.assets), set(uploaded))
        api.fail_after = None
        api.writes.clear()
        self.run_publish(api)
        self.assertEqual(api.writes, [*(("upload", name) for name in ASSETS[len(uploaded):]),
                                      ("publish", 17)])

    def test_missing_digest_falls_back_to_downloading_asset(self):
        api = FakeAPI(self.files, draft=False, present=ASSETS, has_digest=False)
        self.run_publish(api)
        self.assertEqual(api.writes, [])

    def test_draft_is_not_published_when_recheck_finds_corrupt_upload(self):
        api = FakeAPI(self.files)

        def corrupt_upload(endpoint, *options):
            result = api(endpoint, *options)
            if endpoint.startswith("https://uploads.github.com/") and LINUX in api.assets:
                api.assets[LINUX]["digest"] = api.digest(b"corrupt upload")
            return result

        with self.assertRaisesRegex(ValueError, "content differs"):
            self.run_publish(corrupt_upload)
        self.assertTrue(api.releases[0]["draft"])
        self.assertNotIn(("publish", 17), api.writes)

    def test_retry_after_publish_response_is_lost_does_not_write(self):
        api = FakeAPI(self.files, draft=True, present=ASSETS)
        api.fail_after = ("publish", 17)
        with self.assertRaises(subprocess.CalledProcessError):
            self.run_publish(api)
        self.assertEqual(api.writes, [("publish", 17)])
        api.fail_after = None
        api.writes.clear()
        self.run_publish(api)
        self.assertEqual(api.writes, [])

    def test_published_partial_release_refuses_writes(self):
        api = FakeAPI(self.files, draft=False, present=(LINUX,))
        with self.assertRaisesRegex(ValueError, r"published release 17 .* is missing:"):
            self.run_publish(api)
        self.assertEqual(api.writes, [])

    def test_draft_with_conflicting_asset_refuses_writes(self):
        api = FakeAPI(self.files, draft=True, present=("router_transition.proto",))
        api.assets["router_transition.proto"]["digest"] = api.digest(b"different")
        with self.assertRaisesRegex(ValueError, "content differs"):
            self.run_publish(api)
        self.assertEqual(api.writes, [])

    def test_starter_asset_is_not_replaced(self):
        api = FakeAPI(self.files, draft=True, present=(LINUX,))
        api.assets[LINUX]["state"] = "starter"
        with self.assertRaisesRegex(ValueError, "state starter"):
            self.run_publish(api)
        self.assertEqual(api.writes, [])

    def test_multiple_matches_refuse_writes(self):
        api = FakeAPI(self.files, draft=False)
        api.releases.append(dict(RELEASE, id=18))
        with self.assertRaisesRegex(ValueError, "multiple releases"):
            self.run_publish(api)
        self.assertEqual(api.writes, [])

    def test_read_errors_are_not_treated_as_missing(self):
        for path in ("releases", "releases/17/assets", "releases/assets/1"):
            with self.subTest(path=path):
                api = FakeAPI(self.files, draft=True, present=(LINUX,), has_digest=False)
                api.fail_on = f"repos/{REPOSITORY}/{path}"
                with self.assertRaises(subprocess.CalledProcessError):
                    self.run_publish(api)
                self.assertEqual(api.writes, [])

    def test_wrong_tag_revision_refuses_writes(self):
        api = FakeAPI(self.files)
        api.target["sha"] = "b" * 40
        with self.assertRaisesRegex(ValueError, "does not point to workflow revision"):
            self.run_publish(api)
        self.assertEqual(api.writes, [])

    def test_v1_staging_is_rejected_before_api_calls(self):
        (self.dist / "router_transition.proto").rename(self.dist / "router_link.proto")
        (self.dist / "router-transition-reference.md").unlink()

        def unexpected_call(*args):
            self.fail(f"API called for incompatible staged assets: {args}")

        with self.assertRaisesRegex(
            ValueError, r"missing: router-transition-reference\.md, router_transition\.proto; "
                        r"unexpected: router_link\.proto",
        ):
            self.run_publish(unexpected_call)

    def test_wrong_archive_bytes_or_checksum_filename_fail_before_writes(self):
        windows_digest = hashlib.sha256(self.files[WINDOWS]).hexdigest()
        wrong_filename = f"{windows_digest}  wrong.zip\r\n".encode()
        for name, data in ((LINUX, b"corrupt"), (f"{WINDOWS}.sha256", wrong_filename)):
            with self.subTest(name=name):
                path = self.dist / name
                path.write_bytes(data)
                api = FakeAPI(self.files)
                with self.assertRaisesRegex(ValueError, "invalid checksum"):
                    self.run_publish(api)
                self.assertEqual(api.writes, [])
                path.write_bytes(self.files[name])
