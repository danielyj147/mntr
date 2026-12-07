# mntr

[![CI](https://github.com/danielyj147/mntr/actions/workflows/ci.yml/badge.svg)](https://github.com/danielyj147/mntr/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/danielyj147/mntr)](https://github.com/danielyj147/mntr/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

Plug in an NTFS drive and it appears in Finder, writable. No kernel extensions, no macFUSE, no paid
drivers, and System Integrity Protection stays on.

![A drive is plugged in, mntr mounts it read-write, files are copied, edited, moved to the drive's trash, and the drive is ejected](docs/demo.gif)

<sub>Recorded with a test instance of mntr-daemon serving an NTFS disk image in place of a USB drive.
Re-record it with `scripts/demo/record.sh`.</sub>

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/danielyj147/mntr/main/install.sh | sh
```

The installer asks for your password once, then for one permission (Full Disk Access, below). After
that there is nothing to run: every NTFS drive you plug in is mounted read-write at `/Volumes/<name>`,
including drives that were already plugged in.

To install without piping a script into your shell, download `mntr-macos.tar.gz` from the
[latest release](https://github.com/danielyj147/mntr/releases/latest), then run
`tar -xzf mntr-macos.tar.gz && sh mntr/install.sh`.

**Requirements.** A Mac. mntr is developed and tested on macOS 27 on Apple silicon; the release also
contains an Intel build, which has only run under Rosetta so far.

> **Status: early.** mntr is used daily on one 4 TB USB drive and is exercised by crash tests on
> disk images. Not yet proven: Windows `chkdsk` on drives mntr has written, macOS versions other
> than 27, Intel Macs, and the first-run permission flow on a Mac without a developer certificate.
> Keep a backup of anything you cannot lose.

## The one permission: Full Disk Access

macOS only lets a background service open drives after you allow it. At the end of the install,
System Settings opens at **Privacy & Security > Full Disk Access** and Finder shows `mntr-daemon`.
Drag it into the list and make sure its switch is on. The installer waits and finishes as soon as
the permission is active, then takes over the drives that are plugged in.

Until then drives stay read-only, a notification says why, and `mntr status` shows how to fix it.
`mntr access --wait` repeats the guidance later.

## How it works

macOS can read NTFS but not write it. mntr adds a small background service, `mntr-daemon`, that:

1. tells macOS not to mount NTFS drives itself (a Disk Arbitration approval callback),
2. opens the drive with its own NTFS engine, written from scratch in Rust,
3. serves the drive to macOS over a private NFS connection on `127.0.0.1` (port and access token are
   random; nothing is reachable from other machines), and mounts it at `/Volumes/<name>`.

Finder, `cp`, `rsync` and other apps see an ordinary volume. Nothing is loaded into the kernel, and
`sudo mntr uninstall` hands every drive back to macOS.

## Everyday use

| Command | What it does |
|---|---|
| `mntr status` | Drives mntr knows about and their state (read-write, read-only and why) |
| `mntr eject <name>` | Unmount and eject a drive (Finder's eject button works too) |
| `mntr mount [diskXsY]` | Take over drives that macOS mounted read-only |
| `mntr trash <paths>` | Move files to the drive's own trash (see below) |
| `mntr trash --list`, `--restore <name>`, `--empty` | Manage that trash |
| `mntr dot-clean [--recursive] <folder>` | Fold leftover `._` files into the files they belong to |
| `mntr logs [-f] [lines]` | What mntr did and why |
| `mntr access [--wait]` | Whether Full Disk Access is active (and wait for it) |
| `mntr writes` | Whether closing a file waits for the disk (see [Safety](#safety)) |
| `sudo mntr writes strict` | Make every close and `fsync` wait for the disk; `standard` returns to the default |
| `mntr version` | The installed version |
| `sudo mntr uninstall` | Remove mntr completely |

## When a drive stays read-only

mntr refuses to write when writing could damage the drive, and says why in a notification and in
`mntr status`:

- **Windows is hibernated or used Fast Startup.** Windows keeps the drive's state in memory and
  expects nothing to change. Shut Windows down fully (hold Shift while choosing Shut Down) or turn
  off Fast Startup.
- **The NTFS journal holds unfinished changes.** Connect the drive to Windows and eject it cleanly.
- **mntr-daemon has no Full Disk Access yet.** See above.

## Differences from a Mac drive

- **Trash.** macOS treats these volumes like network volumes and offers only "Delete Immediately".
  `mntr trash` moves files into the drive's own `.Trashes` folder instead; a ready-made
  [Yazi](https://yazi-rs.github.io) plugin is in `scripts/yazi`.
- **Extended attributes** (tags, colours, quarantine, resource forks) are stored as NTFS named
  streams, invisible to Windows Explorer. macOS reads them over NFS through `._name` files that mntr
  answers for but never lists, so `ls -a`, `git status` and copies show only your own files, and
  nothing extra is written to the drive. When a file's NTFS record has no room left, its attributes
  go into a real `._name` file instead.
- **Old `._` files** written by other tools are read correctly; `mntr dot-clean` folds them into
  named streams and deletes them, after checking that every value reads back identically.
- **Permissions.** NTFS has no Unix permissions. Files show as `rw-r--r--` (`r--r--r--` when Windows
  marks them read-only) and folders as `rwxr-xr-x`. `chmod` succeeds but changes nothing, so
  `rsync -a` re-applies permissions on every run, although it copies no file data again.
- **Not supported yet:** writing into NTFS-compressed or sparse files (they stay readable), files
  encrypted with Windows EFS (neither readable nor writable), symbolic links, creating hard links,
  and renaming or deleting one name of a file that has several hard links. These operations fail
  with an error.
- **Other limits.** Dates before 1970 are stored wrongly (a file dated 1969 shows 2105), because
  NFS version 3 has no negative times. Names that Windows reserves, such as `CON` or `NUL`, can be
  created but Windows cannot open them. Resource forks of many megabytes are slow to write, because
  macOS rewrites the whole `._` file for every 128 KiB: 32 MiB takes about 18 s.

## Speed

Measured with v0.2.0 on one 4 TB USB 3 hard drive with the default write mode, apart from the folder
figure, which was measured with v0.1.0.

- **Large files** write at about 100 MB/s and read at about 130 MB/s, the speed of the drive itself.
- **Small files:** 1,000 files of 4 KiB are written in 8 to 12 s, and a 2,000-file folder tree of
  369 MiB in 25 to 26 s.
- **Folders** list quickly right after plugging in, because mntr reads the drive's folder structure
  in the background: the eight largest folders of that drive list in 2.4 s from cold, against 22 s
  without that background reading.
- **Very large folders** list more slowly since v0.2.1, which stopped macOS from fetching attributes
  together with folder listings so that tags always show. On a disk image, a plain `ls` of a
  20,000-file folder takes about 4.5 s instead of 1 s, while `ls -l` and `find` take as long as
  before. This has not been measured on the hard drive yet.

## Safety

- Closing a file does not wait for the disk, as with APFS. mntr writes changes to the disk within about
  a second, a few seconds while a hard drive is busy. For comparison, a new file on APFS reached the
  disk 5 to 27 s after it was closed (measured on macOS 27.3 with a disk image, from the timing of
  APFS's metadata writes). Ejecting, sleep and shutdown write everything first.
- Unplugging the drive without ejecting, or a power cut, loses only changes from those last seconds,
  and the volume stays consistent.
- `fsync` does not wait for the disk either, unlike on APFS, because mntr cannot tell it apart from
  closing a file. `sudo mntr writes strict` makes every close and `fsync` wait until the data is on
  the disk, which databases and similar apps rely on. It costs a flush of the drive per file: on the
  drive above, 1,000 small files took 150 to 500 s instead of about 10 s. `sudo mntr writes standard`
  returns to the default.
- The engine never trusts its own success: an integrity checker covers the structures it writes,
  and a test harness replays every possible crash point of each operation (including torn writes)
  against it.
- A drive that was unplugged without ejecting is checked on the next mount, and what mntr left
  half-done is repaired from its own records before anything else is written.

## Troubleshooting

- `mntr status` shows each drive's state and, if it is read-only, the reason.
- `mntr logs -f` follows what mntr does; `/var/log/mntr-daemon.err` holds crash output.
- A drive that macOS mounted while mntr was not running stays read-only until you run `mntr mount`.
- When you report a problem, include the output of `mntr status` and `mntr logs 200`. Logs contain
  drive names and the folders mntr worked on, so remove anything private first.

## Updating and uninstalling

Run the install command again to update. macOS ties Full Disk Access to the exact program, so after
an update the installer may ask you to remove `mntr-daemon` from the list with **-** and add it
again.

```sh
sudo mntr uninstall
```

This stops the service, removes every installed file and hands attached drives back to macOS
(read-only, as before). macOS keeps `mntr-daemon` in the Full Disk Access list; remove it there with
**-**.

## Building from source

```sh
git clone https://github.com/danielyj147/mntr && cd mntr
./install.sh
```

This needs Rust (https://rustup.rs). The workspace has no dependencies outside the Rust standard
library.

| Crate | Contents |
|---|---|
| `crates/ntfs` | On-disk format, engine, integrity checker, repair, cache and warm-up |
| `crates/fs` | File-system operations on top of the engine |
| `crates/nfs` | The NFSv3 server, `._` entries and `dot-clean` |
| `crates/control` | `mntr` and `mntr-daemon` |
| `crates/census`, `crates/testkit` | Inspection and test tools |
| `crates/ffi`, `fskit` | An FSKit module, not used yet |

`cargo test --workspace` runs the unit tests. The engine and end-to-end suites run on NTFS disk
images: `scripts/fixtures/build.sh` creates them (it needs `mkntfs` and `ntfscp` from ntfs-3g), then:

| Suite | Covers |
|---|---|
| `scripts/engine/suite.sh` | Crash-point replay of every engine operation |
| `scripts/nfs/rw-image.sh` | The NFS server against the macOS client |
| `scripts/daemon/nfs-e2e.sh` | Takeover, eject, sleep, crash recovery, as root |
| `scripts/daemon/xattrs-after-listing.sh` | Extended attributes, `._` entries, trash |
| `scripts/daemon/dot-clean-e2e.sh` | `mntr dot-clean` |
| `scripts/daemon/no-access.sh` | Behaviour without Full Disk Access |
| `scripts/daemon/crash-mid-copy.sh` | Killing mntr-daemon mid-copy leaves a clean volume |
| `scripts/daemon/fast-exits.sh` | Eject, sleep and shutdown save writes made moments before |
| `scripts/daemon/writes-switch.sh` | `mntr writes standard` and `strict` |
| `scripts/daemon/disk-error.sh` | A failed write to the disk is logged and stops later writes |
| `scripts/edge/fsx.sh` | Random file operations checked against the same operations on APFS, with remounts |
| `scripts/edge/compare.sh` | 69 edge cases run on mntr and on APFS side by side |
| `scripts/edge/tools.sh` | git, cp, ditto, Foundation's `FileManager`, rsync, tar, zip, SQLite and a Python venv |
| `scripts/edge/unplug.sh` | Unplugging the drive during a copy |
| `scripts/edge/limits.sh` | A full drive, files over 4 GiB and a 20,000-file folder |
| `scripts/edge/other-drives.sh` | exFAT, FAT, APFS and HFS+ drives are left to macOS |
| `scripts/edge/upgrade-resume.sh` | Updating while a drive mounted by the previous version is in use (set `OLD_BIN`) |
| `mntr-testkit fuzz-read <image> <seed> <rounds>` | Images with corrupted metadata are refused or read, without a crash or hang |

`scripts/bench` holds the benchmarks behind the Speed and Safety figures: `versus-apfs.sh` compares
mntr with APFS on disk images, `apfs-write-lag.sh` measures when APFS writes a closed file, and
`device-durability.sh` measures speed and write delay on a real drive while mntr is not using it.

These reinstall or restart the installed mntr, so run them only on a Mac where mntr is installed:
`scripts/install/beside-other-daemons.sh`, `scripts/install/leftover-mount.sh`,
`scripts/install/kickstart.sh`, and `scripts/install/inventory.sh` (lists what an install left on
disk). `scripts/drive` holds read-mostly checks and benchmarks for a real drive.

## Contributing

Run `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and the tests before
sending a change. Each feature lives in its own folder, and code is written to be read without
comments.

## License

MIT
