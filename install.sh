#!/bin/sh
# Installs or updates Cuelock on macOS and Linux.
#   curl -fsSL https://raw.githubusercontent.com/stalingino/cuelock/main/install.sh | sh
set -eu

base=https://github.com/stalingino/cuelock/releases/latest/download
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
say() { printf '%s\n' "$*"; }
die() { say "$*" >&2; exit 1; }

fetch() {
  say "Downloading $1"
  curl -fL --progress-bar -o "$tmp/$1" "$base/$1" || die "Download failed."
  curl -fsSL -o "$tmp/SHA256SUMS" "$base/SHA256SUMS" || die "Download failed."
  want=$(awk -v f="$1" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
  if command -v sha256sum >/dev/null; then got=$(sha256sum "$tmp/$1"); else got=$(shasum -a 256 "$tmp/$1"); fi
  [ -n "$want" ] && [ "${got%% *}" = "$want" ] || die "The download is damaged. Please try again."
}

case "$(uname -s)" in
  Darwin)
    ver=$(sw_vers -productVersion)
    major=${ver%%.*}; rest=${ver#*.}; minor=${rest%%.*}
    if [ "$major" -lt 14 ] || { [ "$major" -eq 14 ] && [ "$minor" -lt 6 ]; }; then
      die "Cuelock needs macOS 14.6 or later. This Mac has $ver."
    fi
    # Under Rosetta uname reports x86_64, so ask the hardware.
    if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || echo 0)" = 1 ]; then arch=arm64; else arch=x64; fi
    fetch "Cuelock-macos-$arch.tar.gz"
    dest=/Applications
    [ -w "$dest" ] || { dest="$HOME/Applications"; mkdir -p "$dest"; }
    tar -xzf "$tmp/Cuelock-macos-$arch.tar.gz" -C "$tmp"
    osascript -e 'if application id "io.github.stalingino.cuelock" is running then tell application id "io.github.stalingino.cuelock" to quit' >/dev/null 2>&1 || true
    rm -rf "$dest/Cuelock.app"
    mv "$tmp/Cuelock.app" "$dest/"
    say "Installed in $dest. Opening Cuelock; it lives in the menu bar."
    open "$dest/Cuelock.app"
    ;;
  Linux)
    [ "$(uname -m)" = x86_64 ] || die "There is only a 64-bit Intel/AMD Linux build so far."
    fetch Cuelock-linux-x64.AppImage
    bin="$HOME/.local/bin"; apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
    mkdir -p "$bin" "$apps"
    chmod +x "$tmp/Cuelock-linux-x64.AppImage"
    mv -f "$tmp/Cuelock-linux-x64.AppImage" "$bin/Cuelock.AppImage"
    cat > "$apps/cuelock.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Cuelock
Comment=Subtitles that follow whatever is playing
Exec=env APPIMAGE_EXTRACT_AND_RUN=1 "$bin/Cuelock.AppImage"
Categories=AudioVideo;Video;
EOF
    say "Installed. Open Cuelock from your applications menu."
    ;;
  *) die "Use install.ps1 on Windows." ;;
esac
