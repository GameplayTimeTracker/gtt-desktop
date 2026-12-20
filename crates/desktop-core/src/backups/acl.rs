//! A private blob store on Windows ([ADR 0052]).
//!
//! - **The private DACL:** a protected DACL (no inheritance from the parent) with three entries,
//!   each with full control (`FILE_ALL_ACCESS`) and inherited by every folder and file below
//!   (`OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE`): the current user, `SYSTEM` and
//!   `BUILTIN\Administrators`. The owner is the current user. It is written as SDDL
//!   ([`private_sddl`]) and turned into a security descriptor by
//!   `ConvertStringSecurityDescriptorToSecurityDescriptorW`.
//! - **Creating `blobs/`:** the descriptor goes into `CreateDirectoryW` itself
//!   ([`create_private_dir`]), so the folder is never open. The `<aa>/` folders inherit it.
//! - **Opening `blobs/` to write** (a snapshot, GC, a root move): [`ensure_private`] reads the
//!   owner and the DACL through the folder's handle (`GetSecurityInfo`) and decides
//!   ([`decide`]): the private DACL stays; another DACL of a folder that the current user owns is
//!   set again (`SetSecurityInfo` with `PROTECTED_DACL_SECURITY_INFORMATION`, on a handle that
//!   `ReOpenFile` opens on the same folder with `WRITE_DAC`); a folder that another account owns
//!   is refused ([`PrivateError::ForeignOwner`], `backups.unsafe_path`).
//! - **Volumes without permissions:** without `FILE_PERSISTENT_ACLS` in the volume's flags
//!   (`GetVolumeInformationByHandleW`, FAT32, exFAT) the DACL and the owner are not checked or
//!   set. One `info` line is logged the first time such a store is opened.
//! - **Unix:** nothing changes: the store's modes are `0700` and `0600` ([ADR 0028]).
//!
//! The rules (which DACL is private, the decision, the SDDL) are plain functions over SIDs as
//! bytes, tested on every platform.
//!
//! [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md
//! [ADR 0052]: ../../../../docs/decisions/0052-a-private-blob-store-on-windows.md

// The rules are used only by the Windows code and the tests.
#![cfg_attr(not(windows), allow(dead_code))]

use std::fmt::Write as _;
use std::io;
#[cfg(windows)]
use std::path::Path;

use super::folder::Folder;

/// `S-1-5-18`, `NT AUTHORITY\SYSTEM`, as bytes.
pub(crate) const SYSTEM_SID: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];

/// `S-1-5-32-544`, `BUILTIN\Administrators`, as bytes.
pub(crate) const ADMINISTRATORS_SID: [u8; 16] =
    [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 0x20, 0x02, 0, 0];

/// `FILE_ALL_ACCESS`: what SDDL `FA` grants.
pub(crate) const FILE_ALL_ACCESS: u32 = 0x001F_01FF;

/// `ACCESS_ALLOWED_ACE_TYPE`.
pub(crate) const ACCESS_ALLOWED: u8 = 0;

/// `OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE`: SDDL `OICI`.
pub(crate) const INHERIT_TO_ALL: u8 = 0x01 | 0x02;

/// One entry of a DACL, as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ace {
    /// `AceType`.
    pub(crate) kind: u8,
    /// `AceFlags`.
    pub(crate) flags: u8,
    /// The access mask; 0 for an entry that is not `ACCESS_ALLOWED_ACE_TYPE`.
    pub(crate) mask: u32,
    /// The SID as bytes; empty for an entry that is not `ACCESS_ALLOWED_ACE_TYPE`.
    pub(crate) sid: Vec<u8>,
}

/// The owner and the DACL of a folder, as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Security {
    /// The owner's SID as bytes; `None` when the descriptor has none.
    pub(crate) owner: Option<Vec<u8>>,
    /// `SE_DACL_PROTECTED`: the DACL inherits nothing from the parent.
    pub(crate) dacl_protected: bool,
    /// The entries of the DACL; `None` for a NULL DACL (everyone has full access).
    pub(crate) dacl: Option<Vec<Ace>>,
}

