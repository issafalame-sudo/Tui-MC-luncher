#!/usr/bin/env bash
# TUI MC Launcher installer (Linux).
#
# Installs the `tui-mc` executable for the current user. By default it uses a
# published GitHub Release that matches this system (verified with SHA-256
# before anything runs), or, if there is none, offers to build from this
# source checkout with `cargo build --release --locked`.
#
# It never uses sudo, never installs system packages, never pipes a download
# into a shell, never edits shell configuration files, and never touches
# launcher data (instances, worlds, mods, configuration, runtimes, caches).
#
# Run `bash install.sh --help` for the options and exit codes.
set -euo pipefail
umask 022

REPO_SLUG="issafalame-sudo/Tui-MC-luncher"
EXE="tui-mc"
ARCHIVE_PREFIX="tui-mc-launcher"
PRE_ALPHA_TAG="v0.1.0-pre-alpha.1"
MIN_GLIBC="2.34"            # release archives are built with the official toolchain
MIN_RUST="1.100"            # workspace rust-version
MAX_ARCHIVE_BYTES=104857600 # 100 MiB
MAX_UNPACKED_BYTES=314572800
# Files a release archive may contain (exactly these; the executable and
# LICENSE are required).
ALLOWED_MEMBERS="tui-mc LICENSE README.md INSTALL.md KNOWN_ISSUES.md SECURITY.md RELEASE-NOTES.md THIRD-PARTY-NOTICES.txt SBOM.cdx.json"

E_USAGE=2 E_NO_RELEASE=3 E_PREREQ=4 E_VERIFY=5 E_DEST=6 E_PLATFORM=7

MODE=auto RELEASE_TAG="" ARCHIVE="" CHECKSUMS="" PREFIX="" DRY_RUN=0 ASSUME_YES=0 FORCE=0
SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
WORK="" STAGED_BIN="" STAGED_MANIFEST=""

