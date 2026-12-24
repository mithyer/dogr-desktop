#!/bin/sh
# What Dogr runs in a terminal of this computer to start the commander of a space: it says what is missing, asks, installs it,
# checks again and becomes `dgrm` in the same terminal. When nothing is missing it only starts `dgrm`. It changes no shell
# profile and it never handles a key or a password of a model provider: the person logs in inside pi.
#
#   sh -c "$(cat commander-setup.sh)" dogr-commander-setup <commit of dogr-pi-commander>
#
# The word `dogr-commander-setup` is how the window knows that a commander is on its way in a terminal.
# TEST:commander::tests[the_setup_starts_what_is_there_without_asking, the_setup_asks_for_a_login_where_pi_has_no_model, the_setup_installs_what_is_missing_after_a_yes, the_setup_prefers_the_installers_node_to_an_old_one, the_setup_installs_nothing_without_a_yes]
set -u

ref=${1:?the commit of dogr-pi-commander}
# Where the two installers put their programs. After the person's own folders, so that theirs go first. What the terminal had
# before is kept: the check at the end must not find them only because of this line.
before=$PATH
# The Node.js that pi's installer brings, when it had to.
pi_node=${XDG_DATA_HOME:-$HOME/.local/share}/pi-node/current/bin
PATH=$PATH:$HOME/.local/bin:$pi_node
export PATH

say() { printf '%s\n' "$*"; }

# Says why the commander was not started and ends; the terminal keeps its shell.
stop() {
  say ""
  say "The commander was not started: $*"
  exit 1
}

# Whether version $1 is $2 or newer. Anything that is no version counts as too old.
at_least() {
  [ "$(printf '%s\n%s\n' "$2" "$1" | sort -t. -k1,1n -k2,2n -k3,3n | head -n 1)" = "$2" ]
}
node_ok() { command -v node >/dev/null 2>&1 && at_least "$(node --version 2>/dev/null | sed 's/^v//')" 22.19.0; }
# A Node.js of the person that is too old would go before the one of pi's installer; `dgrm` and its installer take the first.
prefer_pi_node() {
  if ! node_ok && [ -x "$pi_node/node" ]; then PATH=$pi_node:$PATH; fi
  hash -r
}
pi_ok() { command -v pi >/dev/null 2>&1 && at_least "$(pi --version 2>&1 | tail -n 1)" 1.11.0; }
dgrm_ok() { command -v dgrm >/dev/null 2>&1; }
# pi lists the models it can use under a header; without a login it prints a sentence instead.
model_ok() { pi --list-models 2>/dev/null | head -n 1 | grep -q '^provider'; }

prefer_pi_node

missing() {
  node_ok || say "  - Node.js 22.19 or newer (pi's installer brings it)"
  pi_ok || say "  - pi 1.11.0 or newer"
  dgrm_ok || say "  - dgrm, the commander"
}

list=$(missing)
if [ -n "$list" ]; then
  say "The commander needs, on this computer:"
  say "$list"
  say ""
  say "This downloads and runs the install scripts of pi (https://pi.dev/install.sh) and of dgrm"
  say "(https://github.com/mithyer/dogr-pi-commander, commit $ref)."
  printf 'Install now? [y/N] '
  read -r answer || answer=
  case $answer in
    [yY] | [yY][eE][sS]) ;;
    *) stop "nothing was installed." ;;
  esac
  if ! command -v pi >/dev/null 2>&1 || ! node_ok; then
    curl -fsSL https://pi.dev/install.sh | sh || stop "pi's installer failed."
    prefer_pi_node
  fi
  pi_ok || pi update || stop "pi could not be updated."
  { pi_ok && node_ok; } || stop "pi 1.11.0 and Node.js 22.19 are still not found. Look at the messages above."
  if ! dgrm_ok; then
    curl -fsSL "https://raw.githubusercontent.com/mithyer/dogr-pi-commander/$ref/install.sh" | sh -s -- "$ref"
    hash -r
    # A download that fails gives `sh` nothing to do, which is no error to it, so look for the program itself.
    dgrm_ok || stop "dgrm could not be installed."
  fi
fi

# pi is asked only where a login is likely to be missing: it takes a second or two, and a commander that is already set up
# starts at once. Right after an installation it is always asked.
# pi writes an empty `{}` before anybody logged in, so look for a name in one of the two files.
configured() {
  dir=${PI_CODING_AGENT_DIR:-$HOME/.pi/agent}
  grep -qs '"' "$dir/auth.json" "$dir/models.json"
}

if { [ -n "$list" ] || ! configured; } && ! model_ok; then
  say ""
  say "pi has no model to use yet. It starts now: type /login, choose your provider, then type /quit."
  pi
  model_ok || stop "pi still has no model. Start the commander again after you logged in."
fi

# Dogr looks for the programs in a login shell, so say when such a shell does not find them.
if [ -n "$list" ] && ! PATH=$before "${SHELL:-/bin/sh}" -lc 'command -v dgrm && command -v node && command -v pi' >/dev/null 2>&1; then
  say ""
  say "Your login shell does not find all of them. Add this line to its profile (zsh: ~/.zprofile):"
  say "  export PATH=\"$(dirname "$(command -v dgrm)"):$(dirname "$(command -v node)"):\$PATH\""
fi

exec dgrm
