//! `rootsrv=caps` on the command line: the capability system calls, checked
//! from user mode. The rules themselves are tested on the host (`aos-caps`);
//! this checks that the kernel applies them, and that what it destroys is
//! given back.

use aos_abi::rootsrv_slots::{CAPTABLE, FIRST_FREE, SIZE, THREAD};
use aos_abi::{Error, MAX_CAPTABLE_SLOTS, ObjType, Rights};
use libaos::sys::{CapInfo, cap_copy, cap_delete, cap_info, cap_mint, cap_revoke, obj_create};

use crate::{Line, fail};

const ENDPOINT: u32 = FIRST_FREE;
const MINTED: u32 = FIRST_FREE + 1;
const SPARE: u32 = FIRST_FREE + 2;
const TABLE: u32 = FIRST_FREE + 3;
const YOUNGER: u32 = FIRST_FREE + 4;
const OUTER: u32 = FIRST_FREE + 5;
/// From here to the end, for filling.
const MANY: u32 = FIRST_FREE + 16;

fn is_empty(slot: u32) -> bool {
    cap_info(slot) == Err(Error::InvalidCap)
}

fn endpoint(rights: Rights, badge: u64) -> Result<CapInfo, Error> {
    Ok(CapInfo {
        ty: ObjType::Endpoint,
        rights,
        badge,
    })
}

/// Mint a badged, read-only copy, copy it into a second table, and revoke.
fn derive_and_revoke() {
    check!(
        obj_create(ObjType::Endpoint, ENDPOINT, 0) == Ok(()),
        "create an endpoint"
    );
    check!(
        cap_info(ENDPOINT) == endpoint(Rights::ALL, 0),
        "a new capability"
    );
    check!(
        cap_mint(ENDPOINT, CAPTABLE, MINTED, Rights::READ, 7) == Ok(()),
        "mint"
    );
    check!(
        cap_info(MINTED) == endpoint(Rights::READ, 7),
        "the minted one"
    );
    check!(
        cap_mint(MINTED, CAPTABLE, SPARE, Rights::ALL, 8) == Err(Error::BadArg),
        "a second badge"
    );
    check!(
        cap_copy(MINTED, CAPTABLE, SPARE, Rights::ALL) == Ok(()),
        "copy"
    );
    check!(
        cap_info(SPARE) == endpoint(Rights::READ, 7),
        "rights can't grow"
    );

    check!(
        obj_create(ObjType::CapTable, TABLE, 64) == Ok(()),
        "create a table"
    );
    check!(
        cap_copy(MINTED, TABLE, 0, Rights::ALL) == Ok(()),
        "copy into it"
    );
    // Another table's slots can't be read, but a taken one refuses a copy.
    check!(
        cap_copy(ENDPOINT, TABLE, 0, Rights::ALL) == Err(Error::BadArg),
        "the slot is taken"
    );

    check!(cap_revoke(ENDPOINT) == Ok(()), "revoke");
    check!(is_empty(MINTED) && is_empty(SPARE), "copies survived");
    check!(
        cap_info(ENDPOINT) == endpoint(Rights::ALL, 0),
        "the original"
    );
    check!(
        cap_copy(ENDPOINT, TABLE, 0, Rights::ALL) == Ok(()),
        "the copy in the other table survived"
    );

    // Deleting the middle of a chain leaves the end revocable.
    check!(
        cap_copy(ENDPOINT, CAPTABLE, MINTED, Rights::ALL) == Ok(()),
        "copy"
    );
    check!(
        cap_copy(MINTED, CAPTABLE, SPARE, Rights::ALL) == Ok(()),
        "copy"
    );
    check!(cap_delete(MINTED) == Ok(()), "delete");
    check!(!is_empty(SPARE), "deleting took more than one");
    check!(cap_revoke(ENDPOINT) == Ok(()) && is_empty(SPARE), "revoke");
}

fn errors() {
    // Cut to 16 bits, the last would name the endpoint.
    for slot in [SPARE, SIZE, u32::MAX, (1 << 16) + ENDPOINT] {
        check!(is_empty(slot), "a slot that isn't there");
        check!(cap_delete(slot) == Err(Error::InvalidCap), "delete nothing");
        check!(cap_revoke(slot) == Err(Error::InvalidCap), "revoke nothing");
    }
    check!(
        cap_copy(ENDPOINT, ENDPOINT, 0, Rights::ALL) == Err(Error::WrongType),
        "an endpoint as a table"
    );
    check!(
        cap_copy(CAPTABLE, CAPTABLE, SPARE, Rights::READ) == Ok(()),
        "a read-only table capability"
    );
    check!(
        cap_copy(ENDPOINT, SPARE, MINTED, Rights::ALL) == Err(Error::NoRights),
        "writing without the right"
    );
    check!(cap_delete(SPARE) == Ok(()), "delete");
    check!(
        cap_copy(ENDPOINT, CAPTABLE, SIZE, Rights::ALL) == Err(Error::InvalidCap),
        "past the end"
    );

    for (ty, slot, arg, expected) in [
        (ObjType::Reply, SPARE, 0, Error::BadArg),
        (ObjType::IrqHandler, SPARE, 0, Error::BadArg),
        (ObjType::Endpoint, ENDPOINT, 0, Error::BadArg),
        (ObjType::Endpoint, SPARE, 1, Error::BadArg),
        (ObjType::Endpoint, SIZE, 0, Error::InvalidCap),
        (ObjType::CapTable, SPARE, 0, Error::BadArg),
        (
            ObjType::CapTable,
            SPARE,
            MAX_CAPTABLE_SLOTS as u64 + 1,
            Error::BadArg,
        ),
    ] {
        check!(obj_create(ty, slot, arg) == Err(expected), "obj_create");
    }
    check!(is_empty(SPARE), "a failed call left something");
}

