#!/bin/zsh
set -eu
cd "${0:A:h}/../.."
export CARGO_TARGET_DIR=$PWD/target/dev
exec ./install.sh "$@"
