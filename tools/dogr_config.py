#!/usr/bin/env python3
"""Load one Git-ignored machine configuration shared by this repository's worktrees.

TEST:tools/test-dogr-config.py[ConfigTests]
"""

from dataclasses import dataclass
import json
import os
from pathlib import Path
import subprocess


# A single file can gain further top-level sections without changing build configuration.
CONFIG_NAME = ".dogr-local.json"
# An explicit path also lets an installed launcher work outside any Git worktree.
CONFIG_ENV = "DOGR_LOCAL_CONFIG"


class ConfigError(Exception):
    """A machine configuration is missing, invalid, or cannot be located."""


@dataclass(frozen=True)
class ExternalConfig:
    """Validated external-build settings from the machine configuration."""

    # The shared config file, also passed to detached external workers.
    config_path: Path
    # The absolute directory containing the build worktree, queue and output.
    root: Path


# TEST:tools/test-dogr-config.py[ConfigTests.test_shared_file_is_found_from_linked_worktree]
def find_config(project: Path) -> Path:
    """Find the primary worktree's ignored config, or use an explicit environment override.

    Args:
        project: A directory inside any worktree of the repository.

    Returns:
        The absolute machine configuration path.

    Raises:
        ConfigError: Git metadata cannot locate the primary worktree or the override is not absolute.
    """
    override = os.environ.get(CONFIG_ENV)
    if override:
        path = Path(override).expanduser()
        if not path.is_absolute():
            raise ConfigError(f"{CONFIG_ENV} must be an absolute file path")
        return path
    try:
        result = subprocess.run(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd=project,
                                check=True, capture_output=True, text=True)
        common = Path(result.stdout.strip())
        # A submodule or separate Git directory records the real primary worktree relative to the common Git dir.
        worktree = subprocess.run(["git", "config", "--file", str(common / "config"), "--get", "core.worktree"],
                                  check=False, capture_output=True, text=True)
        if worktree.returncode == 0:
            primary = (common / worktree.stdout.strip()).resolve()
        elif worktree.returncode == 1 and common.name == ".git":
            primary = common.parent
        elif worktree.returncode == 1:
            # A separate Git directory may omit core.worktree; its direct caller can still identify itself.
            top = subprocess.run(["git", "rev-parse", "--show-toplevel"], cwd=project, check=True,
                                 capture_output=True, text=True).stdout.strip()
            primary = Path(top)
            dot_git = primary / ".git"
            text = dot_git.read_text(encoding="utf-8").strip() if dot_git.is_file() else ""
            reference = text.removeprefix("gitdir: ").strip() if text.startswith("gitdir: ") else ""
            if not reference or (primary / reference).resolve() != common.resolve():
                raise ConfigError(f"cannot determine the primary worktree; set {CONFIG_ENV}")
        else:
            raise ConfigError(f"cannot determine the primary worktree; set {CONFIG_ENV}")
        return primary / CONFIG_NAME
    except (OSError, subprocess.CalledProcessError) as error:
        raise ConfigError(f"cannot locate the repository configuration; set {CONFIG_ENV}: {error}") from error


# TEST:tools/test-dogr-config.py[ConfigTests.test_invalid_or_missing_values_are_refused]
def load_external_config(project: Path) -> ExternalConfig:
    """Read and validate external-build settings while allowing unrelated future settings.

    Args:
        project: A directory inside the repository, unless `DOGR_LOCAL_CONFIG` is set.

    Returns:
        The validated config path and build root, which may be on a local or external disk.

    Raises:
        ConfigError: The file or required values are missing or malformed.
    """
    path = find_config(project)
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        root = data["build"]["root"]
    except (OSError, ValueError, KeyError, TypeError) as error:
        raise ConfigError(f"cannot read build.root from {path}: {error}") from error
    if (not isinstance(root, str) or not Path(root).is_absolute() or not root.strip()
            or ".." in Path(root).parts):
        raise ConfigError(f"build.root in {path} must be an absolute directory without '..'")
    return ExternalConfig(config_path=path, root=Path(root))
