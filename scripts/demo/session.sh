#!/bin/zsh
set -u
mntr() { env MNTR_IMAGES_ONLY=1 MNTR_LOG=$DEMO/mntr.log MNTR_STATE_DIR=$DEMO/state MNTR_SETTINGS_DIR=$DEMO/settings $BIN/mntr "$@"; }
pause() { perl -e "select(undef,undef,undef,$1)"; }
note() { print -P "%F{8}# $1%f"; pause 0.8; }
typed() {
  print -nP "%F{green}%B\$%b%f "
  for (( i = 1; i <= ${#1}; i++ )); do print -n -- "${1[i]}"; pause 0.035; done
  print; pause 0.3
  eval "$1"
  pause 1.6
}
cd $DEMO/files
note "Plug in an NTFS drive. mntr takes it over and mounts it read-write."
device=$(diskutil image attach --noMount $DEMO/Shared.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
diskutil mount ${device#/dev/} >/dev/null 2>&1
until mount | grep -q " on /Volumes/Shared (nfs"; do pause 0.2; done
pause 1
typed "mntr status"
note "Finder and every other app can write to it now."
typed "cp -R Holiday /Volumes/Shared/"
typed "ls /Volumes/Shared/Holiday"
typed "echo 'Edited on a Mac' > /Volumes/Shared/notes.txt; cat /Volumes/Shared/notes.txt"
note "Deleted files go to the drive's own trash, so they can be restored."
typed "mntr trash /Volumes/Shared/notes.txt"
typed "mntr eject Shared"
pause 1
