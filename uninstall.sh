#!/usr/bin/env bash
# TUI MC Launcher uninstaller (Linux).
#
# Removes only what install.sh installed: the `tui-mc` executable recorded in
# its installation record (and only if the file is unchanged), then the record
# itself. Launcher data is never removed: instances, worlds, mods, shader and
# resource packs, configuration, credentials, Java runtimes and download caches
# stay where they are, and their locations are listed so you can decide.
#
# Run `bash uninstall.sh --help` for the options.
set -euo pipefail
umask 022

EXE="tui-mc"
PREFIX="" DRY_RUN=0
E_USAGE=2 E_NOTHING=3 E_CHANGED=6

say() { printf '%s\n' "$*"; }
die() { local code=$1; shift; printf 'error: %s\n' "$*" >&2; exit "$code"; }

usage() {
	cat <<EOF
Remove the TUI MC Launcher program installed by install.sh.

Usage: bash uninstall.sh [OPTIONS]

  --prefix DIR   The prefix used when installing (default: \$HOME/.local).
  --dry-run      Show what would be removed; remove nothing.
  -h, --help     Show this help.

Only the $EXE executable recorded by install.sh is removed, and only if it is
unchanged since installation, followed by the installation record. Launcher
data is never removed (instances, worlds, mods, shader and resource packs,
configuration, credentials, Java runtimes, download caches); its locations
are listed at the end.

Exit codes: 0 removed (or nothing left to remove), 2 usage, 3 no installation
record for this prefix, 6 the recorded file was changed or replaced (not removed).
EOF
}

while (( $# )); do
	case "$1" in
		-h|--help) usage; exit 0 ;;
		--prefix) [[ $# -ge 2 && -n "$2" ]] || die $E_USAGE "--prefix needs a directory"; PREFIX=$2; shift ;;
		--prefix=*) PREFIX=${1#*=} ;;
		--dry-run) DRY_RUN=1 ;;
		*) die $E_USAGE "unknown option: $1 (see --help)" ;;
	esac
	shift
done
[[ -n "$PREFIX" ]] || { [[ -n "${HOME:-}" ]] || die $E_USAGE "HOME is not set; use --prefix DIR"; PREFIX="$HOME/.local"; }
case "$PREFIX" in /*) ;; *) PREFIX="$PWD/$PREFIX" ;; esac
MANIFEST_DIR="${PREFIX%/}/share/tui-mc-launcher-install"
MANIFEST="$MANIFEST_DIR/manifest"

value() { awk -F= -v k="$1" '$1==k {sub(/^[^=]*=/, ""); print; exit}' "$MANIFEST"; }

data_locations() {
	local home=${HOME:-} config=${XDG_CONFIG_HOME:-} data=${XDG_DATA_HOME:-} cache=${XDG_CACHE_HOME:-} state=${XDG_STATE_HOME:-}
	[[ -n "$config" ]] || config="$home/.config"
	[[ -n "$data" ]] || data="$home/.local/share"
	[[ -n "$cache" ]] || cache="$home/.cache"
	[[ -n "$state" ]] || state="$home/.local/state"
	local any=0 id dir
	for id in tui-mc-launcher prism-cli; do
		for dir in "$config/$id" "$data/$id" "$cache/$id" "$state/$id"; do
			if [[ -e "$dir" ]]; then
				(( any )) || say "Launcher data that is NOT removed (delete it yourself only if you are sure; see docs/INSTALL.md):"
				say "  $dir"
				any=1
			fi
		done
	done
	(( any )) || say "No launcher data was found in the default locations (data kept with --root elsewhere is not checked)."
	return 0
}

if [[ ! -f "$MANIFEST" ]]; then
	say "No installation record found at $MANIFEST: nothing installed by install.sh under $PREFIX."
	say "(If you installed with a different --prefix, pass the same --prefix here.)"
	data_locations
	exit $E_NOTHING
fi
[[ "$(value format)" == 1 ]] || die $E_USAGE "unknown installation record format in $MANIFEST; nothing removed"
path=$(value path)
sha=$(value sha256)
prev=$(value previous_sha256)
[[ "$path" == "${PREFIX%/}/bin/$EXE" ]] || die $E_USAGE "the installation record names an unexpected path ($path); nothing removed"

remove_exe=0
if [[ -L "$path" ]]; then
	die $E_CHANGED "$path is now a symbolic link, not the installed file; nothing removed"
elif [[ -f "$path" ]]; then
	actual=$(sha256sum -- "$path" | awk '{print $1}')
	if [[ "$actual" == "$sha" || ( -n "$prev" && "$actual" == "$prev" ) ]]; then
		remove_exe=1
	else
		die $E_CHANGED "$path was changed or replaced since installation (it is not the file install.sh installed); nothing removed. Remove it yourself if you are sure."
	fi
elif [[ -e "$path" ]]; then
	die $E_CHANGED "$path is not a regular file; nothing removed"
else
	say "$path is already gone."
fi

say "Will remove:"
(( remove_exe )) && say "  $path   ($EXE $(value version), installed by install.sh)"
say "  $MANIFEST   (installation record)"
say "  and the directories install.sh created for them, if they are empty"
if (( DRY_RUN )); then
	say "Dry run: nothing was removed."
else
	created=$(value created_dirs)
	(( remove_exe )) && rm -f -- "$path"
	rm -f -- "$MANIFEST"
	rmdir -- "$MANIFEST_DIR" 2>/dev/null || true
	# Directories install.sh created, deepest first, only if now empty.
	IFS=: read -r -a dirs <<<"$created"
	for (( i=${#dirs[@]}-1; i>=0; i-- )); do
		[[ -n "${dirs[i]}" && "${dirs[i]}" == "${PREFIX%/}"* ]] && rmdir -- "${dirs[i]}" 2>/dev/null || true
	done
	say "Removed."
fi
say ""
data_locations