/// Whether `security` has the private DACL of the user `me`: protected, and exactly one
/// allowed entry with full control, inherited to every folder and file, for each of `me`,
/// `SYSTEM` and `Administrators`, in any order. Anything else (a NULL DACL, a deny entry, an
/// entry inherited from a parent, another account, another mask) is not private.
pub(crate) fn dacl_is_private(security: &Security, me: &[u8]) -> bool {
    let Some(aces) = &security.dacl else {
        return false;
    };
    if !security.dacl_protected {
        return false;
    }
    let mut found: Vec<&[u8]> = Vec::with_capacity(aces.len());
    for ace in aces {
        if ace.kind != ACCESS_ALLOWED || ace.flags != INHERIT_TO_ALL || ace.mask != FILE_ALL_ACCESS
        {
            return false;
        }
        found.push(&ace.sid);
    }
    let mut wanted: Vec<&[u8]> = vec![me, &SYSTEM_SID, &ADMINISTRATORS_SID];
    found.sort_unstable();
    wanted.sort_unstable();
    found == wanted
}

/// What the core does with `blobs/` when it opens it to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// The volume keeps no permissions (FAT32, exFAT): nothing to check or set.
    NoPermissions,
    /// The current user owns the folder, and its DACL is the private one.
    Private,
    /// The current user owns the folder, and its DACL is another one: it is set again.
    Repair,
    /// Another account owns the folder: it can change the DACL at any time. Refused.
    ForeignOwner,
}

/// The decision of [ADR 0052] § The private DACL and § Volumes without permissions.
///
/// [ADR 0052]: ../../../../docs/decisions/0052-a-private-blob-store-on-windows.md
pub(crate) const fn decide(
    persistent_acls: bool,
    owner_is_me: bool,
    dacl_is_private: bool,
) -> Verdict {
    if !persistent_acls {
        Verdict::NoPermissions
    } else if !owner_is_me {
        Verdict::ForeignOwner
    } else if dacl_is_private {
        Verdict::Private
    } else {
        Verdict::Repair
    }
}

/// A SID in its text form (`S-1-5-21-…`), from its bytes; `None` when the bytes are no SID.
pub(crate) fn sid_string(sid: &[u8]) -> Option<String> {
    let (&revision, rest) = sid.split_first()?;
    let (&count, rest) = rest.split_first()?;
    if revision != 1 || rest.len() != 6 + 4 * usize::from(count) {
        return None;
    }
    let (authority, subs) = rest.split_at(6);
    let mut text = String::from("S-1-");
    if authority[0] == 0 && authority[1] == 0 {
        let value = authority[2..]
            .iter()
            .fold(0_u64, |value, &byte| (value << 8) | u64::from(byte));
        let _ = write!(text, "{value}");
    } else {
        text.push_str("0x");
        for byte in authority {
            let _ = write!(text, "{byte:02X}");
        }
    }
    for sub in subs.as_chunks::<4>().0 {
        let value = u32::from_le_bytes(*sub);
        let _ = write!(text, "-{value}");
    }
    Some(text)
}

/// The private security descriptor of the user `me` in SDDL: owner `me`, a protected DACL with
/// full control inherited to every folder and file for `me`, `SYSTEM` and `Administrators`.
pub(crate) fn private_sddl(me: &[u8]) -> Option<String> {
    let me = sid_string(me)?;
    Some(format!(
        "O:{me}D:P(A;OICI;FA;;;{me})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"
    ))
}

/// Why [`ensure_private`] refused `blobs/` or could not make it private.
#[derive(Debug)]
pub(crate) enum PrivateError {
    /// Another account owns the folder.
    ForeignOwner,
    /// Reading or setting the permissions failed.
    Io(io::Error),
}

