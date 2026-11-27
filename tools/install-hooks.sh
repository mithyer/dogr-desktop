#!/bin/sh
# Point this clone at the tracked hooks in tools/hooks: the English-only check (pre-commit, commit-msg) and the
# build output cleanup (post-commit, AGENTS.md rule 10).
# Run once after cloning (the hooks are not part of a clone's own .git folder): tools/install-hooks.sh
set -e
cd "$(git rev-parse --show-toplevel)"
git config core.hooksPath tools/hooks
echo "hooks installed: core.hooksPath=$(git config core.hooksPath)"
