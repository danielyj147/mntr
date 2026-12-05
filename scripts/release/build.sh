#!/bin/zsh
set -eu
cd "${0:A:h}/../.."
out=$PWD/target/package
rm -rf $out
mkdir -p $out/mntr
for target in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --release --locked -p mntr-control --target $target
done
for binary in mntr mntr-daemon; do
  lipo -create -output $out/mntr/$binary target/aarch64-apple-darwin/release/$binary target/x86_64-apple-darwin/release/$binary
  codesign --force --sign - --identifier $( [ $binary = mntr ] && echo com.local.mntr.cli || echo com.local.mntr.daemon ) $out/mntr/$binary
done
cp install.sh README.md LICENSE $out/mntr/
cp install.sh $out/install.sh
tar -C $out -czf $out/mntr-macos.tar.gz mntr
(cd $out && shasum -a 256 mntr-macos.tar.gz > mntr-macos.tar.gz.sha256)
print "built $(lipo -archs $out/mntr/mntr-daemon) package: $out/mntr-macos.tar.gz ($(du -h $out/mntr-macos.tar.gz | cut -f1))"
