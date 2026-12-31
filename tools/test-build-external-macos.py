#!/usr/bin/env python3
"""Exercise the external build queue without building an app or touching the owner's core.

Run: python3 tools/test-build-external-macos.py
"""

import concurrent.futures
import importlib.util
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile
import threading
import time
from types import SimpleNamespace
import unittest
from unittest import mock


# Load the hyphenated tool as a module; all test workspaces stay under /tmp/dogr-*.
TOOL = Path(__file__).with_name("build-external-macos.py")
SPEC = importlib.util.spec_from_file_location("build_external_macos", TOOL)
if SPEC is None or SPEC.loader is None:
    raise RuntimeError(f"Cannot load the queue controller at {TOOL}")
BUILD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(BUILD)


class BuildQueueTests(unittest.TestCase):
    """Test ordering, recovery, path isolation, and build safety with scratch data."""

    def setUp(self):
        """Give every test an isolated fake external build root."""
        self.temp = tempfile.TemporaryDirectory(prefix="dogr-external-build-test-", dir="/tmp")
        self.base = Path(self.temp.name)
        self.queue = BUILD.BuildQueue(self.base)
        self.worktree = self.queue.worktree
        self.worktree.mkdir()

    def tearDown(self):
        """Remove only the scratch tree created by this test."""
        self.temp.cleanup()

    def test_build_inputs_prefer_checkout_and_support_old_revisions(self):
        """Use the checked-out snapshot, then installed compatibility inputs, then the old parent layout."""
        def create_snapshot(root):
            """Create three distinct input paths within this test's scratch tree."""
            root.mkdir(parents=True, exist_ok=True)
            (root / "strings.csv").write_text("texts", encoding="utf-8")
            (root / "themes").mkdir()
            (root / "app-icon.svg").write_text("icon", encoding="utf-8")

        checkout = self.worktree / "resources"
        installed = self.base / "build-inputs"
        create_snapshot(checkout)
        create_snapshot(installed)
        selected = BUILD.build_inputs(self.worktree, self.base)
        self.assertEqual(selected, (checkout / "strings.csv", checkout / "themes", checkout / "app-icon.svg"))
        (checkout / "app-icon.svg").unlink()
        with self.assertRaisesRegex(BUILD.Failure, "Incomplete desktop build inputs"):
            BUILD.build_inputs(self.worktree, self.base)
        shutil.rmtree(checkout)
        self.assertEqual(BUILD.build_inputs(self.worktree, self.base)[0], installed / "strings.csv")
        shutil.rmtree(installed)
        legacy = self.base / "app-ios"
        strings = legacy / "Herdogr/l10n/strings.csv"
        themes = legacy / "CollieKit/Sources/CollieKit/Resources/Themes"
        icon = legacy / "Herdogr/Design/app-icon.svg"
        strings.parent.mkdir(parents=True)
        strings.touch()
        themes.mkdir(parents=True)
        icon.parent.mkdir(parents=True)
        icon.touch()
        self.assertEqual(BUILD.build_inputs(self.worktree, self.base), (strings, themes, icon))
        shutil.rmtree(legacy)
        with self.assertRaisesRegex(BUILD.Failure, "No desktop build inputs"):
            BUILD.build_inputs(self.worktree, self.base)

    def test_build_submodules_allow_historical_switches(self):
        """Initialize build dependencies, not the public release repository, and preserve existing files."""
        env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")

        def git(directory, *args):
            """Run Git in this test's isolated repository with no user-level configuration."""
            return subprocess.run(["git", *args], cwd=directory, env=env, check=True,
                                  capture_output=True, text=True).stdout.strip()

        def repository(path):
            """Create a small committed submodule repository, including an ignored private file name."""
            path.mkdir()
            git(path, "init", "-q")
            git(path, "config", "user.name", "Test")
            git(path, "config", "user.email", "test@example.invalid")
            (path / ".gitignore").write_text("private.txt\n", encoding="utf-8")
            (path / "README").write_text("test\n", encoding="utf-8")
            git(path, "add", ".")
            git(path, "commit", "-qm", "initial")

        dependency = self.base / "dependency"
        publication = self.base / "publication"
        source = self.base / "source"
        for path in (dependency, publication, source):
            repository(path)
        git(source, "-c", "protocol.file.allow=always", "submodule", "add", "-q", str(dependency), "vendor/ghostty")
        git(source, "commit", "-qam", "add build dependency")
        old = git(source, "rev-parse", "HEAD")
        git(source, "-c", "protocol.file.allow=always", "submodule", "add", "-q", str(publication),
            BUILD.PUBLISH_SUBMODULE)
        git(source, "commit", "-qam", "add publication repository")
        new = git(source, "rev-parse", "HEAD")
        git(self.base, "clone", "-q", "--no-local", str(source), str(self.worktree))

        # The real update path keeps every build submodule but leaves publication uninitialized.
        git(self.worktree, "-c", "protocol.file.allow=always", "submodule", "update", "--init", "--recursive", "--",
            ".", f":(exclude){BUILD.PUBLISH_SUBMODULE}")
        self.assertTrue((self.worktree / "vendor/ghostty/.git").exists())
        release_checkout = self.worktree / BUILD.PUBLISH_SUBMODULE
        self.assertFalse((release_checkout / ".git").exists())
        BUILD.guard_publish_submodule_switch(self.worktree, old)
        git(self.worktree, "switch", "--detach", old)
        self.assertEqual(git(self.worktree, "status", "--porcelain", "--untracked-files=normal"), "")

        # If someone separately initialized the publication checkout, never delete even ignored personal files.
        git(self.worktree, "switch", "--detach", new)
        git(self.worktree, "-c", "protocol.file.allow=always", "submodule", "update", "--init", "--",
            BUILD.PUBLISH_SUBMODULE)
        private_file = release_checkout / "private.txt"
        private_file.write_text("keep", encoding="utf-8")
        self.assertEqual(git(self.worktree, "status", "--porcelain", "--untracked-files=normal"), "")
        with self.assertRaisesRegex(BUILD.Failure, "publication submodule checkout contains files"):
            BUILD.guard_publish_submodule_switch(self.worktree, old)
        self.assertEqual(private_file.read_text(encoding="utf-8"), "keep")
        self.assertEqual(git(self.worktree, "rev-parse", "HEAD"), new)

    def test_branch_folders_are_safe_and_distinct(self):
        """Similar branch names and path characters cannot select the same output folder."""
        first = BUILD.branch_folder("feature/one")
        second = BUILD.branch_folder("feature-one")
        self.assertNotEqual(first, second)
        self.assertNotIn("/", first)
        self.assertNotIn("..", BUILD.branch_folder("../../unsafe"))
        self.assertLess(len(BUILD.branch_folder("x" * 1000)), 100)
        self.assertEqual(BUILD.branch_folder("main"), BUILD.branch_folder("refs/heads/main"))

    def test_old_records_keep_the_release_profile(self):
        """Jobs saved before profiles existed remain release jobs."""
        self.assertEqual(BUILD.job_profile({}), "release")
        with self.assertRaises(BUILD.Failure):
            BUILD.job_profile({"profile": "unexpected"})

    def test_duplicate_active_job_is_rejected(self):
        """Only the same branch, commit and profile conflicts while a job is active."""
        commit = "a" * 40
        first = self.queue.submit("main", commit)
        with self.assertRaisesRegex(BUILD.Failure, "already queued"):
            self.queue.submit("refs/heads/main", commit, pinned=True)
        release = self.queue.submit("main", commit, profile="release")
        other = self.queue.submit("main", "b" * 40)
        self.assertNotEqual(json.loads(first.read_text())["app"], json.loads(release.read_text())["app"])
        self.assertEqual(json.loads(first.read_text())["app"], json.loads(other.read_text())["app"])
        record = json.loads(first.read_text())
        record["state"] = "succeeded"
        self.queue._save(first, record)
        again = self.queue.submit("main", commit, pinned=True)
        self.assertIn(commit, Path(json.loads(again.read_text())["app"]).parts)
        self.assertNotIn(commit, Path(record["app"]).parts)

    def test_explicit_commit_must_belong_to_branch(self):
        """An explicit hash is accepted only when it is in the selected branch's history."""
        def git(*args):
            """Run Git inside this test's scratch repository."""
            return subprocess.run(["git", *args], cwd=self.worktree, check=True,
                                  capture_output=True, text=True).stdout.strip()

        git("init", "-q")
        git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "--allow-empty", "-qm", "first")
        branch = git("symbolic-ref", "--short", "HEAD")
        first = git("rev-parse", "HEAD")
        git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "--allow-empty", "-qm", "second")
        self.assertEqual(BUILD.explicit_commit(self.worktree, branch, first[:8]), first)
        git("checkout", "--orphan", "unrelated")
        git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "--allow-empty", "-qm", "other")
        unrelated = git("rev-parse", "HEAD")
        with self.assertRaisesRegex(BUILD.Failure, "not in the history"):
            BUILD.explicit_commit(self.worktree, branch, unrelated)

    def test_current_ref_requires_same_repository(self):
        """A branch is inferred only from a worktree of the queue's Git repository."""
        subprocess.run(["git", "init", "-q", str(self.worktree)], check=True)
        branch = subprocess.run(["git", "symbolic-ref", "--short", "HEAD"], cwd=self.worktree,
                                text=True, capture_output=True, check=True).stdout.strip()
        self.assertEqual(BUILD.current_ref(self.worktree, self.worktree), branch)
        other = self.base / "unrelated"
        subprocess.run(["git", "init", "-q", str(other)], check=True)
        with self.assertRaises(BUILD.Failure):
            BUILD.current_ref(self.worktree, other)

    def test_result_directories_reject_symlinks(self):
        """A branch result cannot redirect job data outside the external build root."""
        self.queue.results.mkdir()
        (self.queue.results / BUILD.branch_folder("main")).symlink_to(self.base)
        with self.assertRaises(BUILD.Failure):
            self.queue.submit("main", "a" * 40)

    def test_json_wait_includes_stable_app_path(self):
        """Machine callers receive the same stable output path stored with the job."""
        path = self.queue.submit("main", "a" * 40)
        job = json.loads(path.read_text())
        result = BUILD.job_result(path, job)
        self.assertEqual(result["app"], job["app"])
        self.assertEqual(result["job_path"], str(path))
        self.assertEqual(result["log"], str(path.parent / "build.log"))

    def test_cancel_queued_and_running_jobs(self):
        """Cancellation stops only its own child and the next queued job still succeeds."""
        queued = self.queue.submit("queued", "a" * 40)
        queued_id = json.loads(queued.read_text())["id"]
        self.assertEqual(self.queue.cancel(queued_id), "cancelled")
        running = self.queue.submit("running", "b" * 40)
        after = self.queue.submit("after", "c" * 40)
        running_id = json.loads(running.read_text())["id"]
        started = threading.Event()
        marker = self.base / "child-finished"

        def build(path, job):
            """Run a cancellable scratch child only for the selected job."""
            if job["ref"] == "running":
                started.set()
                code = f"import time,pathlib; time.sleep(2); pathlib.Path({str(marker)!r}).touch()"
                self.queue._run(["python3", "-c", code], path.parent / "build.log", os.environ.copy())

        with mock.patch.object(self.queue, "_build", side_effect=build), mock.patch.object(BUILD, "notify"):
            worker = threading.Thread(target=self.queue.drain, daemon=True)
            worker.start()
            self.assertTrue(started.wait(timeout=3))
            self.assertEqual(self.queue.cancel(running_id), "requested")
            worker.join(timeout=10)
        self.assertFalse(worker.is_alive())
        self.assertEqual(json.loads(running.read_text())["state"], "cancelled")
        self.assertEqual(json.loads(after.read_text())["state"], "succeeded")
        self.assertFalse(marker.exists())
        self.assertFalse(self.queue.build_lock.exists())

    def test_notification_uses_arguments(self):
        """Branch text is an AppleScript argument rather than executable AppleScript."""
        message = 'branch " & do shell script "false"'
        argv = BUILD.notification_argv("Dogr", message)
        self.assertEqual(argv[-1], message)
        self.assertNotIn(message, argv[2])
        self.assertEqual(argv[3], "--")

    def test_notification_failure_is_logged(self):
        """A notification failure is recorded without turning a build into a failure."""
        log = self.base / "build.log"
        with mock.patch.object(BUILD.subprocess, "run", return_value=SimpleNamespace(returncode=1)):
            BUILD.notify("Dogr", "example", log)
        self.assertIn("Notification could not be posted", log.read_text(encoding="utf-8"))

    def test_dispatcher_is_detached(self):
        """A submitted job can continue after its invoking shell exits."""
        with mock.patch.object(BUILD.subprocess, "Popen") as process:
            BUILD.start_dispatcher(self.queue)
        self.assertTrue(process.call_args.kwargs["start_new_session"])
        self.assertEqual(process.call_args.args[0][-1], "--worker")

    def test_external_mount_is_checked(self):
        """A missing external mount is refused; a configured local path needs no mounted volume."""
        external = Path("/Volumes/Example/builds")
        info = SimpleNamespace(stdout=plistlib.dumps({"MountPoint": "/Volumes/Example"}))
        with mock.patch.object(BUILD.subprocess, "run", return_value=info) as diskutil, \
                mock.patch.object(BUILD.os.path, "samefile", return_value=True):
            BUILD.check_mount(external)
            BUILD.check_mount(self.base)
            self.assertEqual(diskutil.call_count, 1)
        with mock.patch.object(BUILD.subprocess, "run", return_value=info), \
                mock.patch.object(BUILD.os.path, "samefile", return_value=False):
            with self.assertRaises(BUILD.Failure):
                BUILD.check_mount(external)

    def test_build_root_is_checked(self):
        """A configured local worktree is accepted but a symlinked target is refused."""
        (self.worktree / ".git").write_text("gitdir: scratch\n", encoding="utf-8")
        with mock.patch.object(BUILD, "BASE", self.base):
            BUILD.check_disk(self.base)
            (self.worktree / "target").symlink_to(self.base)
            with self.assertRaises(BUILD.Failure):
                BUILD.check_disk(self.base)

    def test_commit_is_snapshotted_at_submission(self):
        """A later branch update does not change the commit stored in an earlier request."""
        def git(*args):
            """Run Git only inside this test's temporary repository."""
            return subprocess.run(["git", "-C", str(self.worktree), *args], check=True,
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

        git("init", "-q")
        (self.worktree / "example").write_text("first", encoding="utf-8")
        git("add", "example")
        git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-qm", "first")
        first = BUILD.resolve_commit(self.worktree, "HEAD")
        job = self.queue.submit("main", first)
        (self.worktree / "example").write_text("second", encoding="utf-8")
        git("add", "example")
        git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-qm", "second")
        self.assertNotEqual(first, BUILD.resolve_commit(self.worktree, "HEAD"))
        self.assertEqual(json.loads(job.read_text(encoding="utf-8"))["commit"], first)
        with self.assertRaises(BUILD.Failure):
            BUILD.resolve_commit(self.worktree, "--bad-ref")

    def test_lock_serializes_submissions(self):
        """Concurrent submissions get unique ordered sequence numbers."""
        with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
            paths = list(pool.map(lambda number: self.queue.submit(f"branch-{number}", "a" * 40), range(16)))
        self.assertEqual(len(set(paths)), 16)
        self.assertEqual([record["sequence"] for _, record in self.queue.jobs()], list(range(1, 17)))

    def test_fifo_and_unique_results(self):
        """Jobs run in order; logs remain unique while same-branch output is replaced."""
        paths = [self.queue.submit("main", "a" * 40), self.queue.submit("feature/a", "a" * 40),
                 self.queue.submit("main", "b" * 40)]
        order = []

        def build(path, job):
            """Replace only the stable scratch bundle belonging to this branch and profile."""
            order.append(job["sequence"])
            app = Path(job["app"])
            if app.exists():
                shutil.rmtree(app)
            app.mkdir(parents=True)
            (app / "identity").write_text(job["id"], encoding="utf-8")

        with mock.patch.object(self.queue, "_build", side_effect=build), mock.patch.object(BUILD, "notify"):
            self.queue.drain()
        self.assertEqual(order, [1, 2, 3])
        records = [json.loads(path.read_text(encoding="utf-8")) for path in paths]
        self.assertEqual([record["state"] for record in records], ["succeeded"] * 3)
        self.assertFalse(self.queue.build_lock.exists())
        self.assertEqual(len({path.parent for path in paths}), 3)
        self.assertEqual(records[0]["app"], records[2]["app"])
        self.assertEqual((Path(records[2]["app"]) / "identity").read_text(encoding="utf-8"), records[2]["id"])
        self.assertEqual((Path(records[1]["app"]) / "identity").read_text(encoding="utf-8"), records[1]["id"])
        for path in paths:
            self.assertIn("Succeeded:", (path.parent / "build.log").read_text(encoding="utf-8"))

    def test_competing_dispatchers_build_each_job_once(self):
        """Two separate dispatcher processes still execute each queued job exactly once."""
        paths = [self.queue.submit(f"branch-{index}", "f" * 40) for index in range(6)]
        script = """\
import importlib.util
from pathlib import Path
import sys
import time
sys.path.insert(0, str(Path(sys.argv[1]).parent))
spec = importlib.util.spec_from_file_location('external_builder', sys.argv[1])
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
module.notify = lambda *args: None
queue = module.BuildQueue(Path(sys.argv[2]))
def fake_build(path, job):
    # Record one fake build in this scratch job folder.
    time.sleep(0.03)
    (path.parent / 'Dogr.app').mkdir()
queue._build = fake_build
queue.drain()
"""
        processes = [subprocess.Popen(["python3", "-c", script, str(TOOL), str(self.base)],
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                     for _ in range(2)]
        results = [(process, process.communicate(timeout=10)) for process in processes]
        for process, (stdout, stderr) in results:
            self.assertEqual(process.returncode, 0, stdout + stderr)
        self.assertEqual([job["state"] for _, job in self.queue.jobs()], ["succeeded"] * 6)
        for path in paths:
            log = (path.parent / "build.log").read_text(encoding="utf-8")
            self.assertEqual(log.count("Starting #"), 1)

    def test_failure_does_not_block_following_job(self):
        """A failed build is logged and the next queued build still runs."""
        paths = [self.queue.submit(ref, "b" * 40) for ref in ("broken", "working")]

        def build(path, job):
            """Fail only the first synthetic build."""
            if job["ref"] == "broken":
                raise BUILD.Failure("synthetic compiler failure")
            (path.parent / "Dogr.app").mkdir()

        with mock.patch.object(self.queue, "_build", side_effect=build), mock.patch.object(BUILD, "notify"):
            self.queue.drain()
        self.assertEqual([record["state"] for _, record in self.queue.jobs()], ["failed", "succeeded"])
        self.assertIn("synthetic compiler failure", (paths[0].parent / "build.log").read_text(encoding="utf-8"))
        self.assertFalse((paths[0].parent / "Dogr.app").exists())
        self.assertTrue((paths[1].parent / "Dogr.app").is_dir())

    def test_existing_build_lock_waits(self):
        """The dispatcher waits rather than removing a lock owned by an unknown build."""
        self.queue.submit("main", "c" * 40)
        self.queue.build_lock.mkdir()
        built = threading.Event()
        with mock.patch.object(BUILD, "POLL_SECONDS", 0.01), mock.patch.object(BUILD, "notify"), \
                mock.patch.object(self.queue, "_build", side_effect=lambda *_: built.set()):
            worker = threading.Thread(target=self.queue.drain)
            worker.start()
            time.sleep(0.1)
            self.assertFalse(built.is_set())
            self.assertEqual(self.queue.jobs()[0][1]["state"], "queued")
            self.queue.build_lock.rmdir()
            worker.join(timeout=2)
        self.assertFalse(worker.is_alive())
        self.assertTrue(built.is_set())

    def test_interrupted_job_is_failed_before_next(self):
        """After an interrupted dispatcher, a completed lockless job is not declared successful."""
        old = self.queue.submit("old", "d" * 40)
        new = self.queue.submit("new", "e" * 40)
        record = json.loads(old.read_text(encoding="utf-8"))
        record["state"] = "running"
        self.queue._save(old, record)
        with mock.patch.object(self.queue, "_build"), mock.patch.object(BUILD, "notify"):
            self.queue.drain()
        self.assertEqual(json.loads(old.read_text(encoding="utf-8"))["state"], "failed")
        self.assertEqual(json.loads(new.read_text(encoding="utf-8"))["state"], "succeeded")

    def test_interrupted_job_with_lock_blocks_following_job(self):
        """A possibly surviving child blocks recovery until its owner clears the lock."""
        old = self.queue.submit("old", "d" * 40)
        self.queue.submit("new", "e" * 40)
        record = json.loads(old.read_text(encoding="utf-8"))
        record["state"] = "running"
        self.queue._save(old, record)
        self.queue.build_lock.mkdir()
        built = threading.Event()
        with mock.patch.object(BUILD, "POLL_SECONDS", 0.01), mock.patch.object(BUILD, "notify"), \
                mock.patch.object(self.queue, "_build", side_effect=lambda *_: built.set()):
            worker = threading.Thread(target=self.queue.drain, daemon=True)
            worker.start()
            try:
                time.sleep(0.1)
                self.assertFalse(built.is_set())
                self.assertEqual(json.loads(old.read_text(encoding="utf-8"))["state"], "running")
            finally:
                self.queue.build_lock.rmdir()
                worker.join(timeout=2)
        self.assertFalse(worker.is_alive())
        self.assertTrue(built.is_set())
        self.assertEqual(json.loads(old.read_text(encoding="utf-8"))["state"], "failed")

    def test_cargo_requires_expected_host_executable(self):
        """Packaging is refused for another target or a failing Cargo command."""
        directory = self.base / "job"
        directory.mkdir()
        expected = directory / "dogr-app"
        expected.touch()
        messages = directory / "messages"
        log = directory / "build.log"
        artifact = {"reason": "compiler-artifact", "target": {"name": "dogr-app", "kind": ["bin"]},
                    "executable": str(expected)}
        messages.write_text(json.dumps(artifact) + "\n", encoding="utf-8")
        self.queue._check_cargo(messages, log, expected, 0)
        artifact["executable"] = str(directory / "other-target")
        messages.write_text(json.dumps(artifact) + "\n", encoding="utf-8")
        with self.assertRaises(BUILD.Failure):
            self.queue._check_cargo(messages, log, expected, 0)
        with self.assertRaises(BUILD.Failure):
            self.queue._check_cargo(messages, log, expected, 1)

    def test_build_failure_never_publishes_app(self):
        """A copy that fails signature verification never becomes the final app bundle."""
        path = self.queue.submit("main", "f" * 40)
        job = json.loads(path.read_text(encoding="utf-8"))
        zig = self.worktree / "tools/zig/zig"
        zig.parent.mkdir(parents=True)
        zig.write_text("#!/bin/sh\n", encoding="utf-8")
        zig.chmod(0o755)
        for name in ("build-inputs/strings.csv", "build-inputs/themes", "build-inputs/app-icon.svg"):
            item = self.base / name
            item.parent.mkdir(parents=True, exist_ok=True)
            item.mkdir() if name.endswith("/themes") else item.touch()
        (self.base / "package-macos.sh").touch()
        binary = self.worktree / "target/debug/dogr-app"
        binary.parent.mkdir(parents=True)
        binary.touch()

        def run(argv, _log, _env, stdout_path=None, check=True):
            """Report a host binary, then simulate a failed copied-bundle signature."""
            if argv[0] == "cargo":
                artifact = {"reason": "compiler-artifact", "target": {"name": "dogr-app", "kind": ["bin"]},
                            "executable": str(binary)}
                assert stdout_path is not None  # Cargo's JSON stream is always written to a file.
                stdout_path.write_text(json.dumps(artifact) + "\n", encoding="utf-8")
            if argv[0] == "ditto":
                Path(argv[-1]).mkdir()
            if argv[0] == "codesign":
                raise BUILD.Failure("invalid signature")
            return 0

        def capture(argv, _cwd):
            """Return the scratch worktree root, commit label and clean Git status."""
            if "--show-toplevel" in argv:
                return str(self.worktree)
            return "ffffff" if "--short=6" in argv else ""

        with mock.patch.object(BUILD, "check_disk"), mock.patch.object(BUILD, "capture", side_effect=capture), \
                mock.patch.object(self.queue, "_run", side_effect=run):
            with self.assertRaisesRegex(BUILD.Failure, "invalid signature"):
                self.queue._build(path, job)
        final = Path(job["app"])
        self.assertFalse(final.exists())
        self.assertTrue((final.parent / f".Dogr.app.partial-{job['id']}").is_dir())

    def test_build_profiles_pin_commit_and_replace_existing_app(self):
        """Each profile passes its commit to the packager and replaces only its own stable app."""
        zig = self.worktree / "tools/zig/zig"
        zig.parent.mkdir(parents=True)
        zig.write_text("#!/bin/sh\n", encoding="utf-8")
        zig.chmod(0o755)
        (self.base / "package-macos.sh").touch()
        for name in ("build-inputs/strings.csv", "build-inputs/themes", "build-inputs/app-icon.svg"):
            item = self.base / name
            item.parent.mkdir(parents=True, exist_ok=True)
            item.mkdir() if name.endswith("/themes") else item.touch()
        commands = []
        current = {}

        def capture(argv, _cwd):
            """Supply the expected checkout and short commit label."""
            return str(self.worktree) if "--show-toplevel" in argv else ("aaaaaa" if "--short=6" in argv else "")

        def run(argv, _log, env, stdout_path=None, check=True):
            """Create a fake compiler result and a verifiable scratch app."""
            commands.append((list(argv), dict(env)))
            if argv[0] == "cargo":
                binary = self.worktree / "target" / current["profile"] / "dogr-app"
                binary.parent.mkdir(parents=True, exist_ok=True)
                binary.touch()
                artifact = {"reason": "compiler-artifact", "target": {"name": "dogr-app", "kind": ["bin"]},
                            "executable": str(binary)}
                assert stdout_path is not None  # Cargo's JSON stream is always written to a file.
                stdout_path.write_text(json.dumps(artifact) + "\n", encoding="utf-8")
            if argv[0] == "ditto":
                dest = Path(argv[-1])
                (dest / "Contents").mkdir(parents=True)
                (dest / "Contents/Info.plist").write_bytes(plistlib.dumps({"DogrGitCommit": "aaaaaa",
                                                                           "DogrGitCommitFull": "a" * 40,
                                                                           "DogrBuildProfile": current["profile"]}))
                (dest / "identity").write_text(current["identity"], encoding="utf-8")
            return 0

        with mock.patch.object(BUILD, "check_disk"), mock.patch.object(BUILD, "capture", side_effect=capture), \
                mock.patch.object(self.queue, "_run", side_effect=run):
            for profile in ("debug", "release"):
                path = self.queue.submit("main", "a" * 40, profile=profile)
                job = json.loads(path.read_text())
                current.update(profile=profile, identity="first")
                self.queue._build(path, job)
                current["identity"] = "replacement"
                self.queue._build(path, job)
                self.assertEqual((Path(job["app"]) / "identity").read_text(), "replacement")
        submodules = [item[0] for item in commands if item[0][:3] == ["git", "submodule", "update"]]
        self.assertTrue(submodules)
        self.assertTrue(all(f":(exclude){BUILD.PUBLISH_SUBMODULE}" in command for command in submodules))
        cargo = [item for item in commands if item[0][0] == "cargo"]
        packages = [item for item in commands if item[0][0] == "sh"]
        self.assertNotIn("--release", cargo[0][0])
        self.assertIn("--release", cargo[-1][0])
        self.assertTrue(all(item[1]["DOGR_GIT_COMMIT"] == "aaaaaa" for item in cargo))
        for _, env in cargo + packages:
            self.assertEqual(env["DOGR_STRINGS_CSV"], str(self.base / "build-inputs/strings.csv"))
            self.assertEqual(env["DOGR_THEMES_DIR"], str(self.base / "build-inputs/themes"))
            self.assertEqual(env["DOGR_APP_ICON"], str(self.base / "build-inputs/app-icon.svg"))
        self.assertTrue(all("--commit" in item[0] and "a" * 40 in item[0] for item in packages))
        self.assertIn("--debug", packages[0][0])
        self.assertNotIn("--debug", packages[-1][0])

    def test_corrupt_job_stops_queue(self):
        """A damaged record is reported instead of silently skipping a queued build."""
        path = self.queue.submit("main", "a" * 40)
        path.write_text("{invalid", encoding="utf-8")
        with self.assertRaises(BUILD.Failure):
            self.queue.jobs()

    # TEST:tools/build-external-macos.py[parse_preview_build,BuildQueue.submit,BuildQueue._build]
    def test_preview_build_is_forwarded_and_verified(self):
        """A preview build passes DOGR_PREVIEW_BUILD to cargo, --preview-build to packager, and verifies Info.plist."""
        self.assertIsNone(BUILD.parse_preview_build(None))
        self.assertEqual(BUILD.parse_preview_build("2"), 2)
        for bad in ("0", "02", "-1", "abc", 0, True):
            with self.assertRaises(BUILD.Failure):
                BUILD.parse_preview_build(bad)
        # Same commit with different preview_build values are distinct jobs, not duplicates.
        plain_path = self.queue.submit("main", "a" * 40, profile="release")
        preview_path = self.queue.submit("main", "a" * 40, profile="release", preview_build=2)
        with self.assertRaises(BUILD.Failure):
            self.queue.submit("main", "a" * 40, profile="release", preview_build=2)
        plain_job = json.loads(plain_path.read_text(encoding="utf-8"))
        preview_job = json.loads(preview_path.read_text(encoding="utf-8"))
        self.assertNotIn("preview_build", plain_job)
        self.assertEqual(preview_job["preview_build"], 2)

        zig = self.worktree / "tools/zig/zig"
        zig.parent.mkdir(parents=True)
        zig.write_text("#!/bin/sh\n", encoding="utf-8")
        zig.chmod(0o755)
        (self.base / "package-macos.sh").touch()
        for name in ("build-inputs/strings.csv", "build-inputs/themes", "build-inputs/app-icon.svg"):
            item = self.base / name
            item.parent.mkdir(parents=True, exist_ok=True)
            item.mkdir() if name.endswith("/themes") else item.touch()
        commands = []
        plist_preview = {"value": "2"}

        def capture(argv, _cwd):
            """Supply the expected checkout and short commit label."""
            return str(self.worktree) if "--show-toplevel" in argv else ("aaaaaa" if "--short=6" in argv else "")

        def run(argv, _log, env, stdout_path=None, check=True):
            """Record commands and produce a synthetic app with the configured DogrPreviewBuild."""
            commands.append((list(argv), dict(env)))
            if argv[0] == "cargo":
                binary = self.worktree / "target/release/dogr-app"
                binary.parent.mkdir(parents=True, exist_ok=True)
                binary.touch()
                artifact = {"reason": "compiler-artifact", "target": {"name": "dogr-app", "kind": ["bin"]},
                            "executable": str(binary)}
                stdout_path.write_text(json.dumps(artifact) + "\n", encoding="utf-8")
            if argv[0] == "ditto":
                dest = Path(argv[-1])
                (dest / "Contents").mkdir(parents=True)
                info = {"DogrGitCommit": "aaaaaa", "DogrGitCommitFull": "a" * 40, "DogrBuildProfile": "release"}
                if plist_preview["value"] is not None:
                    info["DogrPreviewBuild"] = plist_preview["value"]
                (dest / "Contents/Info.plist").write_bytes(plistlib.dumps(info))
            return 0

        with mock.patch.dict(os.environ, {"DOGR_PREVIEW_BUILD": "99"}), \
                mock.patch.object(BUILD, "check_disk"), mock.patch.object(BUILD, "capture", side_effect=capture), \
                mock.patch.object(self.queue, "_run", side_effect=run):
            self.queue._build(preview_path, preview_job)
            # Non-preview build must drop any inherited DOGR_PREVIEW_BUILD from the caller's environment.
            plist_preview["value"] = None
            self.queue._build(plain_path, plain_job)
            # Mismatched DogrPreviewBuild in the bundle is refused.
            with self.assertRaisesRegex(BUILD.Failure, "preview build"):
                self.queue._build(preview_path, preview_job)
        cargo = [item for item in commands if item[0][0] == "cargo"]
        packages = [item for item in commands if item[0][0] == "sh"]
        self.assertEqual(cargo[0][1].get("DOGR_PREVIEW_BUILD"), "2")
        self.assertNotIn("DOGR_PREVIEW_BUILD", cargo[1][1])
        self.assertIn("--preview-build", packages[0][0])
        self.assertIn("2", packages[0][0])
        self.assertNotIn("--preview-build", packages[1][0])


if __name__ == "__main__":
    unittest.main()