impl From<io::Error> for PrivateError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Checks `blobs/`, opened to write, and sets the private DACL again when it was changed. See the
/// module documentation. Nothing to do on Unix. Blocking.
///
/// # Errors
///
/// [`PrivateError::ForeignOwner`] when another account owns the folder; [`PrivateError::Io`]
/// when the permissions cannot be read or set.
#[cfg(windows)]
pub(crate) fn ensure_private(blobs: &Folder) -> Result<(), PrivateError> {
    let handle = blobs.handle();
    let persistent = sys::persistent_acls(handle)?;
    let (me, owner_is_me, private) = if persistent {
        let me = sys::current_user_sid()?;
        let security = sys::read_security(handle)?;
        let owner_is_me = security.owner.as_deref() == Some(me.as_slice());
        let private = dacl_is_private(&security, &me);
        (me, owner_is_me, private)
    } else {
        (Vec::new(), false, false)
    };
    match decide(persistent, owner_is_me, private) {
        Verdict::NoPermissions => {
            log_no_permissions_once(blobs.path());
            Ok(())
        }
        Verdict::Private => Ok(()),
        Verdict::Repair => {
            sys::set_private_dacl(handle, &me)?;
            tracing::info!("the permissions of the blob store were made private again");
            Ok(())
        }
        Verdict::ForeignOwner => Err(PrivateError::ForeignOwner),
    }
}

/// Unix: the modes of the store are set when it is created ([ADR 0028]).
///
/// [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md
#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)]
pub(crate) const fn ensure_private(_blobs: &Folder) -> Result<(), PrivateError> {
    Ok(())
}

/// Whether the current user owns the existing folder `folder`, for the root move's check of an
/// empty `<picked>/blobs/`. `true` on a volume without permissions. Blocking.
///
/// # Errors
///
/// When the owner or the volume's flags cannot be read.
#[cfg(windows)]
pub(crate) fn owner_is_current_user(folder: &Folder) -> io::Result<bool> {
    let handle = folder.handle();
    if !sys::persistent_acls(handle)? {
        return Ok(true);
    }
    let me = sys::current_user_sid()?;
    Ok(sys::read_security(handle)?.owner.as_deref() == Some(me.as_slice()))
}

/// Unix: the owner is not checked ([ADR 0052] § Volumes without permissions).
///
/// [ADR 0052]: ../../../../docs/decisions/0052-a-private-blob-store-on-windows.md
#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)]
pub(crate) const fn owner_is_current_user(_folder: &Folder) -> io::Result<bool> {
    Ok(true)
}

/// Creates the folder `name` in the folder `parent` (`handle` open on `parent`) with the private
/// security descriptor in the `CreateDirectoryW` call itself. On a volume without permissions
/// it is created without one. Blocking.
///
/// # Errors
///
/// The error of the create (`AlreadyExists` for an existing name), or of building the descriptor.
#[cfg(windows)]
pub(crate) fn create_private_dir(
    handle: &std::fs::File,
    parent: &Path,
    name: &std::ffi::OsStr,
) -> io::Result<()> {
    if !sys::persistent_acls(handle)? {
        return std::fs::create_dir(parent.join(name));
    }
    let me = sys::current_user_sid()?;
    let descriptor = sys::Descriptor::private(&me)?;
    sys::create_dir(&parent.join(name), &descriptor)
}

/// One `info` line for each store on a volume without permissions, the first time it is opened.
#[cfg(windows)]
fn log_no_permissions_once(blobs: &Path) {
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::sync::{Mutex, PoisonError};

    static LOGGED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
    let first = LOGGED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(blobs.to_path_buf());
    if first {
        tracing::info!(
            "the backups folder is on a drive without permissions; the blob store is not private"
        );
    }
}

#[cfg(windows)]
mod sys {
    //! The Win32 security calls. Every descriptor and SID that a call allocates is freed with
    //! `LocalFree` ([`Local`]); every handle is an [`OwnedHandle`].
    #![allow(unsafe_code)]

