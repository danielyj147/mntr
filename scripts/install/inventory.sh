#!/bin/zsh
for item in /Library/LaunchDaemons/com.local.mntr.plist /usr/local/libexec/mntr /usr/local/bin/mntr /var/run/mntr /var/log/mntr.log /var/log/mntr-daemon.err; do
  if [ -e $item ] || [ -L $item ]; then print "present  $item"; else print "absent   $item"; fi
done
if sudo -n launchctl print system/com.local.mntr >/dev/null 2>&1; then print "present  launchd job com.local.mntr"; else print "absent   launchd job com.local.mntr"; fi
print "processes  $(pgrep -x mntr-daemon | wc -l | tr -d ' ') mntr-daemon"
print "nfs mounts $(mount | grep -c '^127.0.0.1:/mntr-')"
mount | grep -E "\((ntfs|nfs)" | sed -E 's|^([^ ]+) on /Volumes/[^(]+\(([a-z]+)[^)]*\).*|\2 \1|; s|/dev/disk[0-9]+s[0-9]+|<device>|; s|/mntr-[^ ]*|/mntr-<id>|' | sort | uniq -c | sed 's/^ */mounted  /'
mount | grep -E "\(ntfs" | grep -q read-only && print "macOS ntfs mounts are read-only"
