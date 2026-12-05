#!/bin/zsh
set -u
cd "${0:A:h}/../.."
volume=${1:?usage: nfs-bench.sh <mounted volume>}
T=$volume/.ntfs_bridge_rw_test
S=$PWD/target/scratch/bench
mkdir -p $S $T
[ -f $S/1g.bin ] || head -c $((1 << 30)) /dev/urandom > $S/1g.bin
now() { perl -MTime::HiRes=time -e 'printf "%.3f", time'; }
rate() { python3 -c "import sys; mib, s = float(sys.argv[1]), float(sys.argv[2]); print(f'{mib/s:.0f} MiB/s ({s:.1f} s)')" $1 $2; }
print "volume: $volume"
nfsstat -m 2>/dev/null | grep -A3 "on $volume" | grep -oE "(rsize|wsize|readahead|dsize)=[0-9]+" | tr '\n' ' '; print
t=$(now); cp $S/1g.bin $T/1g.bin 2>/dev/null; sync; e=$(now); print "write 1 GiB:        $(rate 1024 $(echo "$e - $t" | bc))"
sudo -n purge 2>/dev/null
t=$(now); cat $T/1g.bin > /dev/null; e=$(now); print "read 1 GiB (cold):  $(rate 1024 $(echo "$e - $t" | bc))"
mkdir -p $T/small
t=$(now); for i in $(seq -w 1 1000); do head -c 4096 $S/1g.bin > $T/small/f$i; done; e=$(now)
print "1000 x 4 KiB files: $(python3 -c "print(f'{1000/($e - $t):.0f} files/s ({$e - $t:.1f} s)')")"
mkdir -p $T/wide
python3 -I -c "import os,sys; [open(os.path.join(sys.argv[1], f'entry-{i:05}.txt'), 'w').close() for i in range(5000)]" $T/wide
sudo -n purge 2>/dev/null
t=$(now); /bin/ls -l $T/wide > /dev/null; e=$(now); print "ls -l of 5000 (cold): $(python3 -c "print(f'{$e - $t:.2f} s')")"
t=$(now); rm -rf $T/small $T/wide $T/1g.bin; e=$(now); print "rm -rf 6001 entries: $(python3 -c "print(f'{$e - $t:.1f} s')")"
rmdir $T 2>/dev/null
