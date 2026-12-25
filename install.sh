#!/usr/bin/env bash
# Installs Video Mic for the current user. Asks before using sudo.
#   ./install.sh            download the latest release
#   ./install.sh --build    build from this source folder (needs Rust)
#   ./install.sh --remove   uninstall
set -euo pipefail
REPO=Youssef3id/video-mic
BIN=$HOME/.local/bin; LIB=$HOME/.local/lib/video-mic; APPS=${XDG_DATA_HOME:-$HOME/.local/share}/applications
DF=https://github.com/Rikorose/DeepFilterNet/releases/download/v0.5.6/libdeep_filter_ladspa-0.5.6
say() { printf '%s\n' "$*"; }
die() { printf 'Error: %s\n' "$*" >&2; exit 1; }

main() {
  case "${1:-}" in
    --remove)
      if [ -x "$BIN/video-mic" ]; then "$BIN/video-mic" remove; fi
      rm -f "$BIN/video-mic" "$APPS/video-mic.desktop" "$LIB"/{libdeep_filter_ladspa,sc4m_1916,fast_lookahead_limiter_1913}.so
      rmdir "$LIB" 2>/dev/null || true
      say "Uninstalled."; return ;;
    ''|--build) ;;
    *) die "unknown option: $1" ;;
  esac
  [ "$(id -u)" != 0 ] || die "run this as your normal user, not root"

  case "$(uname -m)" in
    x86_64)  arch=x86_64;  sum=2ca3205c2911d389604a826a240e745597d50252b5cab81c8248252b335e2236 ;;
    aarch64) arch=aarch64; sum=7b1fe31e41a4b447e2c7a6fd46397b7cd4456d6acb5a011d4ea125cb9612041e ;;
    *) die "unsupported processor: $(uname -m)" ;;
  esac
  for c in curl pw-dump pw-cli pw-metadata pw-record wpctl systemctl; do
    command -v "$c" >/dev/null || die "'$c' not found. Video Mic needs PipeWire, WirePlumber, systemd and curl."
  done
  wp=$(wireplumber --version | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | tail -1)
  [ "$(printf '%s\n' 0.5.0 "$wp" | sort -V | head -1)" = 0.5.0 ] || die "WirePlumber $wp is too old, 0.5 or newer is needed (Debian 13, Ubuntu 24.10, Fedora 40 or later)."

  tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
  mkdir -p "$BIN" "$LIB" "$APPS"

  if [ -z "$(find_plugin sc4m_1916.so)" ] || [ -z "$(find_plugin fast_lookahead_limiter_1913.so)" ]; then
    if   command -v pacman  >/dev/null; then set -- pacman -S --needed swh-plugins
    elif command -v apt-get >/dev/null; then set -- apt-get install swh-plugins
    elif command -v dnf     >/dev/null; then set -- dnf install ladspa-swh-plugins
    elif command -v zypper  >/dev/null; then set -- zypper install ladspa-swh-plugins
    else die "install the swh-plugins LADSPA package, then run this again"; fi
    say "Video Mic needs the swh-plugins package. Running: sudo $*"
    sudo "$@"
  fi
  if [ -z "$(find_plugin libdeep_filter_ladspa.so)" ]; then
    say "Downloading the noise removal plugin (about 50 MB)"
    curl -fL --progress-bar -o "$tmp/df.so" "$DF-$arch-unknown-linux-gnu.so"
    echo "$sum  $tmp/df.so" | sha256sum -c --quiet || die "the noise plugin download is damaged"
    install -m755 "$tmp/df.so" "$LIB/libdeep_filter_ladspa.so"
  fi

  if [ "${BUILD:-}" = 1 ]; then
    cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")"
    CARGO_TARGET_DIR="$tmp/target" cargo build --release --locked
    install -m755 "$tmp/target/release/video-mic" "$BIN/video-mic"
    desktop=assets/video-mic.desktop
  else
    say "Downloading Video Mic"
    url=https://github.com/$REPO/releases/latest/download
    curl -fsSL -o "$tmp/video-mic-linux-$arch.tar.gz" "$url/video-mic-linux-$arch.tar.gz"
    curl -fsSL -o "$tmp/sum" "$url/video-mic-linux-$arch.tar.gz.sha256"
    (cd "$tmp" && sha256sum -c --quiet sum) || die "the Video Mic download is damaged"
    tar -xzf "$tmp/video-mic-linux-$arch.tar.gz" -C "$tmp"
    install -m755 "$tmp/video-mic/video-mic" "$BIN/video-mic"
    desktop=$tmp/video-mic/video-mic.desktop
  fi
  # Menus do not always have ~/.local/bin in PATH.
  sed "s#^Exec=video-mic#Exec=\"$BIN/video-mic\"#" "$desktop" > "$APPS/video-mic.desktop"

  "$BIN/video-mic" on
  say "" "Installed. Open \"Video Mic\" from your app menu."
}

find_plugin() {
  for d in "$LIB" /usr/lib/ladspa /usr/lib64/ladspa /usr/local/lib/ladspa /usr/lib/x86_64-linux-gnu/ladspa /usr/lib/aarch64-linux-gnu/ladspa; do
    if [ -e "$d/$1" ]; then echo "$d/$1"; return; fi
  done
}

if [ "${1:-}" = --build ]; then BUILD=1; fi
main "$@"
