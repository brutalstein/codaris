"""scripts/publish-release.sh against a stand-in for `gh` that keeps one release in a file; nothing reaches GitHub."""
import json
import os
from pathlib import Path
import stat
import subprocess
import tempfile
import unittest

from common import REPO

GH = '''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
at = Path(os.environ["FAKE_RELEASE"])
log = Path(os.environ["FAKE_LOG"])
args = sys.argv[1:]
with log.open("a") as out:
    out.write(json.dumps(args) + "\\n")
assert args[0] == "release"
if os.environ.get("FAKE_DOWN"):
    sys.exit("HTTP 502")
verb, tag, rest = args[1], args[2], args[3:]
release = json.loads(at.read_text()) if at.exists() else None
if verb == "create":
    assert release is None, "already exists"
    release = {"draft": "--draft" in rest, "files": [], "notes": "", "title": ""}
elif release is None:
    sys.exit("release not found")
if verb == "view":
    print(str(release["draft"]).lower(), len(release["files"]))
    sys.exit()
if verb == "upload":
    names = [Path(name).name for name in rest if not name.startswith("--")]
    if os.environ.get("FAKE_LOSE"):
        names = names[1:]
    release["files"] = sorted(set(release["files"]) | set(names))
if verb in ("edit", "create"):
    if "--draft" in rest:
        release["draft"] = True
    if "--draft=false" in rest:
        release["draft"] = False
    if "--title" in rest:
        release["title"] = rest[rest.index("--title") + 1]
    if "--notes" in rest:
        release["notes"] = rest[rest.index("--notes") + 1]
    if "--notes-file" in rest:
        release["notes"] = Path(rest[rest.index("--notes-file") + 1]).read_text()
    release["latest"] = "--latest" in rest
at.write_text(json.dumps(release))
'''


@unittest.skipIf(os.name == "nt", "the workflow runs it on Linux")
class PublishReleaseTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="codaris-release-")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        gh = self.root / "bin/gh"
        gh.parent.mkdir()
        gh.write_text(GH)
        gh.chmod(gh.stat().st_mode | stat.S_IXUSR)
        self.assets = self.root / "assets"
        self.assets.mkdir()
        for name in ("codaris-linux-x64.tar.gz", "SHA256SUMS.txt"):
            (self.assets / name).write_text(name)
        self.notes = self.root / "notes.md"
        self.notes.write_text("what is new\n")
        self.release = self.root / "release.json"

    def run_script(self, *args, **more):
        env = dict(os.environ, PATH=f"{self.root / 'bin'}{os.pathsep}{os.environ['PATH']}", FAKE_RELEASE=str(self.release),
                   FAKE_LOG=str(self.root / "log"), CODARIS_RELEASE_WAIT="0", **more)
        return subprocess.run(["bash", str(REPO / "scripts/publish-release.sh"), *args], env=env, capture_output=True, text=True, timeout=60)

    def publish(self, tag="v9.9.9", **more):
        return self.run_script("publish", tag, f"Codaris {tag[1:]}", str(self.notes), str(self.assets), **more)

    def on_the_web(self, **more):
        self.release.write_text(json.dumps({"draft": False, "files": [], "notes": "", "title": "typed by hand", **more}))

    def now(self):
        return json.loads(self.release.read_text())

    def test_a_release_made_on_the_web_waits_as_a_draft_and_ends_with_its_files(self):
        self.on_the_web()
        self.assertEqual(self.run_script("hold", "v9.9.9").returncode, 0)
        self.assertTrue(self.now()["draft"], "without files it must not be on offer")
        done = self.publish()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(self.now(), {"draft": False, "files": ["SHA256SUMS.txt", "codaris-linux-x64.tar.gz"], "notes": "what is new\n",
                                      "title": "Codaris 9.9.9", "latest": True})

    def test_a_pushed_tag_without_a_release_gets_one(self):
        self.assertEqual(self.run_script("hold", "v9.9.9").returncode, 0)
        self.assertFalse(self.release.exists())
        self.assertEqual(self.publish().returncode, 0)
        self.assertEqual((self.now()["draft"], len(self.now()["files"])), (False, 2))

    def test_a_release_with_files_is_not_taken_back(self):
        self.on_the_web(files=["SHA256SUMS.txt"])
        self.assertEqual(self.run_script("hold", "v9.9.9").returncode, 0)
        self.assertFalse(self.now()["draft"])

    def test_a_lost_file_or_an_empty_folder_leaves_a_draft(self):
        self.on_the_web()
        self.run_script("hold", "v9.9.9")
        self.assertNotEqual(self.publish(FAKE_LOSE="1").returncode, 0)
        self.assertTrue(self.now()["draft"])
        for file in self.assets.iterdir():
            file.unlink()
        self.assertNotEqual(self.publish().returncode, 0)
        self.assertTrue(self.now()["draft"])

    def test_trouble_with_github_is_not_taken_for_no_release(self):
        self.assertNotEqual(self.run_script("hold", "v9.9.9", FAKE_DOWN="1").returncode, 0)
        self.assertNotEqual(self.publish(FAKE_DOWN="1").returncode, 0)

    def test_a_version_with_a_dash_is_not_the_latest(self):
        self.assertEqual(self.publish("v9.9.9-rc1").returncode, 0)
        self.assertFalse(self.now()["latest"])

    def test_the_workflow_uses_it(self):
        workflow = (REPO / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        self.assertIn("scripts/publish-release.sh hold", workflow)
        self.assertIn("scripts/publish-release.sh publish", workflow)
        self.assertNotIn("gh release create", workflow)


if __name__ == "__main__":
    unittest.main()
