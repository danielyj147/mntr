#!/bin/zsh
set -eu
cd "${0:A:h}/../.."
export DEMO=$PWD/target/demo BIN=$PWD/target/dev/release
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_LOG=$DEMO/mntr.log MNTR_STATE_DIR=$DEMO/state MNTR_SETTINGS_DIR=$DEMO/settings MNTR_DESKTOP=0 MNTR_ACCESS_FILE=$DEMO/access)
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null || true
sudo -n rm -rf $DEMO
mkdir -p $DEMO/files/Holiday
print granted > $DEMO/access
mkfile -n 2g $DEMO/Shared.img
mkntfs -F -f -q -L Shared -c 4096 -s 512 -p 0 -H 0 -S 0 $DEMO/Shared.img
for n in {1..24}; do
  magick -seed $n -size 1200x800 plasma: -quality 82 $DEMO/files/Holiday/IMG_$(printf %04d $n).jpg
done
sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 &
until [ -S $DEMO/state/control.sock ]; do perl -e 'select(undef,undef,undef,0.2)'; done
asciinema rec --headless --quiet --overwrite --window-size 92x24 --idle-time-limit 2 --command "zsh -f scripts/demo/session.sh" $DEMO/demo.cast
sudo -n pkill -TERM -f "^$BIN/mntr-daemon" || true
agg --theme github-dark --font-size 18 --idle-time-limit 2 --last-frame-duration 5 $DEMO/demo.cast docs/demo.gif
$BIN/mntr-census $DEMO/Shared.img check | grep -E "^(check verdict|dirty flag)"
print "docs/demo.gif: $(du -h docs/demo.gif | cut -f1)"
