#!/bin/sh
# domino-mcp installer for Linux x64.
#
#   curl -fsSL https://nexelofficial.github.io/domino-mcp/install.sh | sh
#
# With options:
#
#   curl -fsSL https://nexelofficial.github.io/domino-mcp/install.sh | sh -s -- --version v0.2.1 --add-to-claude
#
# Downloads a release from GitHub, verifies its SHA-256 checksum, installs domino-mcp and runs
# `domino-mcp doctor`. It installs no HCL component: domino-mcp uses the Domino server
# installation already on this machine.
set -eu

REPO='NexelOfficial/domino-mcp'
SITE='https://nexelofficial.github.io/domino-mcp'

usage() {
    cat <<'USAGE'
Options:
  --version <tag>      Install this release instead of the latest.
  --install-dir <dir>  Install directory (default: /usr/local/bin for root, ~/.local/bin otherwise).
  --no-path            Do not add the install directory to PATH in ~/.profile.
  --add-to-claude      Register the server with Claude Code (claude mcp add domino).
  --skip-doctor        Do not run domino-mcp doctor afterwards.
  --archive <file>     Install from a release .tar.gz already on this machine (offline).
  --help               Show this text.
USAGE
}

say() { printf '%s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
fail() { printf 'error: %s\n' "$*" >&2; exit 1; }

# Prints a URL's content, or saves it to the file given as second argument.
fetch() {
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL -A domino-mcp-installer -o "${2:--}" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -U domino-mcp-installer -O "${2:--}" "$1"
    else
        fail 'curl or wget is needed.'
    fi
}

# The whole script is read before main runs, so an interrupted download executes nothing.
main() {
    version=latest archive='' dir='' add_path=1 claude='' doctor=1
    while [ $# -gt 0 ]; do
        case "$1" in
            --version | --install-dir | --archive)
                [ $# -ge 2 ] || fail "$1 needs a value."
                case "$1" in
                    --version) version=$2 ;;
                    --install-dir) dir=$2 ;;
                    --archive) archive=$2 ;;
                esac
                shift ;;
            --no-path) add_path='' ;;
            --add-to-claude) claude=1 ;;
            --skip-doctor) doctor='' ;;
            --help | -h) usage; return 0 ;;
            *) usage >&2; fail "unknown option $1" ;;
        esac
        shift
    done

    [ "$(uname -s)" = Linux ] || fail "this installer is for Linux; for Windows see $SITE/installation/"
    case "$(uname -m)" in
        x86_64 | amd64) ;;
        *) fail "domino-mcp needs a 64-bit x86 machine, as Domino for Linux does; this one is $(uname -m)." ;;
    esac
    if [ -z "$dir" ]; then
        if [ "$(id -u)" = 0 ]; then dir=/usr/local/bin; else dir="$HOME/.local/bin"; fi
    fi

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM

    if [ -n "$archive" ]; then
        [ -f "$archive" ] || fail "$archive does not exist."
        source=$archive
    else
        if [ "$version" = latest ]; then api=releases/latest; else api="releases/tags/$version"; fi
        say "Looking up release $version of $REPO ..."
        fetch "https://api.github.com/repos/$REPO/$api" "$tmp/release.json" ||
            fail "cannot find release '$version'. See https://github.com/$REPO/releases"
        # One JSON field per line; the asset names are ours and contain no quotes.
        url=$(tr ',{}' '\n\n\n' <"$tmp/release.json" |
            sed -n 's/.*"browser_download_url": *"\([^"]*linux-x64\.tar\.gz\)".*/\1/p' | head -n 1)
        [ -n "$url" ] || fail "release '$version' has no linux-x64.tar.gz. See https://github.com/$REPO/releases"
        source="$tmp/$(basename "$url")"
        say "Downloading $(basename "$url") ..."
        fetch "$url" "$source" || fail "cannot download $url"
        fetch "$url.sha256" "$source.sha256" || fail "cannot download the checksum $url.sha256"
        expected=$(cut -d ' ' -f 1 <"$source.sha256")
        actual=$(sha256sum "$source" | cut -d ' ' -f 1)
        [ "$expected" = "$actual" ] || fail "checksum mismatch: expected $expected, got $actual."
        say 'Checksum verified.'
    fi

    mkdir "$tmp/files"
    tar -xzf "$source" -C "$tmp/files" || fail "cannot unpack $source"
    binary=$(find "$tmp/files" -type f -name domino-mcp | head -n 1)
    [ -n "$binary" ] || fail 'the archive does not contain domino-mcp.'

    mkdir -p "$dir" || fail "cannot create $dir"
    # Written next to the target and renamed, so that a running server keeps its own copy.
    target="$dir/domino-mcp"
    { cp "$binary" "$target.new" && chmod 755 "$target.new" && mv -f "$target.new" "$target"; } ||
        fail "cannot write to $dir"
    say "Installed $("$target" version | head -n 1) to $target"

    case ":$PATH:" in
        *":$dir:"*) ;;
        *)
            if [ -n "$add_path" ]; then
                line="export PATH=\"$dir:\$PATH\""
                if ! grep -qsF "$line" "$HOME/.profile"; then
                    printf '\n# domino-mcp\n%s\n' "$line" >>"$HOME/.profile"
                fi
                say "Added $dir to PATH in ~/.profile (new logins pick it up)."
            else
                say "$dir is not on PATH."
            fi ;;
    esac

    if [ -n "$claude" ]; then
        if command -v claude >/dev/null 2>&1; then
            claude mcp add domino --scope user -- "$target" serve || warn 'claude mcp add failed; see the message above.'
        else
            warn "Claude Code (claude) is not on PATH. Register later with: claude mcp add domino --scope user -- $target serve"
        fi
    fi

    if [ -n "$doctor" ]; then
        say ''
        say 'Running domino-mcp doctor ...'
        "$target" doctor </dev/null || warn "doctor found a problem with the Domino setup (see above). See $SITE/installation/#linux"
    fi

    say ''
    say 'Next steps:'
    say "  claude mcp add domino --scope user -- $target serve   # use it from Claude Code"
    say "  Documentation: $SITE/"
}

main "$@"
