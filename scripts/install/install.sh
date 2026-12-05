#!/bin/zsh
set -eu
cd "${0:A:h}/../.."
export PATH="/opt/homebrew/opt/rustup/bin:$PATH" CARGO_TARGET_DIR=$PWD/target/dev
exec ./install.sh "$@"