    use std::ffi::c_void;
    use std::fs::File;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::Path;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
        SE_FILE_OBJECT, SetSecurityInfo,
    };
    use windows_sys::Win32::Security::{
        ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation, DACL_SECURITY_INFORMATION,
        GetAce, GetAclInformation, GetLengthSid, GetSecurityDescriptorControl,
        GetSecurityDescriptorDacl, GetTokenInformation, IsValidSid, OBJECT_SECURITY_INFORMATION,
        OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        PSID, SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateDirectoryW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FILE_SHARE_WRITE, GetVolumeInformationByHandleW, READ_CONTROL, ReOpenFile,
        WRITE_DAC,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    use super::{ACCESS_ALLOWED, Ace, Security};

    /// `FILE_PERSISTENT_ACLS`: the volume keeps permissions (NTFS, ReFS; not FAT32 or exFAT).
    const FILE_PERSISTENT_ACLS: u32 = 0x0000_0008;

    /// Where the SID starts in an `ACCESS_ALLOWED_ACE`: after the header and the mask.
    const SID_OFFSET: usize = 8;

    /// Memory that a Win32 call allocated with `LocalAlloc`; freed with `LocalFree` on drop.
    struct Local(*mut c_void);

    impl Drop for Local {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the pointer came from a call that allocates with `LocalAlloc` and has
                // not been freed; nothing uses it after this.
                unsafe { LocalFree(self.0) };
            }
        }
    }

    fn u32_size<T>() -> u32 {
        u32::try_from(std::mem::size_of::<T>()).unwrap_or(u32::MAX)
    }

    /// A Win32 error code as an `io::Error`.
    fn win32_error(code: u32) -> io::Error {
        i32::try_from(code).map_or_else(
            |_| io::Error::other("a Win32 error"),
            io::Error::from_raw_os_error,
        )
    }

    /// The bytes of the SID at `sid`.
    ///
    /// # Safety
    ///
    /// `sid` is null or points to memory that stays valid for the call and holds at least the
    /// SID's header.
    unsafe fn sid_bytes(sid: PSID) -> io::Result<Vec<u8>> {
        // SAFETY: the caller's promise; `IsValidSid` checks the revision and the count before
        // `GetLengthSid` reads them.
        unsafe {
            if sid.is_null() || IsValidSid(sid) == 0 {
                return Err(io::Error::other("an invalid SID"));
            }
            let length = usize::try_from(GetLengthSid(sid)).unwrap_or(0);
            Ok(std::slice::from_raw_parts(sid.cast::<u8>(), length).to_vec())
        }
    }

    /// The SID of the user of the process token, as bytes.
    pub(super) fn current_user_sid() -> io::Result<Vec<u8>> {
        let mut raw: HANDLE = null_mut();
        // SAFETY: `GetCurrentProcess` returns a pseudo handle that needs no closing; `raw`
        // receives a new token handle on success.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut raw) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a new handle that nothing else owns; `OwnedHandle` closes it.
        let token = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut needed = 0_u32;
        // SAFETY: a null buffer of size 0 asks for the size; the call fails with
        // `ERROR_INSUFFICIENT_BUFFER` and sets `needed`.
        unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                null_mut(),
                0,
                &raw mut needed,
            );
        }
        if needed == 0 {
            return Err(io::Error::last_os_error());
        }
        // `u64`s: a `TOKEN_USER` holds a pointer and needs its alignment.
        let words = usize::try_from(needed).unwrap_or(usize::MAX).div_ceil(8);
        let mut buffer = vec![0_u64; words];
        let size = u32::try_from(words * 8).unwrap_or(u32::MAX);
        // SAFETY: `buffer` has room for `size` bytes and lives past the call.
        let ok = unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                buffer.as_mut_ptr().cast(),
                size,
                &raw mut needed,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: on success `buffer` starts with a `TOKEN_USER`, aligned to 8, whose SID
        // points into `buffer`, which lives until the end of this function.
        unsafe {
            let user = buffer.as_ptr().cast::<TOKEN_USER>().read();
            sid_bytes(user.User.Sid)
        }
    }

    /// Whether the volume of the open `file` keeps permissions (`FILE_PERSISTENT_ACLS`).
    pub(super) fn persistent_acls(file: &File) -> io::Result<bool> {
        let mut flags = 0_u32;
        // SAFETY: the handle is open for the call; every buffer is null with size 0 except
        // `flags`, which the call fills.
        let ok = unsafe {
            GetVolumeInformationByHandleW(
                file.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                &raw mut flags,
                null_mut(),
                0,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(flags & FILE_PERSISTENT_ACLS != 0)
    }

    /// The owner and the DACL of the open `file` (`GetSecurityInfo`, which needs `READ_CONTROL`:
    /// a folder handle opened for reading has it).
    pub(super) fn read_security(file: &File) -> io::Result<Security> {
        let mut owner: PSID = null_mut();
        let mut dacl: *mut ACL = null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: the handle is open for the call; the out pointers are valid. On success
        // `owner` and `dacl` point into `descriptor`, which `LocalFree` frees.
        let status = unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &raw mut owner,
                null_mut(),
                &raw mut dacl,
                null_mut(),
                &raw mut descriptor,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(win32_error(status));
        }
        // Freed at the end of this function, after the last read of `owner` and `dacl`.
        let _descriptor = Local(descriptor);
        let mut control = 0_u16;
        let mut revision = 0_u32;
        // SAFETY: `descriptor` is a valid descriptor until `_descriptor` drops.
        if unsafe { GetSecurityDescriptorControl(descriptor, &raw mut control, &raw mut revision) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        let owner = if owner.is_null() {
            None
        } else {
            // SAFETY: `owner` points into `descriptor`, valid until `_descriptor` drops.
            Some(unsafe { sid_bytes(owner) }?)
        };
        let dacl = if dacl.is_null() {
            None
        } else {
            // SAFETY: `dacl` points into `descriptor`, valid until `_descriptor` drops.
            Some(unsafe { aces_of(dacl) }?)
        };
        Ok(Security {
            owner,
            dacl_protected: control & SE_DACL_PROTECTED != 0,
            dacl,
        })
    }

    /// The entries of the DACL `acl`.
    ///
    /// # Safety
    ///
    /// `acl` points to a valid ACL that stays valid for the call.
    unsafe fn aces_of(acl: *const ACL) -> io::Result<Vec<Ace>> {
        let mut info = ACL_SIZE_INFORMATION::default();
        // SAFETY: `acl` is valid (the caller's promise); `info` has the size passed.
        if unsafe {
            GetAclInformation(
                acl,
                (&raw mut info).cast(),
                u32_size::<ACL_SIZE_INFORMATION>(),
                AclSizeInformation,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut aces = Vec::with_capacity(usize::try_from(info.AceCount).unwrap_or(0));
        for index in 0..info.AceCount {
            let mut ace: *mut c_void = null_mut();
            // SAFETY: `index` is below the ACL's count; `ace` receives a pointer into `acl`.
            if unsafe { GetAce(acl, index, &raw mut ace) } == 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: every ACE starts with an `ACE_HEADER`; `AceSize` bytes from `ace` are in
            // the ACL. An `ACCESS_ALLOWED_ACE` has its mask after the header and its SID after
            // the mask; the SID is read only when it fits in `AceSize`.
            let entry = unsafe {
                let header = ace.cast::<ACE_HEADER>().read_unaligned();
                let size = usize::from(header.AceSize);
                if header.AceType == ACCESS_ALLOWED && size > SID_OFFSET {
                    let bytes = ace.cast::<u8>();
                    let mask = bytes.add(4).cast::<u32>().read_unaligned();
                    let sid: PSID = bytes.add(SID_OFFSET).cast();
                    let fits = IsValidSid(sid) != 0
                        && usize::try_from(GetLengthSid(sid)).unwrap_or(usize::MAX)
                            <= size - SID_OFFSET;
                    Ace {
                        kind: header.AceType,
                        flags: header.AceFlags,
                        mask,
                        sid: if fits { sid_bytes(sid)? } else { Vec::new() },
                    }
                } else {
                    Ace {
                        kind: header.AceType,
                        flags: header.AceFlags,
                        mask: 0,
                        sid: Vec::new(),
                    }
                }
            };
            aces.push(entry);
        }
        Ok(aces)
    }

    /// A security descriptor allocated by `ConvertStringSecurityDescriptorToSecurityDescriptorW`
    /// and freed on drop.
    pub(super) struct Descriptor(Local);

    impl Descriptor {
        /// The private descriptor of the user `me` ([`super::private_sddl`]).
        pub(super) fn private(me: &[u8]) -> io::Result<Self> {
            let sddl = super::private_sddl(me)
                .ok_or_else(|| io::Error::other("the user's SID cannot be written as text"))?;
            Self::from_sddl(&sddl)
        }

        pub(super) fn from_sddl(sddl: &str) -> io::Result<Self> {
            let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
            let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
            // SAFETY: `wide` is NUL-terminated and outlives the call; on success `descriptor`
            // receives a self-relative descriptor allocated with `LocalAlloc`.
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide.as_ptr(),
                    SDDL_REVISION_1,
                    &raw mut descriptor,
                    null_mut(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(Local(descriptor)))
        }

        /// The DACL in the descriptor: valid while `self` lives.
        fn dacl(&self) -> io::Result<*mut ACL> {
            let mut present = 0;
            let mut defaulted = 0;
            let mut dacl: *mut ACL = null_mut();
            // SAFETY: the descriptor is valid while `self` lives; the out pointers are valid.
            let ok = unsafe {
                GetSecurityDescriptorDacl(
                    self.0.0,
                    &raw mut present,
                    &raw mut dacl,
                    &raw mut defaulted,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            if present == 0 || dacl.is_null() {
                return Err(io::Error::other("the descriptor has no DACL"));
            }
            Ok(dacl)
        }
    }

    /// `CreateDirectoryW(path, descriptor)`: the folder has the descriptor from its first moment.
    pub(super) fn create_dir(path: &Path, descriptor: &Descriptor) -> io::Result<()> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let wide: Vec<u16> = wide.into_iter().chain(std::iter::once(0)).collect();
        let attributes = SECURITY_ATTRIBUTES {
            nLength: u32_size::<SECURITY_ATTRIBUTES>(),
            lpSecurityDescriptor: descriptor.0.0,
            bInheritHandle: 0,
        };
        // SAFETY: `wide` is NUL-terminated; `attributes` and the descriptor it points to
        // outlive the call.
        if unsafe { CreateDirectoryW(wide.as_ptr(), &raw const attributes) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Sets the private DACL of the user `me` on the folder open as `file`, protected from
    /// inheritance (`SetSecurityInfo` with `PROTECTED_DACL_SECURITY_INFORMATION`). The owner is
    /// not changed. `SetSecurityInfo` also passes the inherited entries down to the folders and
    /// files below.
    pub(super) fn set_private_dacl(file: &File, me: &[u8]) -> io::Result<()> {
        set_dacl(
            file,
            &Descriptor::private(me)?,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
        )
    }

    /// Sets the DACL of `descriptor` on the folder open as `file`. The handle with `WRITE_DAC`
    /// comes from `ReOpenFile` on `file`, so it is the same folder, never one that a path names.
    pub(super) fn set_dacl(
        file: &File,
        descriptor: &Descriptor,
        information: OBJECT_SECURITY_INFORMATION,
    ) -> io::Result<()> {
        let dacl = descriptor.dacl()?;
        // SAFETY: `file` is open for the call. The new handle, on success, is ours alone.
        let raw = unsafe {
            ReOpenFile(
                file.as_raw_handle(),
                READ_CONTROL | WRITE_DAC,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            )
        };
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a new, valid handle that nothing else owns; `OwnedHandle` closes it.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        // SAFETY: the handle has `WRITE_DAC`; `dacl` points into `descriptor`, which lives past
        // the call. The owner, group and SACL are null: they are not changed.
        let status = unsafe {
            SetSecurityInfo(
                handle.as_raw_handle(),
                SE_FILE_OBJECT,
                information,
                null_mut(),
                null_mut(),
                dacl,
                null(),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(win32_error(status));
        }
        Ok(())
    }
}

/// For the Windows tests: the security of an open folder, the user's SID, and a DACL set from
/// SDDL.
#[cfg(all(test, windows))]
pub(crate) mod test_support {
    use std::fs::File;
    use std::io;

    pub(crate) fn read_security(file: &File) -> io::Result<super::Security> {
        super::sys::read_security(file)
    }

    pub(crate) fn current_user_sid() -> io::Result<Vec<u8>> {
        super::sys::current_user_sid()
    }

    /// Sets a DACL that is not protected: the folder inherits from its parent again.
    pub(crate) fn set_dacl_sddl(file: &File, sddl: &str) -> io::Result<()> {
        let descriptor = super::sys::Descriptor::from_sddl(sddl)?;
        super::sys::set_dacl(
            file,
            &descriptor,
            windows_sys::Win32::Security::DACL_SECURITY_INFORMATION,
        )
    }
}
