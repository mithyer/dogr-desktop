#!/usr/bin/env python3
"""Test the Git-ignored, shared machine configuration without changing a real repository.

Run: python3 tools/test-dogr-config.py
"""

import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

import dogr_config as config


class ConfigTests(unittest.TestCase):
    """Exercise config discovery, validation and linked-worktree sharing in scratch directories."""

    def setUp(self):
        """Create a scratch Git repository with one linked worktree and one ignored config."""
        self.temp = tempfile.TemporaryDirectory(prefix="dogr-config-test-", dir="/tmp")
        self.base = Path(self.temp.name)
        self.repo = self.base / "repo"
        self.linked = self.base / "linked"
        self.repo.mkdir()
        subprocess.run(["git", "init", "-q", str(self.repo)], check=True)
        (self.repo / "file").write_text("tracked\n", encoding="utf-8")
        self.git("add", "file")
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-qm", "initial")
        self.git("worktree", "add", "--detach", "-q", str(self.linked))
        self.path = self.repo / config.CONFIG_NAME
        self.valid = {"build": {"root": "/Volumes/Example/dogr-desktop"}, "future_setting": {"enabled": True}}
        self.path.write_text(json.dumps(self.valid), encoding="utf-8")
        # Tests must not inherit the real installed launcher's override.
        self.clean_env = mock.patch.dict(os.environ, {config.CONFIG_ENV: ""})
        self.clean_env.start()

    def tearDown(self):
        """Remove only the isolated repository and its linked worktree."""
        self.clean_env.stop()
        self.temp.cleanup()

    def git(self, *args):
        """Run Git in the scratch primary worktree.

        Args:
            *args: Arguments passed to Git.

        Returns:
            The trimmed standard output.
        """
        return subprocess.run(["git", *args], cwd=self.repo, check=True, capture_output=True, text=True).stdout.strip()

    def test_shared_file_is_found_from_linked_worktree(self):
        """All linked worktrees use the primary checkout's same machine config."""
        self.assertEqual(config.find_config(self.linked).resolve(), self.path.resolve())
        loaded = config.load_external_config(self.linked)
        self.assertEqual(loaded.root, Path("/Volumes/Example/dogr-desktop"))
        self.assertEqual(loaded.config_path.resolve(), self.path.resolve())

    def test_explicit_override_works_outside_a_repository(self):
        """Installed launchers can pass the same absolute config path when outside Git."""
        with mock.patch.dict(os.environ, {config.CONFIG_ENV: str(self.path)}):
            self.assertEqual(config.load_external_config(self.base).config_path, self.path)
        with mock.patch.dict(os.environ, {config.CONFIG_ENV: "relative.json"}):
            with self.assertRaises(config.ConfigError):
                config.find_config(self.base)

    def test_invalid_or_missing_values_are_refused(self):
        """Missing configuration and unsafe paths fail instead of falling back to an internal disk."""
        for value in ({}, {"build": {"root": "relative"}}, {"build": {"root": ""}},
                      {"build": {"root": "/Volumes/Disk/../other"}}, {"build": []}):
            self.path.write_text(json.dumps(value), encoding="utf-8")
            with self.assertRaises(config.ConfigError):
                config.load_external_config(self.linked)
        self.path.unlink()
        with self.assertRaises(config.ConfigError):
            config.load_external_config(self.linked)

    def test_separate_git_directory_resolves_primary_worktree(self):
        """A submodule-style separate Git directory also resolves its real checkout."""
        other = self.base / "separate-worktree"
        gitdir = self.base / "separate-git"
        subprocess.run(["git", "init", "-q", "--separate-git-dir", str(gitdir), str(other)], check=True)
        self.assertEqual(config.find_config(other).resolve(), (other / config.CONFIG_NAME).resolve())


if __name__ == "__main__":
    unittest.main()
