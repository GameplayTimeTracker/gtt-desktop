//! The private blob store on Windows (ADR 0052): the rules on every platform (which DACL is
//! private, the decision, the SID text and the SDDL), and on Windows the DACL of a new store, its
//! repair (the move into an empty `blobs/` is in [`super::root_move`]). A folder that another
//! account owns cannot be made without administrator rights, so the refusal is tested through
//! [`owner_is_mine`] and [`decide`] only.

use crate::backups::RootRejectReason;
use crate::backups::acl::{
    ADMINISTRATORS_SID, Ace, FILE_ALL_ACCESS, INHERIT_TO_ALL, Identity, SYSTEM_SID, Security,
    Verdict, dacl_is_private, decide, owner_is_mine, private_sddl, sid_string,
};

/// `S-1-5-21-1-2-3-1001`: a local user.
const USER: [u8; 28] = [
    1, 5, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 0xE9, 0x03, 0, 0,
];

/// `S-1-5-21-1-2-3-1002`: another local user.
const OTHER: [u8; 28] = [
    1, 5, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 0xEA, 0x03, 0, 0,
];

/// `S-1-1-0`: Everyone.
const EVERYONE: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0];

fn allow(sid: &[u8]) -> Ace {
    Ace {
        kind: 0,
        flags: INHERIT_TO_ALL,
        mask: FILE_ALL_ACCESS,
        sid: sid.to_vec(),
    }
}

fn private_of(me: &[u8]) -> Security {
    Security {
        owner: Some(me.to_vec()),
        dacl_protected: true,
        dacl: Some(vec![
            allow(me),
            allow(&SYSTEM_SID),
            allow(&ADMINISTRATORS_SID),
        ]),
    }
}

#[test]
fn sids_are_written_as_text() {
    assert_eq!(sid_string(&SYSTEM_SID).as_deref(), Some("S-1-5-18"));
    assert_eq!(
        sid_string(&ADMINISTRATORS_SID).as_deref(),
        Some("S-1-5-32-544")
    );
    assert_eq!(sid_string(&EVERYONE).as_deref(), Some("S-1-1-0"));
    assert_eq!(sid_string(&USER).as_deref(), Some("S-1-5-21-1-2-3-1001"));
    // An authority of more than 32 bits is written in hex, as Windows does.
    assert_eq!(
        sid_string(&[1, 0, 1, 2, 3, 4, 5, 6]).as_deref(),
        Some("S-1-0x010203040506")
    );
}

#[test]
fn bytes_that_are_no_sid_are_refused() {
    assert_eq!(sid_string(&[]), None);
    assert_eq!(sid_string(&[1]), None);
    // Revision 2.
    assert_eq!(sid_string(&[2, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0]), None);
    // A sub-authority missing, or one byte too many.
    assert_eq!(sid_string(&SYSTEM_SID[..11]), None);
    assert_eq!(sid_string(&[&SYSTEM_SID[..], &[0]].concat()), None);
    assert_eq!(private_sddl(&[2]), None);
}

#[test]
fn the_private_sddl_names_the_user_system_and_administrators() {
    assert_eq!(
        private_sddl(&USER).as_deref(),
        Some(
            "O:S-1-5-21-1-2-3-1001D:P(A;OICI;FA;;;S-1-5-21-1-2-3-1001)(A;OICI;FA;;;SY)\
             (A;OICI;FA;;;BA)"
        )
    );
}

#[test]
fn the_decision_skips_volumes_without_permissions_and_refuses_another_owner() {
    for owner_is_me in [false, true] {
        for private in [false, true] {
            assert_eq!(decide(false, owner_is_me, private), Verdict::NoPermissions);
        }
    }
    assert_eq!(decide(true, false, false), Verdict::ForeignOwner);
    assert_eq!(decide(true, false, true), Verdict::ForeignOwner);
    assert_eq!(decide(true, true, false), Verdict::Repair);
    assert_eq!(decide(true, true, true), Verdict::Private);
}

#[test]
fn the_owner_is_the_current_user_when_it_is_the_token_user_or_its_default_owner() {
    // A process that is not elevated: the default owner is the user.
    let plain = Identity {
        user: USER.to_vec(),
        default_owner: USER.to_vec(),
    };
    assert!(owner_is_mine(Some(&USER), &plain));
    assert!(!owner_is_mine(Some(&ADMINISTRATORS_SID), &plain));
    assert!(!owner_is_mine(Some(&OTHER), &plain));
    assert!(!owner_is_mine(None, &plain));

    // An elevated process: what it creates is owned by Administrators.
    let elevated = Identity {
        user: USER.to_vec(),
        default_owner: ADMINISTRATORS_SID.to_vec(),
    };
    assert!(owner_is_mine(Some(&USER), &elevated));
    assert!(owner_is_mine(Some(&ADMINISTRATORS_SID), &elevated));
    // Another account, also another administrator's own account, and SYSTEM are not.
    assert!(!owner_is_mine(Some(&OTHER), &elevated));
    assert!(!owner_is_mine(Some(&SYSTEM_SID), &elevated));
    assert!(!owner_is_mine(Some(&EVERYONE), &elevated));
    assert!(!owner_is_mine(None, &elevated));
}

