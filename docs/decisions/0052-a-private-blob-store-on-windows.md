# 0052: A private blob store on Windows: a DACL set when `blobs/` is created, an owner check on a root move, and no DACL on volumes without permissions

**Status:** Accepted (2026-12-19)

## Context

On Unix the folders of the blob store have mode `0700` and its files `0600` ([ADR 0028]). On Windows they take the
permissions of the root. A root that the user chose on a drive or in a folder where other users can write (for
example a folder in the root of a second drive, where by default every authenticated user can create files) lets
another local user read the save backups or fill the store. The core works through folder handles and never follows
a link in the store ([ADR 0035]), so another user cannot redirect its writes, but the reads and the junk stay
possible. The M4 security review left this as an open question, due before M7, when the blobs also go to the cloud.

Open points: whether the core sets a private DACL on `blobs/`, whether a root move refuses or warns about a folder
that other users can write to, and what happens on FAT32 or exFAT, which have no permissions.

Items marked (lead) were decided by the lead engineer when the decisions were written down, with the reason. The
other items were decided by the project owner.

## Decision

### The private DACL

- On Windows the core gives `blobs/` a protected DACL (inheritance from the parent turned off) with three entries,
  each with full control, inherited by every folder and file below: the current user, `SYSTEM` and the
  `Administrators` group. The owner is the current user.
- The core sets it **when it creates `blobs/`**: the security descriptor goes into the create call itself
  (`CreateDirectoryW` with `SECURITY_ATTRIBUTES`), so the folder is never open, not even for a moment. This covers the
  default root, a new root on a move, and the `<aa>/` folders, which inherit it.
- The core also sets it **on an existing, empty `<picked>/blobs/` at a root move**, after the owner check below.
- (lead) Each time the core opens `blobs/` to write (a snapshot, GC or a move), it reads the DACL through the folder
  handle. When the DACL is not the private one and the owner is the current user, it sets it again. When the owner is
  another account, the operation fails with `backups.unsafe_path`. Reason: a store made by a build before this change,
  or a DACL that a tool changed, is repaired without a separate migration step, and the check costs one call.
- `SYSTEM` and `Administrators` keep access, so backup tools, antivirus and an administrator who restores the
  machine still work.

### The root move: an owner check, no warning

- ADR 0030 accepts a picked folder whose `<picked>/blobs/` is absent or empty. When it exists, the core now also
  checks its owner. An owner that is not the current user fails the checks with `backups.root_rejected` and the reason
  `blobs_foreign_owner`. Reason: the owner of a folder can always change its DACL, so another user who made `blobs/`
  first could open it again after the move.
- The move does not refuse or warn about a root where other users can write. Only `blobs/` holds the backups, and it
  is private, so a warning would describe something that does no harm.

### Volumes without permissions

- (lead) The core reads the volume's flags through the folder handle (`GetVolumeInformationByHandleW`). When
  `FILE_PERSISTENT_ACLS` is not set (FAT32, exFAT), it skips the DACL and the owner check.
- It does this **silently**: the move confirmation and the snapshot say nothing about it. The log gets one line at
  `info` level when a root on such a volume is opened.
- Unix needs no change: on a FAT mount, the mount options set the modes, and `chmod` does nothing.

## Consequences

- On NTFS and ReFS the blob store is private on Windows as it is on Unix, whatever root the user picks.
- Another local user can still put files next to `blobs/` in a shared root. The core never reads them.
- A root move into a `blobs/` folder that another account made is refused, also when that account is an
  administrator. The user can delete the folder or pick another one.
- Backups on a USB stick or an exFAT drive can be read by every user of the machine and by anyone who holds the drive,
  and the app does not tell the user. This is the owner's choice: such drives are a common place for backups, and
  nothing can protect them.
- The Windows code paths are tested only on the Windows CI runner, as the other handle-based code of the store.

[ADR 0028]: 0028-save-snapshots-and-restore.md
[ADR 0035]: 0035-m4-security-review-decisions.md
