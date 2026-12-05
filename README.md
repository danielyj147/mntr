# mntr

Plug in an NTFS drive and it appears in Finder, writable. No kernel extensions, no macFUSE, no paid
drivers, and System Integrity Protection stays on.

```sh
curl -fsSL https://raw.githubusercontent.com/OWNER/mntr/main/install.sh | sh
```

The installer asks for your password once, then for one permission (Full Disk Access, below). After
that there is nothing to run: every NTFS drive you plug in is mounted read-write at `/Volumes/<name>`.

> **Status: early.** mntr is used daily on one 4 TB USB drive and is exercised by crash tests on
> disk images. Not yet proven: Windows `chkdsk` on drives mntr has written, macOS versions other
> than 27, Intel Macs (the Intel build has only run under Rosetta), and the first-run permission
> flow on a Mac without a developer certificate. Keep a backup of anything you cannot lose.

## How it works

macOS can read NTFS but not write it. mntr adds a small background service (`mntr-daemon`) that:

1. tells macOS not to mount NTFS drives itself (a Disk Arbitration approval callback),
2. opens the drive with its own NTFS engine, written from scratch in Rust,
3. serves the drive to macOS over a private NFS connection on `127.0.0.1` (port and access token are
   random; nothing is reachable from other machines), and mounts it at `/Volumes/<name>`.

Finder, `cp`, `rsync` and other apps see an ordinary volume. Nothing is loaded into the kernel.
`sudo mntr uninstall` hands every drive back to macOS.

## The one permission: Full Disk Access

macOS only lets a background service open drives after you allow it. At the end of the install,
System Settings opens at **Privacy & Security > Full Disk Access** and Finder shows `mntr-daemon`.
Drag it into the list and make sure its switch is on. The installer waits and finishes as soon as
the permission is active; drives that macOS mounted in the meantime are taken over automatically.

Until then drives stay read-only, a notification says why, and `mntr status` shows how to fix it.

## Updating

Run the install command again. macOS ties Full Disk Access to the exact program, so after an update
the installer may ask you to remove `mntr-daemon` from the list with **-** and add it again.

## Everyday use

| Command | What it does |
|---|---|
| `mntr status` | Drives mntr knows about and their state (read-write, read-only and why) |
| `mntr eject <name>` | Unmount and eject a drive (Finder's eject button works too) |
| `mntr trash <paths>` | Move files to the drive's own trash (see below) |
| `mntr trash --list`, `--restore <name>`, `--empty` | Manage that trash |
| `mntr dot-clean [--recursive] <folder>` | Fold leftover `._` files into the files they belong to |
| `mntr logs [-f]` | What mntr did and why |
| `mntr access [--wait]` | Whether Full Disk Access is active (and wait for it) |
| `mntr version` | The installed version |
| `sudo mntr uninstall` | Remove mntr completely |

## When a drive stays read-only

mntr refuses to write when writing could damage the drive, and says why in a notification and in
`mntr status`:

- **Windows is hibernated or used Fast Startup.** Windows keeps the drive's state in memory and
  expects nothing to change. Shut Windows down fully (hold Shift while choosing Shut Down) or
  turn off Fast Startup.
- **The NTFS journal holds unfinished changes.** Connect the drive to Windows and eject it cleanly.
- **mntr-daemon has no Full Disk Access yet.** See above.

## Differences from a Mac drive

- **Trash.** macOS treats these volumes like network volumes and offers only "Delete Immediately".
  `mntr trash` moves files into the drive's own `.Trashes` folder instead; a ready-made Yazi plugin
  is in `scripts/yazi`.
- **Extended attributes** (tags, colours, quarantine, resource forks) are stored as NTFS named
  streams, invisible to Windows Explorer. `ls -a` shows a `._name` entry next to files that have
  them; that is how macOS reads attributes over NFS, and nothing extra is written to the drive. When
  a file's NTFS record has no room left, its attributes go into a real `._name` file instead.
- **Old `._` files** written by other tools are read correctly; `mntr dot-clean` folds them into
  named streams and deletes them, after checking that every value reads back identically.
- **Not supported yet:** writing into NTFS-compressed or sparse files (they stay readable), files
  encrypted with Windows EFS (neither readable nor writable), symbolic links, and renaming or
  deleting one name of a file that has several hard links. These operations fail with an error.

## Safety

- Writes are durable when an app asks for it: every close and `fsync` reaches the disk before it
  returns.
- The engine never trusts its own success: an integrity checker covers the structures it writes,
  and a test harness replays every possible crash point of each operation (including torn writes)
  against it.
- A drive that was unplugged without ejecting is checked on the next mount, and what mntr left
  half-done is repaired from its own records before anything else is written.

## Uninstall

```sh
sudo mntr uninstall
```

This stops the service, removes every installed file and hands attached drives back to macOS
(read-only, as before). macOS keeps `mntr-daemon` in the Full Disk Access list; remove it there with
**-**.

## Building from source

```sh
git clone https://github.com/OWNER/mntr && cd mntr
./install.sh
```

This needs Rust (https://rustup.rs). `cargo test --workspace` runs the unit tests. The engine and
end-to-end suites run on NTFS disk images: `scripts/fixtures/build.sh` creates them (it needs
`mkntfs` and `ntfscp` from ntfs-3g), then:

| Suite | Covers |
|---|---|
| `scripts/engine/suite.sh` | Crash-point replay of every engine operation |
| `scripts/nfs/rw-image.sh` | The NFS server against the macOS client |
| `scripts/daemon/nfs-e2e.sh` | Takeover, eject, sleep, crash recovery, as root |
| `scripts/daemon/xattrs-after-listing.sh` | Extended attributes, `._` entries, trash |
| `scripts/daemon/dot-clean-e2e.sh` | `mntr dot-clean` |
| `scripts/daemon/no-access.sh` | Behaviour without Full Disk Access |

These reinstall or restart the installed mntr, so run them only on a Mac where mntr is installed:
`scripts/install/beside-other-daemons.sh`, `scripts/install/leftover-mount.sh`,
`scripts/install/kickstart.sh`, and `scripts/install/inventory.sh` (lists what an install left on disk).

Crates: `ntfs` (on-disk format, engine, checker), `fs` (file-system operations), `nfs` (the NFSv3
server), `control` (`mntr` and `mntr-daemon`), `testkit` and `census` (test and inspection tools).

## License

MIT
