from copy import deepcopy
import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location(
    "replace_v018_about", Path(__file__).with_name("replace-v018-about-release.py")
)
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)
NEW_SHA = "a" * 40


class GitHubSimulation:
    def __init__(self, failure=""):
        self.tag = release.OLD_SHA
        self.failure = failure
        self.notes = "previous notes"
        self.finished = False
        self.seq = 100
        self.trace = []
        self.rows = {
            i: {"id": i, "name": name, "digest": f"sha256:{old_hash}", "size": 1000}
            for i, (name, old_hash) in enumerate(release.OLD_DIGESTS.items(), start=30)
        }

    def api(self, path, method="GET", **fields):
        self.trace.append((method, path, fields))
        if path == "commits/main":
            return {"sha": NEW_SHA}
        if path == f"git/ref/tags/{release.TAG}":
            return {"object": {"sha": self.tag, "type": "commit"}}
        if path == "releases/77/assets?per_page=100":
            return deepcopy(list(self.rows.values()))
        if path in ("releases/latest", f"releases/tags/{release.TAG}", "releases/77"):
            if method == "PATCH":
                self.notes = fields["body"]
                self.finished = True
            return {"id": 77, "tag_name": release.TAG, "immutable": self.failure == "immutable",
                    "draft": False, "prerelease": False, "body": self.notes, "html_url": "public release"}
        if path.startswith("releases/assets/"):
            a = int(path.rsplit("/", 1)[1])
            if method == "PATCH":
                if self.failure == "rename" and a == 101 and not fields["name"].startswith("stage-"):
                    self.failure = ""
                    raise RuntimeError("deliberate rename failure")
                if any(row["name"] == fields["name"] for i, row in self.rows.items() if i != a):
                    raise RuntimeError("duplicate asset name")
                self.rows[a]["name"] = fields["name"]
                return deepcopy(self.rows[a])
            if method == "DELETE":
                del self.rows[a]
                return None
        raise AssertionError((path, method, fields))

    def run(self, *args):
        self.trace.append(("run", args))
        if args == ("git", "rev-parse", "HEAD"):
            return NEW_SHA
        if args[:4] == ("gh", "release", "upload", release.TAG):
            for name in args[4:-2]:
                path = Path(name)
                self.rows[self.seq] = {
                    "id": self.seq, "name": name, "size": path.stat().st_size,
                    "digest": f"sha256:{release.sha256(path)}",
                }
                self.seq += 1
            if self.failure == "upload":
                raise RuntimeError("partial upload")
            return ""
        if args[0] == "git" and "push" in args:
            if self.failure == "protected tag":
                raise RuntimeError("tag is protected")
            assert f"--force-with-lease={release.REF}:{self.tag}" in args
            assert len(self.rows) == 4
            self.tag = args[-1].split(":", 1)[0]
            return ""
        raise AssertionError(args)


class Tests(unittest.TestCase):
    def exercise(self, failure=None):
        live = GitHubSimulation(failure)
        old = deepcopy(live.rows)
        app, src = release.OLD_DIGESTS
        working = Path.cwd()
        with tempfile.TemporaryDirectory() as tmp, patch.object(release, "api", live.api), \
             patch.object(release, "run", live.run), patch.dict(os.environ, {
                 "GITHUB_SHA": NEW_SHA, "GITHUB_REPOSITORY": release.REPO,
                 "GITHUB_REF": "refs/heads/main", "TAG": release.TAG, "APP": app, "SRC": src,
             }):
            try:
                os.chdir(tmp)
                for name in (app, src):
                    Path(name).write_text("new " + name)
                digests = {name: release.sha256(name) for name in (app, src)}
                notes = "\n".join(digests.values())
                Path("notes.md").write_text(notes)
                if failure:
                    with self.assertRaises(RuntimeError):
                        release.main()
                    self.assertEqual(live.tag, release.OLD_SHA)
                    self.assertEqual(live.rows, old)
                    self.assertEqual(live.notes, "previous notes")
                else:
                    release.main()
                    self.assertEqual(live.tag, NEW_SHA)
                    self.assertEqual(live.notes, notes)
                    self.assertEqual({a["name"]: release.digest(a) for a in live.rows.values()}, digests)
                    self.assertTrue(all(i >= 100 for i in live.rows))
                    self.assertTrue(live.finished)
            finally:
                os.chdir(working)

    def test_happy_path_keeps_only_the_two_canonical_downloads(self):
        self.exercise()

    def test_upload_failure_keeps_live_downloads_and_ref(self):
        self.exercise("upload")

    def test_second_rename_failure_restores_names_and_ref(self):
        self.exercise("rename")

    def test_immutable_release_is_untouched(self):
        self.exercise("immutable")

    def test_protected_tag_removes_staging_and_keeps_old_release(self):
        self.exercise("protected tag")


if __name__ == "__main__":
    unittest.main()
