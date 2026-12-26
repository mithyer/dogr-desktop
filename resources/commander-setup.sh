#!/bin/sh
# What Dogr runs in a terminal of this computer to start the commander of a space: it says what is missing, asks, installs it,
# checks again and becomes `dgrm` in the same terminal. When nothing is missing it only starts `dgrm`, after an update when that is
# older than this Dogr can work with. What it installs is always the newest version tag. It changes no shell profile and it never
# handles a key or a password of a model provider: the person logs in inside pi.
#
#   sh -c "$(cat commander-setup.sh)" dogr-commander-setup <oldest version of dgrm that will do> [look | newest | install]
#
# The settings use the same script without a terminal, so that both find and replace the same `dgrm`: `look` prints what is there in
# one line, `newest` asks GitHub for the newest version tag and prints it, `install` installs or updates `dgrm` and nothing else.
# The word `dogr-commander-setup` is how the window knows that a commander is on its way in a terminal.
# TEST:commander::tests[the_setup_starts_what_is_there_without_asking, the_setup_asks_for_a_login_where_pi_has_no_model, the_setup_installs_what_is_missing_after_a_yes, the_setup_prefers_the_installers_node_to_an_old_one, the_setup_installs_nothing_without_a_yes, the_setup_updates_an_older_dgrm_before_it_starts, the_setup_starts_the_old_dgrm_when_the_update_fails, the_setup_leaves_a_dgrm_that_will_do_and_one_of_somebody_else, the_look_says_what_is_there, the_newest_version_is_the_highest_plain_tag, the_install_of_the_settings_asks_nothing]
set -u

oldest=${1:?the oldest version of dgrm that will do}
job=${2:-start}
# The newest version of dgrm, once find_latest has asked for it.
latest=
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
# Whether the dgrm that is found is the one its installer puts there. Any other one is not Dogr's to replace. The places are those of
# the `install.sh` of dogr-pi-commander.
dgrm_ours() {
  link=${DGRM_BIN:-$HOME/.local/bin}/dgrm
  home=${DGRM_HOME:-$HOME/.local/share/dogr-pi-commander}
  [ "$(command -v dgrm)" -ef "$link" ] || return 1
  case $(readlink "$link") in "$home/current/bin/dgrm.js" | "$home/bin/dgrm.js") ;; *) return 1 ;; esac
}
# The version of dgrm. 0.1.0 does not know the question and refuses it, so its package.json is read; empty when nothing tells it, and
# that counts as too old.
dgrm_version() {
  told=$(dgrm --version 2>/dev/null </dev/null | sed -n 's/^dgrm \([0-9][0-9.]*\)$/\1/p')
  if [ -z "$told" ] && dgrm_ours; then
    told=$(sed -n 's/^ *"version": *"\([0-9.]*\)".*/\1/p' "$(dirname "$(readlink "$link")")/../package.json" 2>/dev/null | head -n 1)
  fi
  printf '%s\n' "$told"
}
# Finds the newest version of dgrm and leaves it in `latest`: the highest tag v1.2.3, as `dgrm update` does (`src/update.ts` of
# dogr-pi-commander). It is the list git itself asks for, which has no hourly limit.
find_latest() {
  latest=$(curl -fsSL --connect-timeout 15 --max-time 30 "https://github.com/mithyer/dogr-pi-commander/info/refs?service=git-upload-pack" | tr -d '\000' |
    sed -n 's|.* refs/tags/v\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)$|\1|p' | sort -t. -k1,1n -k2,2n -k3,3n | tail -n 1)
  if [ -z "$latest" ]; then
    say "The newest version of dgrm could not be looked up."
    return 1
  fi
}
# Installs the newest dgrm, with the script of that version. The script is fetched as a whole first: a download that fails would give
# `sh` nothing to do, which is no error to it.
install_dgrm() {
  [ -n "$latest" ] || find_latest || return 1
  script=$(curl -fsSL --connect-timeout 15 --max-time 60 "https://raw.githubusercontent.com/mithyer/dogr-pi-commander/v$latest/install.sh") || return 1
  printf '%s\n' "$script" | sh -s -- "v$latest" || return 1
  hash -r
}
# pi lists the models it can use under a header; without a login it prints a sentence instead.
model_ok() { pi --list-models 2>/dev/null | head -n 1 | grep -q '^provider'; }

prefer_pi_node

missing() {
  node_ok || say "  - Node.js 22.19 or newer (pi's installer brings it)"
  pi_ok || say "  - pi 1.11.0 or newer"
  dgrm_ok || say "  - dgrm, the commander"
}

case $job in
  look)
    version=none ours=no node=no needs=
    if dgrm_ok; then version=$(dgrm_version); fi
    if dgrm_ok && dgrm_ours; then ours=yes; fi
    if node_ok; then node=yes; else needs="Node.js 22.19"; fi
    pi_ok || needs="${needs:+$needs, }pi 1.11.0"
    # In a frame and on a line of its own: a profile may print something, too.
    printf '\ndogr-look[%s|%s|%s|%s]\n' "$version" "$ours" "$node" "$needs"
    exit 0
    ;;
  newest)
    find_latest || exit 1
    printf '\ndogr-newest[%s]\n' "$latest"
    exit 0
    ;;
  install)
    find_latest || exit 1
    if dgrm_ok; then
      if at_least "$(dgrm_version)" "$latest"; then exit 0; fi
      if ! dgrm_ours; then
        say "$(command -v dgrm) was not installed by Dogr."
        exit 1
      fi
    fi
    install_dgrm || exit 1
    at_least "$(dgrm_version)" "$latest" || { say "dgrm $latest is still not found."; exit 1; }
    exit 0
    ;;
esac

list=$(missing)
if [ -n "$list" ]; then
  say "The commander needs, on this computer:"
  say "$list"
  say ""
  say "This downloads and runs the install scripts of pi (https://pi.dev/install.sh) and of dgrm"
  say "(https://github.com/mithyer/dogr-pi-commander, its newest version)."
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
    { install_dgrm && dgrm_ok; } || stop "dgrm could not be installed."
  fi
fi

# A dgrm that is too old for this Dogr is updated before it starts. Nobody is asked: the person said yes to dgrm before, and a commander
# that runs keeps its own files. Whatever goes wrong here, the commander starts with the version that is there. One that will do starts
# at once and without the network, also when a newer one is out: the window tells of that, and the person decides.
have=$(dgrm_version)
if ! at_least "$have" "$oldest"; then
  if dgrm_ours; then
    say "Updating dgrm ${have:+$have }first, this Dogr needs $oldest or newer. Ctrl+C skips that."
    # Ctrl+C ends the update and not this script.
    trap : INT
    install_dgrm
    trap - INT
    if ! at_least "$(dgrm_version)" "$oldest"; then
      say "dgrm was not updated, see above. The version that is there starts now; the settings of Dogr can try it again."
      # Its window covers this, and the terminal goes when it ends, so this is the only time to read it.
      sleep 4
    fi
  else
    say "$(command -v dgrm) is older than $oldest. Dogr did not install it, so it stays as it is."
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
