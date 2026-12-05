#!/bin/sh
set -eu

REPOSITORY="${MNTR_REPOSITORY:-danielyj147/mntr}"
RELEASE_URL="${MNTR_RELEASE_URL:-https://github.com/$REPOSITORY/releases/latest/download/mntr-macos.tar.gz}"

fail() { printf 'mntr install: %s\n' "$*" >&2; exit 1; }

[ "$(uname -s)" = Darwin ] || fail "mntr runs on macOS only"

identifier() {
  if [ "$1" = mntr ]; then echo com.local.mntr.cli; else echo com.local.mntr.daemon; fi
}

signing_identity() {
  if [ -n "${MNTR_SIGN_IDENTITY:-}" ]; then
    printf '%s' "$MNTR_SIGN_IDENTITY"
    return
  fi
  security find-identity -v -p codesigning 2>/dev/null | awk '/"Apple Development|"Developer ID Application/ {print $2; exit}'
}

prepare() {
  identity=$(signing_identity)
  for binary in mntr mntr-daemon; do
    xattr -d com.apple.quarantine "$1/$binary" 2>/dev/null || true
    codesign --force --sign "${identity:--}" --identifier "$(identifier "$binary")" "$1/$binary" 2>/dev/null || fail "could not sign $binary"
  done
}

download() {
  workdir=$(mktemp -d)
  trap 'rm -rf "$workdir"' EXIT
  printf 'Downloading %s\n' "$RELEASE_URL"
  curl -fsSL "$RELEASE_URL" -o "$workdir/mntr-macos.tar.gz" || fail "download failed"
  curl -fsSL "$RELEASE_URL.sha256" -o "$workdir/mntr-macos.tar.gz.sha256" || fail "checksum download failed"
  expected=$(awk '{print $1}' "$workdir/mntr-macos.tar.gz.sha256")
  actual=$(shasum -a 256 "$workdir/mntr-macos.tar.gz" | awk '{print $1}')
  [ "$expected" = "$actual" ] || fail "checksum mismatch: the download is damaged or was altered"
  tar -xzf "$workdir/mntr-macos.tar.gz" -C "$workdir"
  bundle="$workdir/mntr"
}

build() {
  command -v cargo >/dev/null 2>&1 || fail "building from source needs Rust (https://rustup.rs); to install a release instead: curl -fsSL https://raw.githubusercontent.com/$REPOSITORY/main/install.sh | sh"
  (cd "$1" && cargo build --release --locked -p mntr-control)
  bundle="${CARGO_TARGET_DIR:-$1/target}/release"
}

here=""
if [ -f "$0" ]; then
  here=$(cd "$(dirname "$0")" && pwd)
fi

if [ -n "$here" ] && [ -f "$here/mntr" ] && [ -f "$here/mntr-daemon" ]; then
  bundle=$here
elif [ -n "$here" ] && [ -f "$here/Cargo.toml" ]; then
  build "$here"
else
  download
fi

prepare "$bundle"

if [ -n "${MNTR_NO_WAIT:-}" ]; then
  sudo "$bundle/mntr" install --no-wait
else
  sudo "$bundle/mntr" install
fi
