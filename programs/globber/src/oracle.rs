//! When does a glob close? (SPEC.md section 7)
//!
//! v1 source: the SlotHashes sysvar. The `CloseOracle` seam is this module's single entry point,
//! `closed_at`, so a future source (e.g. an Ooze beacon, SPEC 7.5) can be added without touching
//! clearing or accounts.

use anchor_lang::prelude::*;

use crate::errors::GlobberError;

/// SlotHashes sysvar address.
pub const SLOT_HASHES_ID: Pubkey = pubkey!("SysvarS1otHashes111111111111111111111111111");

const ENTRY_LEN: usize = 8 + 32;

/// Look up a slot's hash in raw SlotHashes data (u64 count, then (slot, hash) pairs, newest first).
/// Binary search: the entries are sorted by slot, descending. A skipped slot has no entry.
fn slot_hash(data: &[u8], slot: u64) -> Option<[u8; 32]> {
    if data.len() < 8 {
        return None;
    }
    let n = (u64::from_le_bytes(data[0..8].try_into().ok()?) as usize).min((data.len() - 8) / ENTRY_LEN);
    let slot_at = |i: usize| u64::from_le_bytes(data[8 + i * ENTRY_LEN..16 + i * ENTRY_LEN].try_into().unwrap());
    let (mut lo, mut hi) = (0usize, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let s = slot_at(mid);
        if s == slot {
            let off = 8 + mid * ENTRY_LEN + 8;
            let mut h = [0u8; 32];
            h.copy_from_slice(&data[off..off + 32]);
            return Some(h);
        }
        if s > slot {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    None
}

/// The coin flip for one slot: sha256(slot_hash ‖ launch ‖ glob_id) as u64 < threshold.
pub fn flip_closes(hash: &[u8; 32], launch: &Pubkey, glob_id: u64, threshold: u64) -> bool {
    let h = solana_sha256_hasher::hashv(&[hash, launch.as_ref(), &glob_id.to_le_bytes()]);
    let x = u64::from_le_bytes(h.to_bytes()[0..8].try_into().unwrap());
    x < threshold
}

/// Has the glob that opened at `open_slot` closed before `now`? Returns the close slot if so.
///
/// Rule (SPEC 7.1): the first non-skipped slot c in [open + min - 1, open + max - 2] whose flip
/// says "close", otherwise the forced close at open + max - 1. Only slots < now are decidable
/// (a slot's hash exists from the next slot on). Slots below `checked_to` were already checked by an
/// earlier call and did not close, so the scan starts there.
pub fn closed_at(
    slot_hashes: &AccountInfo,
    launch: &Pubkey,
    glob_id: u64,
    open_slot: u64,
    min_slots: u16,
    max_slots: u16,
    threshold: u64,
    checked_to: u64,
    now: u64,
) -> Result<Option<u64>> {
    require_keys_eq!(*slot_hashes.key, SLOT_HASHES_ID, GlobberError::BadSlotHashes);
    let first = open_slot + min_slots.max(1) as u64 - 1;
    let last = open_slot + max_slots.max(min_slots).max(1) as u64 - 1;
    let start = first.max(checked_to);
    if now <= start {
        return Ok(None);
    }
    let data = slot_hashes.try_borrow_data()?;
    let mut c = start;
    while c < now && c <= last {
        if c == last {
            return Ok(Some(last));
        }
        if let Some(h) = slot_hash(&data, c) {
            if flip_closes(&h, launch, glob_id, threshold) {
                return Ok(Some(c));
            }
        }
        c += 1;
    }
    Ok(None)
}