/// A table may only be held by itself or an older one, so tables can't hold
/// each other.
fn age_rule() {
    check!(
        cap_copy(CAPTABLE, TABLE, 1, Rights::ALL) == Err(Error::BadArg),
        "a younger table holding ours"
    );
    check!(
        obj_create(ObjType::CapTable, YOUNGER, 64) == Ok(()),
        "create a table"
    );
    check!(
        cap_copy(YOUNGER, TABLE, 2, Rights::ALL) == Ok(()),
        "older holds younger"
    );
    check!(
        cap_copy(TABLE, YOUNGER, 0, Rights::ALL) == Err(Error::BadArg),
        "a cycle"
    );
    check!(
        cap_copy(TABLE, TABLE, 3, Rights::ALL) == Ok(()),
        "a table holding itself"
    );
    check!(cap_delete(YOUNGER) == Ok(()), "delete");
    // Takes the other table and the endpoint's copy with it.
    check!(cap_delete(TABLE) == Ok(()), "delete");
    check!(cap_delete(ENDPOINT) == Ok(()), "delete");
}

/// Create objects until the kernel refuses, then delete them all. Returns how
/// many there were.
fn fill_and_empty(ty: ObjType, arg: u64) -> u32 {
    let mut slot = MANY;
    let refusal = loop {
        match obj_create(ty, slot, arg) {
            Ok(()) => slot += 1,
            Err(e) => break e,
        }
    };
    check!(refusal == Error::QuotaExceeded, "the quota didn't stop it");
    for slot in MANY..slot {
        check!(cap_delete(slot) == Ok(()), "delete");
    }
    slot - MANY
}

/// Running out is an error, not a crash, and deleting gives everything back:
/// a second round gets just as far.
fn quotas() -> [u32; 3] {
    // Tables first: threads' stacks stay in the kernel pool afterwards.
    [
        (ObjType::CapTable, MAX_CAPTABLE_SLOTS as u64),
        (ObjType::AddrSpace, 0),
        (ObjType::Thread, 0),
    ]
    .map(|(ty, arg)| {
        let first = fill_and_empty(ty, arg);
        check!(first > 0, "none at all");
        check!(fill_and_empty(ty, arg) == first, "not all was given back");
        first
    })
}

/// Deleting a table frees what only it held: threads, and another table.
fn cascade(threads: u32) {
    check!(
        obj_create(ObjType::CapTable, OUTER, 64) == Ok(()),
        "create a table"
    );
    check!(
        obj_create(ObjType::CapTable, TABLE, 64) == Ok(()),
        "create a table"
    );
    check!(
        cap_copy(TABLE, OUTER, 0, Rights::ALL) == Ok(()),
        "hand over the inner table"
    );
    // One thread's only capability goes in each.
    for (table, to) in [(OUTER, 1), (TABLE, 0)] {
        check!(
            obj_create(ObjType::Thread, SPARE, 0) == Ok(()),
            "create a thread"
        );
        check!(
            cap_copy(SPARE, table, to, Rights::ALL) == Ok(()),
            "hand over the thread"
        );
        check!(cap_delete(SPARE) == Ok(()), "delete");
    }
    check!(cap_delete(TABLE) == Ok(()), "delete");
    check!(cap_delete(OUTER) == Ok(()), "delete");
    check!(
        fill_and_empty(ObjType::Thread, 0) == threads,
        "the cascade left a thread behind"
    );
}

pub fn run() {
    derive_and_revoke();
    say!("rootsrv: caps: revoke removed the copies in both tables");
    errors();
    age_rule();
    say!("rootsrv: caps: bad calls refused, tables can't form a cycle");
    let [tables, spaces, threads] = quotas();
    say!("rootsrv: caps: quota stops at {tables} tables, {spaces} spaces, {threads} threads");
    cascade(threads);
    say!("rootsrv: caps: selftest ok");
}

/// `rootsrv=delete-self`: deleting the only capability to this thread ends
/// it, so this doesn't return.
pub fn delete_self() {
    say!("rootsrv: deleting the capability to this thread");
    let result = cap_delete(THREAD);
    say!("rootsrv: FAILED: still running after {result:?}");
}