say() { printf '%s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
die() { local code=$1; shift; printf 'error: %s\n' "$*" >&2; exit "$code"; }
run() { if (( DRY_RUN )); then say "[dry-run] $*"; else "$@"; fi; }

usage() {
	cat <<EOF
Install TUI MC Launcher (the \`$EXE\` command) for the current user.

Usage: bash install.sh [OPTIONS]

Where the executable comes from (default: automatic):
  (no option)           Use the newest published GitHub Release that matches this
                        system; if there is none, offer to build from this checkout.
  --release TAG         Use a specific published release, e.g. $PRE_ALPHA_TAG.
  --pre-alpha           Same as --release $PRE_ALPHA_TAG.
  --archive FILE        Use a local release archive (tui-mc-launcher-<version>-x86_64-linux.tar.gz)
  --checksums FILE        with its SHA256SUMS file (required with --archive).
  --from-source         Build this checkout with \`cargo build --release --locked\`.

Where it goes:
  --prefix DIR          Install DIR/bin/$EXE (default: \$HOME/.local, so ~/.local/bin/$EXE).

Behaviour:
  --dry-run             Show what would be done; change nothing (a source build is not run).
  -y, --yes             Accept the source-build fallback without asking.
  --force               Replace an existing $EXE that this installer did not install.
  -h, --help            Show this help.

The installer never uses sudo or installs system packages, never runs a download
it has not verified, never edits shell files, and never touches launcher data
(instances, worlds, mods, configuration, Java runtimes, caches).

This is an experimental technical pre-alpha: Minecraft sign-in and gameplay are
not available, and Minecraft's game files are not downloaded.

Exit codes: 0 success, 1 unexpected error, 2 usage, 3 no compatible release and no
source build, 4 missing prerequisites, 5 verification failed (checksum or archive
contents), 6 destination problem (refused overwrite, not writable), 7 unsupported
platform, 130/143 interrupted.
EOF
}

# --- cleanup and interruption -------------------------------------------
cleanup() {
	[[ -n "$STAGED_BIN" && -e "$STAGED_BIN" ]] && rm -f -- "$STAGED_BIN"
	[[ -n "$STAGED_MANIFEST" && -e "$STAGED_MANIFEST" ]] && rm -f -- "$STAGED_MANIFEST"
	[[ -n "$WORK" && -d "$WORK" ]] && rm -rf -- "$WORK"
	return 0
}
interrupted() {
	trap - EXIT INT TERM
	cleanup
	printf '\ninterrupted: nothing was installed or changed (any previous installation is intact)\n' >&2
	exit "$1"
}
trap cleanup EXIT
trap 'interrupted 130' INT
trap 'interrupted 143' TERM

# --- arguments -----------------------------------------------------------
while (( $# )); do
	case "$1" in
		-h|--help) usage; exit 0 ;;
		--release) [[ $# -ge 2 && -n "$2" ]] || die $E_USAGE "--release needs a tag (for example $PRE_ALPHA_TAG)"; MODE=release RELEASE_TAG=$2; shift ;;
		--release=*) MODE=release RELEASE_TAG=${1#*=} ;;
		--pre-alpha) MODE=release RELEASE_TAG=$PRE_ALPHA_TAG ;;
		--archive) [[ $# -ge 2 ]] || die $E_USAGE "--archive needs a file"; MODE=archive ARCHIVE=$2; shift ;;
		--checksums) [[ $# -ge 2 ]] || die $E_USAGE "--checksums needs a file"; CHECKSUMS=$2; shift ;;
		--from-source) MODE=source ;;
		--prefix) [[ $# -ge 2 && -n "$2" ]] || die $E_USAGE "--prefix needs a directory"; PREFIX=$2; shift ;;
		--prefix=*) PREFIX=${1#*=} ;;
		--dry-run) DRY_RUN=1 ;;
		-y|--yes) ASSUME_YES=1 ;;
		--force) FORCE=1 ;;
		*) die $E_USAGE "unknown option: $1 (see --help)" ;;
	esac
	shift
done
if [[ $MODE == archive && -z "$CHECKSUMS" ]]; then die $E_USAGE "--archive needs --checksums SHA256SUMS"; fi
if [[ -n "$CHECKSUMS" && $MODE != archive ]]; then die $E_USAGE "--checksums is only used with --archive"; fi
if [[ -n "$RELEASE_TAG" && ! "$RELEASE_TAG" =~ ^v?[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
	die $E_USAGE "invalid release tag: $RELEASE_TAG"
fi

# --- platform ------------------------------------------------------------
OS=$(uname -s 2>/dev/null || echo unknown)
ARCH=$(uname -m 2>/dev/null || echo unknown)
DISTRO_ID="" DISTRO_LIKE="" DISTRO_NAME="Linux"
if [[ -r /etc/os-release ]]; then
	# shellcheck disable=SC1091
	DISTRO_ID=$(. /etc/os-release && printf '%s' "${ID:-}")
	# shellcheck disable=SC1091
	DISTRO_LIKE=$(. /etc/os-release && printf '%s' "${ID_LIKE:-}")
	# shellcheck disable=SC1091
	DISTRO_NAME=$(. /etc/os-release && printf '%s' "${PRETTY_NAME:-Linux}")
fi
glibc_version() {
	local v=""
	v=$(getconf GNU_LIBC_VERSION 2>/dev/null | awk '{print $2}') || true
	if [[ -z "$v" ]]; then
		v=$(ldd --version 2>/dev/null | head -n1 | grep -oE '[0-9]+\.[0-9]+$') || true
	fi
	printf '%s' "$v"
}
version_ge() { # version_ge A B: A >= B (dotted numbers)
	local IFS=.
	local -a a b
	read -r -a a <<<"$1"
	read -r -a b <<<"$2"
	local i
	for i in 0 1 2; do
		local x=${a[i]:-0} y=${b[i]:-0}
		x=${x%%[!0-9]*} y=${y%%[!0-9]*}
		(( 10#${x:-0} > 10#${y:-0} )) && return 0
		(( 10#${x:-0} < 10#${y:-0} )) && return 1
	done
	return 0
}
GLIBC=$(glibc_version)

[[ $OS == Linux ]] || die $E_PLATFORM "unsupported operating system: $OS. TUI MC Launcher currently supports Linux only."
if (( EUID == 0 )); then warn "running as root is not needed; the installer installs for the current user only"; fi

# A release binary needs x86_64 and glibc >= MIN_GLIBC. Prints the reason when not.
release_compatible() {
	if [[ $ARCH != x86_64 ]]; then
		say "Release binaries exist for x86_64 only; this system is $ARCH."
		return 1
	fi
	if [[ -z "$GLIBC" ]]; then
		say "No GNU C library (glibc) was detected (for example a musl system); release binaries need glibc $MIN_GLIBC or newer."
		return 1
	fi
	if ! version_ge "$GLIBC" "$MIN_GLIBC"; then
		say "This system has glibc $GLIBC; release binaries need glibc $MIN_GLIBC or newer."
		return 1
	fi
	return 0
}

# --- destination ---------------------------------------------------------
[[ -n "$PREFIX" ]] || { [[ -n "${HOME:-}" ]] || die $E_DEST "HOME is not set; use --prefix DIR"; PREFIX="$HOME/.local"; }
case "$PREFIX" in /*) ;; *) PREFIX="$PWD/$PREFIX" ;; esac
[[ "$PREFIX" != *$'\n'* && "$PREFIX" != *:* ]] || die $E_USAGE "the prefix must not contain a newline or a colon (it would break PATH)"
BIN_DIR="${PREFIX%/}/bin"
DEST="$BIN_DIR/$EXE"
MANIFEST_DIR="${PREFIX%/}/share/tui-mc-launcher-install"
MANIFEST="$MANIFEST_DIR/manifest"

sha256_of() { sha256sum -- "$1" | awk '{print $1}'; }
manifest_value() { [[ -f "$MANIFEST" ]] && awk -F= -v k="$1" '$1==k {sub(/^[^=]*=/, ""); print; exit}' "$MANIFEST"; }

# Whether DEST is ours: recorded by our manifest with matching content
# (the current or the previous hash, which covers an interrupted update).
dest_is_ours() {
	[[ -f "$MANIFEST" && -f "$DEST" && ! -L "$DEST" ]] || return 1
	[[ "$(manifest_value path)" == "$DEST" ]] || return 1
	local h; h=$(sha256_of "$DEST")
	[[ "$h" == "$(manifest_value sha256)" || ( -n "$(manifest_value previous_sha256)" && "$h" == "$(manifest_value previous_sha256)" ) ]]
}

check_destination() {
	if [[ -e "$DEST" || -L "$DEST" ]]; then
		if dest_is_ours; then
			say "An earlier installation by this installer is at $DEST: it will be replaced."
		elif (( FORCE )); then
			warn "$DEST was not installed by this installer (or was changed since); replacing it because of --force"
		else
			die $E_DEST "$DEST already exists and was not installed by this installer (or was changed since). Nothing was changed. Remove it yourself, choose another --prefix, or pass --force to replace it."
		fi
	fi
	if [[ -d "$BIN_DIR" && ! -w "$BIN_DIR" ]]; then
		die $E_DEST "$BIN_DIR is not writable. Choose a directory you own with --prefix (this installer never uses sudo)."
	fi
}

# --- downloads -----------------------------------------------------------
fetch() { # fetch URL FILE: HTTPS only
	if command -v curl >/dev/null 2>&1; then
		curl --proto '=https' --tlsv1.2 --fail --silent --show-error --location --retry 2 --max-time 300 -o "$2" -- "$1"
	elif command -v wget >/dev/null 2>&1; then
		wget --https-only --quiet --tries=3 --timeout=60 -O "$2" -- "$1"
	else
		return 127
	fi
}
need_downloader() {
	command -v curl >/dev/null 2>&1 || command -v wget >/dev/null 2>&1 ||
		die $E_PREREQ "downloading a release needs curl or wget; install one with your package manager, or use --from-source"
}

# Newest published release with a Linux x86_64 archive: prints its tag, or nothing.
find_release() {
	local api="$WORK/releases.json"
	if ! fetch "https://api.github.com/repos/$REPO_SLUG/releases?per_page=30" "$api"; then
		return 2
	fi
	grep -oE '"browser_download_url": *"https://github\.com/[^"]+/releases/download/[^"/]+/'"$ARCHIVE_PREFIX"'-[0-9A-Za-z.+-]+-x86_64-linux\.tar\.gz"' "$api" |
		head -n1 | sed -E 's#.*/releases/download/([^/]+)/.*#\1#' || true
}

# --- archive verification ------------------------------------------------
# verify_archive ARCHIVE SUMS: sets VERIFIED_VERSION on success.
VERIFIED_VERSION="" UNPACKED_EXE=""
verify_archive() {
	local archive=$1 sums=$2 name version size expected actual top
	name=$(basename -- "$archive")
	[[ "$name" =~ ^${ARCHIVE_PREFIX}-([0-9A-Za-z.+-]+)-x86_64-linux\.tar\.gz$ ]] ||
		die $E_VERIFY "unexpected archive name: $name"
	version=${BASH_REMATCH[1]}
	[[ -f "$archive" && ! -L "$archive" ]] || die $E_VERIFY "archive not found (or a symbolic link): $archive"
	[[ -f "$sums" ]] || die $E_VERIFY "checksum file not found: $sums"
	size=$(stat -c %s -- "$archive")
	(( size <= MAX_ARCHIVE_BYTES )) || die $E_VERIFY "archive is larger than expected ($size bytes)"
	expected=$(awk -v n="$name" '{f=$2; sub(/^\*/, "", f)} f==n {print $1}' "$sums")
	[[ $(printf '%s\n' "$expected" | grep -c .) -eq 1 && "$expected" =~ ^[0-9a-f]{64}$ ]] ||
		die $E_VERIFY "SHA256SUMS has no single valid entry for $name"
	actual=$(sha256_of "$archive")
	[[ "$actual" == "$expected" ]] ||
		die $E_VERIFY "checksum mismatch for $name (expected $expected, got $actual). The archive was not installed or run."
	say "Checksum verified: $name ($actual)."
	top="${ARCHIVE_PREFIX}-${version}-x86_64-linux"
	# Every entry: a directory or a regular file, inside $top, with an allowed name.
	local listing names total=0 line type entry_size path rel seen=" " count=0
	listing=$(tar -tvzf "$archive" 2>/dev/null) || die $E_VERIFY "the archive cannot be read"
	names=$(tar -tzf "$archive" 2>/dev/null) || die $E_VERIFY "the archive cannot be read"
	while IFS= read -r line; do
		type=${line:0:1}
		entry_size=$(awk '{print $3}' <<<"$line")
		[[ "$type" == "-" || "$type" == "d" ]] || die $E_VERIFY "the archive contains a link or special file; refused"
		[[ "$entry_size" =~ ^[0-9]+$ ]] || die $E_VERIFY "unexpected archive listing"
		total=$(( total + entry_size ))
	done <<<"$listing"
	(( total <= MAX_UNPACKED_BYTES )) || die $E_VERIFY "the archive would unpack to $total bytes; refused"
	while IFS= read -r path; do
		[[ -n "$path" ]] || continue
		[[ "$path" != /* && "$path" != *..* && "$path" != *\\* ]] || die $E_VERIFY "unsafe path in the archive: $path"
		if [[ "$path" == "$top/" || "$path" == "$top" ]]; then continue; fi
		rel=${path#"$top"/}
		[[ "$rel" != "$path" && "$rel" != */* ]] || die $E_VERIFY "unexpected path in the archive: $path"
		[[ " $ALLOWED_MEMBERS " == *" $rel "* ]] || die $E_VERIFY "unexpected file in the archive: $rel"
		[[ "$seen" != *" $rel "* ]] || die $E_VERIFY "duplicate file in the archive: $rel"
		seen="$seen$rel "
		count=$(( count + 1 ))
	done <<<"$names"
	[[ "$seen" == *" $EXE "* && "$seen" == *" LICENSE "* ]] || die $E_VERIFY "the archive lacks $EXE or LICENSE"
	say "Archive contents verified: $count allowed files, no links, no unsafe paths."
	VERIFIED_VERSION=$version
}

# Extract a verified archive; sets UNPACKED_EXE.
unpack() {
	local archive=$1 version=$2 dir="$WORK/unpacked" exe
	mkdir -p -- "$dir"
	tar -xzf "$archive" -C "$dir" --no-same-owner --no-same-permissions || die $E_VERIFY "extraction failed"
	exe="$dir/${ARCHIVE_PREFIX}-${version}-x86_64-linux/$EXE"
	[[ -f "$exe" && ! -L "$exe" ]] || die $E_VERIFY "$EXE missing after extraction"
	[[ "$(head -c 4 -- "$exe" | od -An -tx1 | tr -d ' \n')" == "7f454c46" ]] || die $E_VERIFY "$EXE is not a Linux executable"
	chmod 0755 -- "$exe"
	UNPACKED_EXE=$exe
}

# --- source build --------------------------------------------------------
dependency_help() {
	say ""
	say "Install the missing tools yourself, then run this installer again. For $DISTRO_NAME:"
	local family="$DISTRO_ID $DISTRO_LIKE"
	case " $family " in
		*" fedora "*|*" rhel "*|*" centos "*)
			say "  sudo dnf install gcc rust cargo        # Rust from Fedora (check it is $MIN_RUST or newer)" ;;
		*" debian "*|*" ubuntu "*)
			say "  sudo apt install build-essential       # a C compiler and linker"
			say "  Rust $MIN_RUST or newer: the distribution's rustc is usually older; use rustup (https://rustup.rs)" ;;
		*" arch "*)
			say "  sudo pacman -S --needed base-devel rust" ;;
		*" opensuse"*|*" suse "*)
			say "  sudo zypper install gcc rust cargo" ;;
		*)
			say "  a C compiler (gcc or clang) and Rust $MIN_RUST or newer with Cargo" ;;
	esac
	say "  Rust can also be installed for your user with rustup: see https://rustup.rs"
	say "  (read the instructions there; this installer never runs downloaded scripts)."
}

check_source_prerequisites() {
	[[ -f "$SCRIPT_DIR/Cargo.toml" && -d "$SCRIPT_DIR/crates/cli" ]] ||
		die $E_PREREQ "a source build needs the repository checkout this script belongs to (Cargo.toml not found next to install.sh)"
	local missing=() rustc_v=""
	command -v cargo >/dev/null 2>&1 || missing+=("cargo")
	if command -v rustc >/dev/null 2>&1; then
		rustc_v=$(rustc --version 2>/dev/null | awk '{print $2}')
		if [[ -z "$rustc_v" ]] || ! version_ge "$rustc_v" "$MIN_RUST"; then missing+=("Rust $MIN_RUST or newer (found ${rustc_v:-an unknown version})"); fi
	else
		missing+=("rustc (Rust $MIN_RUST or newer)")
	fi
	if ! command -v cc >/dev/null 2>&1 && ! command -v gcc >/dev/null 2>&1 && ! command -v clang >/dev/null 2>&1; then
		missing+=("a C compiler (cc, gcc or clang), needed by the TLS library")
	fi
	if (( ${#missing[@]} )); then
		printf 'error: missing prerequisites for a source build:\n' >&2
		printf '  - %s\n' "${missing[@]}" >&2
		dependency_help >&2
		exit $E_PREREQ
	fi
	say "Building from source with Rust $rustc_v."
	if [[ $ARCH != x86_64 ]]; then warn "$ARCH builds are untested; only Linux x86_64 is tested"; fi
}

build_from_source() {
	check_source_prerequisites
	local target_dir=${CARGO_TARGET_DIR:-$SCRIPT_DIR/target}
	case "$target_dir" in /*) ;; *) target_dir="$SCRIPT_DIR/$target_dir" ;; esac
	if (( DRY_RUN )); then
		say "[dry-run] (cd $SCRIPT_DIR && cargo build --release --locked)"
		BUILT="$target_dir/release/$EXE"
		return 0
	fi
	say "Running: cargo build --release --locked (this can take several minutes)"
	(cd -- "$SCRIPT_DIR" && cargo build --release --locked) || die 1 "the build failed; nothing was installed"
	BUILT="$target_dir/release/$EXE"
	[[ -f "$BUILT" ]] || die 1 "the build did not produce $BUILT"
}

# --- installation --------------------------------------------------------
install_binary() { # install_binary SOURCE METHOD
	local src=$1 method=$2 version new_hash old_hash=""
	version=$("$src" --version 2>/dev/null | awk '{print $2}') || true
	[[ -n "$version" ]] || die $E_VERIFY "the executable does not report a version; not installed"
	if (( DRY_RUN )); then
		say "[dry-run] would install $EXE $version to $DEST"
		return 0
	fi
	# Directories this installer creates are recorded, so uninstall.sh can
	# remove them again (only when empty); earlier records are carried over.
	local created_dirs d
	created_dirs=$(manifest_value created_dirs 2>/dev/null || true)
	for d in "$PREFIX" "${PREFIX%/}/bin" "${PREFIX%/}/share"; do
		if [[ ! -e "$d" ]]; then created_dirs="${created_dirs:+$created_dirs:}$d"; fi
	done
	mkdir -p -- "$BIN_DIR" "$MANIFEST_DIR"
	[[ -w "$BIN_DIR" ]] || die $E_DEST "$BIN_DIR is not writable"
	# Stage next to the destination, then rename (atomic on one file system).
	STAGED_BIN=$(mktemp "$BIN_DIR/.$EXE.install.XXXXXX")
	cp -- "$src" "$STAGED_BIN"
	chmod 0755 -- "$STAGED_BIN"
	new_hash=$(sha256_of "$STAGED_BIN")
	if [[ -f "$DEST" && ! -L "$DEST" ]]; then old_hash=$(sha256_of "$DEST"); fi
	# The manifest is written first and also records the previous hash: an
	# interruption between the two renames leaves a state uninstall.sh and a
	# new install.sh still recognize.
	STAGED_MANIFEST=$(mktemp "$MANIFEST_DIR/.manifest.XXXXXX")
	{
		printf '# TUI MC Launcher installation record (written by install.sh, read by uninstall.sh)\n'
		printf 'format=1\n'
		printf 'version=%s\n' "$version"
		printf 'method=%s\n' "$method"
		printf 'installed=%s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
		printf 'path=%s\n' "$DEST"
		printf 'sha256=%s\n' "$new_hash"
		printf 'previous_sha256=%s\n' "$old_hash"
		printf 'created_dirs=%s\n' "$created_dirs"
	} >"$STAGED_MANIFEST"
	mv -f -- "$STAGED_MANIFEST" "$MANIFEST"
	STAGED_MANIFEST=""
	if [[ -L "$DEST" ]]; then rm -f -- "$DEST"; fi
	mv -f -- "$STAGED_BIN" "$DEST"
	STAGED_BIN=""
	say "Installed $EXE $version to $DEST ($method)."
}

path_advice() {
	local in_path=0 d
	IFS=: read -r -a _path <<<"${PATH:-}"
	for d in "${_path[@]}"; do [[ "${d%/}" == "${BIN_DIR%/}" ]] && in_path=1; done
	if (( in_path )); then
		local found; found=$(command -v "$EXE" 2>/dev/null || true)
		if [[ -n "$found" && "$found" != "$DEST" ]]; then
			warn "another $EXE comes first in your PATH: $found (it runs instead of $DEST)"
		fi
		say "Run it with: $EXE"
		return 0
	fi
	say ""
	say "$BIN_DIR is not in your PATH, so the command \`$EXE\` will not be found yet."
	say "Run it now with: $DEST"
	say "To add it to your PATH (this installer does not edit your shell files):"
	say "  bash: echo 'export PATH=\"$BIN_DIR:\$PATH\"' >> ~/.bashrc"
	say "  zsh:  echo 'export PATH=\"$BIN_DIR:\$PATH\"' >> ~/.zshrc"
	say "  fish: fish_add_path \"$BIN_DIR\""
	say "then open a new terminal."
}

# --- main ----------------------------------------------------------------
WORK=$(mktemp -d "${TMPDIR:-/tmp}/tui-mc-install.XXXXXX")
say "TUI MC Launcher installer — $DISTRO_NAME, $ARCH, glibc ${GLIBC:-not detected}"
(( DRY_RUN )) && say "Dry run: nothing will be changed."
check_destination

SOURCE_EXE="" METHOD=""
case $MODE in
	archive)
		release_compatible || die $E_PLATFORM "this release archive cannot run here"
		verify_archive "$ARCHIVE" "$CHECKSUMS"
		unpack "$ARCHIVE" "$VERIFIED_VERSION"
		SOURCE_EXE=$UNPACKED_EXE
		METHOD="archive:$(basename -- "$ARCHIVE")"
		;;
	release|auto)
		tag=$RELEASE_TAG
		if [[ $MODE == auto ]]; then
			if release_compatible; then
				need_downloader
				status=0
				tag=$(find_release) || status=$?
				if (( status == 2 )); then
					say "Could not reach GitHub to look for a release (network or rate limit)."
					tag=""
				elif [[ -z "$tag" ]]; then
					say "No published release with a Linux x86_64 binary was found."
				fi
			fi
		else
			release_compatible || die $E_PLATFORM "the release binaries cannot run on this system; use --from-source"
			need_downloader
		fi
		if [[ -n "$tag" ]]; then
			version=${tag#v}
			asset="${ARCHIVE_PREFIX}-${version}-x86_64-linux.tar.gz"
			base="https://github.com/$REPO_SLUG/releases/download/$tag"
			say "Downloading release $tag ..."
			fetch "$base/$asset" "$WORK/$asset" && fetch "$base/SHA256SUMS" "$WORK/SHA256SUMS" ||
				die $E_NO_RELEASE "release $tag (with $asset and SHA256SUMS) was not found or could not be downloaded"
			verify_archive "$WORK/$asset" "$WORK/SHA256SUMS"
			unpack "$WORK/$asset" "$VERIFIED_VERSION"
			SOURCE_EXE=$UNPACKED_EXE
			METHOD="release:$tag"
		elif [[ $MODE == auto ]]; then
			say "The source-build fallback compiles this checkout with \`cargo build --release --locked\`."
			if (( ! ASSUME_YES )); then
				if [[ -t 0 ]]; then
					read -r -p "Build from source now? [y/N] " answer || answer=""
					[[ "$answer" == [yY]* ]] || die $E_NO_RELEASE "nothing installed (run again with --from-source or --yes to build from source)"
				else
					die $E_NO_RELEASE "no compatible release; run again with --from-source (or --yes) to build from source"
				fi
			fi
			MODE=source
		fi
		;;
esac
if [[ $MODE == source ]]; then
	build_from_source
	SOURCE_EXE=$BUILT
	METHOD="source"
fi
if (( DRY_RUN )) && [[ $MODE == source ]]; then
	say "[dry-run] would install $SOURCE_EXE to $DEST"
else
	install_binary "$SOURCE_EXE" "$METHOD"
fi
path_advice
say ""
say "Your launcher data is not touched by installing or uninstalling. Remove the program with: bash uninstall.sh${PREFIX:+ --prefix \"$PREFIX\"}"
say "Reminder: this technical pre-alpha cannot sign in or play, and does not download Minecraft's game files."