#[test]
fn the_private_dacl_is_recognised_in_any_order() {
    assert!(dacl_is_private(&private_of(&USER), &USER));
    let mut security = private_of(&USER);
    if let Some(aces) = security.dacl.as_mut() {
        aces.reverse();
    }
    assert!(dacl_is_private(&security, &USER));
}

#[test]
fn any_other_dacl_is_not_private() {
    let changed = |change: &dyn Fn(&mut Security)| {
        let mut security = private_of(&USER);
        change(&mut security);
        dacl_is_private(&security, &USER)
    };
    // Another user's private DACL.
    assert!(!dacl_is_private(&private_of(&OTHER), &USER));
    // Inherits from the parent.
    assert!(!changed(&|s| s.dacl_protected = false));
    // A NULL DACL: everyone has full access.
    assert!(!changed(&|s| s.dacl = None));
    // An empty DACL.
    assert!(!changed(&|s| s.dacl = Some(Vec::new())));
    // One more entry.
    assert!(!changed(&|s| {
        if let Some(aces) = s.dacl.as_mut() {
            aces.push(allow(&EVERYONE));
        }
    }));
    // An entry missing.
    assert!(!changed(&|s| {
        if let Some(aces) = s.dacl.as_mut() {
            aces.pop();
        }
    }));
    // Another account in place of Administrators.
    assert!(!changed(&|s| {
        if let Some(aces) = s.dacl.as_mut() {
            aces[2] = allow(&OTHER);
        }
    }));
    // A deny entry, a smaller mask, other inheritance flags, an inherited entry.
    let ace_changed = |change: &dyn Fn(&mut Ace)| {
        changed(&|s| {
            if let Some(aces) = s.dacl.as_mut() {
                change(&mut aces[0]);
            }
        })
    };
    assert!(!ace_changed(&|a| a.kind = 1));
    assert!(!ace_changed(&|a| a.mask = 0x0012_019F));
    assert!(!ace_changed(&|a| a.flags = 0x02));
    assert!(!ace_changed(&|a| a.flags = INHERIT_TO_ALL | 0x10));
    assert!(!ace_changed(&|a| a.flags = INHERIT_TO_ALL | 0x08));
}

#[test]
fn the_new_reason_has_its_code_and_text() {
    let reason = RootRejectReason::BlobsForeignOwner;
    assert_eq!(reason.as_str(), "blobs_foreign_owner");
    assert!(reason.message().contains("Another user account"));
}

#[cfg(windows)]
mod windows {
    use crate::backups::BackupsRoot;
    use crate::backups::acl::test_support::{current_user_sid, read_security, set_dacl_sddl};
    use crate::backups::acl::{ADMINISTRATORS_SID, SYSTEM_SID, dacl_is_private};
    use crate::backups::blobs::BlobStore;
    use crate::backups::folder::Folder;

    fn prepare(dir: &std::path::Path) -> BlobStore {
        BlobStore::prepare(&BackupsRoot {
            path: dir.join("root"),
            is_default: true,
        })
        .expect("prepare")
    }

    fn blobs_of(store: &BlobStore) -> &Folder {
        &store.open_folders().expect("open").blobs
    }

    #[test]
    fn a_new_store_gets_the_private_dacl_and_its_folders_inherit_it() {
        let dir = super::super::tempdir().expect("tempdir");
        let me = current_user_sid().expect("sid");
        let store = prepare(dir.path());
        let security = read_security(blobs_of(&store).handle()).expect("security");
        assert_eq!(security.owner.as_deref(), Some(me.as_slice()));
        assert!(dacl_is_private(&security, &me), "{security:?}");

        // A `<aa>/` folder inherits the three entries, and nothing from elsewhere.
        let hash = crate::backups::blobs::hex(&<sha2::Sha256 as sha2::Digest>::digest(b"x"));
        store
            .write(&hash, &b"x"[..], &std::sync::atomic::AtomicBool::new(false))
            .expect("write");
        let shard = blobs_of(&store)
            .open_folder(std::ffi::OsStr::new(&hash[..2]))
            .expect("shard");
        let security = read_security(shard.handle()).expect("security");
        let mut sids: Vec<Vec<u8>> = security
            .dacl
            .expect("a DACL")
            .into_iter()
            .map(|ace| {
                assert_eq!(ace.kind, 0, "allowed");
                assert_ne!(ace.flags & 0x10, 0, "inherited");
                ace.sid
            })
            .collect();
        sids.sort();
        sids.dedup();
        let mut wanted = vec![me, SYSTEM_SID.to_vec(), ADMINISTRATORS_SID.to_vec()];
        wanted.sort();
        assert_eq!(sids, wanted);
    }

    #[test]
    fn a_changed_dacl_is_set_again_when_the_store_is_opened_to_write() {
        let dir = super::super::tempdir().expect("tempdir");
        let me = current_user_sid().expect("sid");
        let store = prepare(dir.path());
        // As another tool could: inherit from the parent, and add Everyone.
        set_dacl_sddl(blobs_of(&store), "D:(A;OICI;FA;;;WD)").expect("set");
        let security = read_security(blobs_of(&store).handle()).expect("security");
        assert!(!dacl_is_private(&security, &me), "{security:?}");
        drop(store);

        let store = prepare(dir.path());
        let security = read_security(blobs_of(&store).handle()).expect("security");
        assert!(dacl_is_private(&security, &me), "{security:?}");
    }
}
