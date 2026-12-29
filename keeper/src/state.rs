//! The keeper's in-memory copy of the program's accounts, fed by subscriptions and corrected by a slow full
//! resync. Pure bookkeeping (no network), so the ordering rules can be tested directly.
//!
//! Every entry remembers the slot it was seen at, and an older view never replaces a newer one. The account
//! stream doesn't report accounts being CLOSED, so delivered orders are removed on the program's `Claimed`
//! event, and anything the stream missed is removed by the resync.

use globber_keeper::*;
use solana_pubkey::Pubkey;
use std::collections::{BTreeMap, HashMap, HashSet};

pub struct Seen<T> {
    pub slot: u64,
    data: Vec<u8>,
    pub view: T,
}

#[derive(Default)]
pub struct State {
    pub launches: BTreeMap<Pubkey, Seen<LaunchFull>>,
    pub orders: BTreeMap<Pubkey, Seen<OrderView>>,
    /// By (launch, glob id). A glob's account exists only once it is recorded.
    pub globs: BTreeMap<(Pubkey, u64), Seen<GlobView>>,
    /// Delivered order -> slot of its claim, so a late "order created" update can't bring it back.
    claimed: HashMap<Pubkey, u64>,
}

/// Slots a delivered order is remembered.
const REMEMBER_CLAIMED: u64 = 1_000;

fn upsert<K: Ord, T>(map: &mut BTreeMap<K, Seen<T>>, key: K, data: &[u8], slot: u64, parse: fn(&[u8]) -> T) -> bool {
    if let Some(s) = map.get_mut(&key) {
        if slot < s.slot {
            return false;
        }
        if s.data == data {
            s.slot = slot;
            return false;
        }
    }
    map.insert(key, Seen { slot, data: data.to_vec(), view: parse(data) });
    true
}

fn is(data: &[u8], name: &str, len: usize) -> bool {
    data.len() == len && data[..8] == acc_disc(name)
}

fn glob_key(data: &[u8]) -> (Pubkey, u64) {
    let mut c = Cur::new(data);
    (c.key(), c.u64())
}

impl State {
    /// One account as of `slot`. Returns whether it changed anything. Other accounts of the program (config,
    /// vaults, layouts older than v0.3) are ignored.
    pub fn apply(&mut self, key: Pubkey, data: &[u8], slot: u64) -> bool {
        if is(data, "Launch", LAUNCH_LEN) {
            upsert(&mut self.launches, key, data, slot, parse_launch_full)
        } else if is(data, "Order", ORDER_LEN) {
            if self.claimed.get(&key).is_some_and(|c| slot <= *c) {
                return false;
            }
            upsert(&mut self.orders, key, data, slot, parse_order)
        } else if is(data, "Glob", GLOB_LEN) {
            upsert(&mut self.globs, glob_key(data), data, slot, parse_glob)
        } else {
            false
        }
    }

    /// An order was delivered (its account closed) in `slot`.
    pub fn claimed(&mut self, order: Pubkey, slot: u64) {
        if self.orders.get(&order).is_some_and(|o| o.slot <= slot) {
            self.orders.remove(&order);
        }
        self.claimed.insert(order, slot);
    }

    /// Replace the view with a full snapshot taken at `slot` or later. Entries seen after `slot` are kept.
    /// Returns the accounts it had to correct: if the stream is healthy, their updates are only in flight.
    pub fn resync(&mut self, accounts: &[(Pubkey, Vec<u8>)], slot: u64) -> Vec<Pubkey> {
        self.claimed.retain(|_, s| *s + REMEMBER_CLAIMED > slot);
        let present: HashSet<Pubkey> = accounts.iter().map(|(k, _)| *k).collect();
        let present_globs: HashSet<(Pubkey, u64)> =
            accounts.iter().filter(|(_, d)| is(d, "Glob", GLOB_LEN)).map(|(_, d)| glob_key(d)).collect();
        let mut fixed: Vec<Pubkey> =
            accounts.iter().filter(|(k, d)| self.apply(*k, d, slot)).map(|(k, _)| *k).collect();
        self.orders.retain(|k, o| {
            let keep = o.slot > slot || present.contains(k);
            if !keep {
                fixed.push(*k);
            }
            keep
        });
        self.launches.retain(|k, l| l.slot > slot || present.contains(k));
        // Not counted as corrections: a glob's account closes with its last claim, and nothing announces it.
        self.globs.retain(|k, g| g.slot > slot || present_globs.contains(k));
        fixed
    }
}

/// The glob `record_glob` should name now, if any: the pending one, else the open one once it can have closed.
/// An empty opening glob has nothing to record (the program refuses), however long it runs.
pub fn record_due(l: &LaunchFull, slot: u64) -> Option<u64> {
    if l.status > 1 {
        None
    } else if l.pending_live {
        Some(l.pending.glob_id)
    } else if l.open_live && l.open_order_count > 0 && slot >= l.open_slot + l.open_min_slots as u64 {
        Some(l.open_glob_id)
    } else {
        None
    }
}

/// Orders delivered by a successful transaction, from its logs. Only events the Globber program itself emitted
/// count: another program in the same transaction could print an identical line.
pub fn claimed_orders(logs: &[String]) -> Vec<Pubkey> {
    let (us, disc) = (PROGRAM_ID.to_string(), event_disc("Claimed"));
    let mut stack: Vec<&str> = vec![];
    let mut out = vec![];
    for line in logs {
        let Some(rest) = line.strip_prefix("Program ") else { continue };
        if let Some(b64) = rest.strip_prefix("data: ") {
            if stack.last() != Some(&us.as_str()) {
                continue;
            }
            if let Some(d) = base64_decode(b64.trim()).filter(|d| d.len() >= 8 + 32 + 8 + 32 + 8 && d[..8] == disc) {
                let mut c = Cur::new(&d);
                let (launch, _glob, owner, nonce) = (c.key(), c.u64(), c.key(), c.u64());
                out.push(order_pda(&launch, &owner, nonce));
            }
            continue;
        }
        let mut words = rest.split(' ');
        let (id, what) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
        match what {
            "invoke" => stack.push(id),
            "success" | "failed:" if stack.last() == Some(&id) => {
                stack.pop();
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> Pubkey {
        Pubkey::new_from_array([n; 32])
    }
    fn order(launch: Pubkey, glob: u64, owner: Pubkey, nonce: u64) -> Vec<u8> {
        let mut d = acc_disc("Order").to_vec();
        d.extend(launch.as_ref());
        d.extend(glob.to_le_bytes());
        d.extend(owner.as_ref());
        d.extend(nonce.to_le_bytes());
        d.resize(ORDER_LEN, 0);
        d
    }
    fn launch(tag: u8) -> Vec<u8> {
        let mut d = acc_disc("Launch").to_vec();
        d.resize(LAUNCH_LEN, 0);
        d[8] = tag;
        d
    }
    fn glob(launch: Pubkey, id: u64) -> Vec<u8> {
        let mut d = acc_disc("Glob").to_vec();
        d.extend(launch.as_ref());
        d.extend(id.to_le_bytes());
        d.resize(GLOB_LEN, 0);
        d
    }
    fn b64(d: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        d.chunks(3)
            .map(|c| {
                let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
                (0..4).map(|i| if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' }).collect::<String>()
            })
            .collect()
    }
    fn claimed_event(launch: Pubkey, owner: Pubkey, nonce: u64) -> String {
        let mut d = event_disc("Claimed").to_vec();
        d.extend(launch.as_ref());
        d.extend(7u64.to_le_bytes());
        d.extend(owner.as_ref());
        d.extend(nonce.to_le_bytes());
        d.extend([0u8; 24]);
        format!("Program data: {}", b64(&d))
    }

    #[test]
    fn older_update_never_replaces_newer() {
        let mut s = State::default();
        assert!(s.apply(key(1), &launch(2), 100));
        assert!(!s.apply(key(1), &launch(1), 99));
        assert_eq!(s.launches[&key(1)].view.mint.as_ref()[0], 2);
        assert!(s.apply(key(1), &launch(3), 101));
    }

    #[test]
    fn claimed_order_is_gone_and_stays_gone() {
        let mut s = State::default();
        let o = order(key(1), 7, key(2), 5);
        s.apply(key(9), &o, 100);
        s.claimed(key(9), 110);
        assert!(s.orders.is_empty());
        // Its creation arriving late, on the other socket, or in a snapshot from before the claim.
        assert!(!s.apply(key(9), &o, 100));
        assert!(s.resync(&[(key(9), o.clone())], 105).is_empty());
        assert!(s.orders.is_empty());
        // The same address used again later is a new order.
        assert!(s.apply(key(9), &o, 111));
    }

    #[test]
    fn resync_repairs_what_the_stream_missed() {
        let mut s = State::default();
        s.apply(key(1), &launch(1), 100);
        s.apply(key(8), &order(key(1), 1, key(2), 1), 100); // delivered, event missed
        s.apply(key(7), &order(key(1), 3, key(2), 3), 205); // newer than the snapshot
        s.apply(key(6), &glob(key(1), 1), 100); // closed: normal, not a correction
        let new = order(key(1), 2, key(2), 2);
        let mut fixed = s.resync(&[(key(1), launch(4)), (key(9), new)], 200);
        fixed.sort();
        assert_eq!(fixed, vec![key(1), key(8), key(9)]);
        assert_eq!(s.orders.keys().copied().collect::<Vec<_>>(), vec![key(7), key(9)]);
        assert!(s.globs.is_empty());
    }

    #[test]
    fn healthy_resync_corrects_nothing() {
        let mut s = State::default();
        let all = [(key(1), launch(1)), (key(8), order(key(1), 1, key(2), 1)), (key(6), glob(key(1), 1))];
        for (k, d) in &all {
            s.apply(*k, d, 100);
        }
        assert!(s.resync(&all, 200).is_empty());
        assert_eq!((s.launches.len(), s.orders.len(), s.globs.len()), (1, 1, 1));
    }

    #[test]
    fn claimed_events_only_from_our_program() {
        let (l, o) = (key(1), key(2));
        let us = PROGRAM_ID.to_string();
        let ev = claimed_event(l, o, 5);
        let ours: Vec<String> = vec![
            format!("Program {us} invoke [1]"),
            "Program log: Instruction: Claim".into(),
            format!("Program {TOKEN_2022} invoke [2]"),
            format!("Program {TOKEN_2022} consumed 100 of 200 compute units"),
            format!("Program {TOKEN_2022} success"),
            ev.clone(),
            format!("Program {us} success"),
        ];
        assert_eq!(claimed_orders(&ours), vec![order_pda(&l, &o, 5)]);
        let fake: Vec<String> = vec![
            format!("Program {us} invoke [1]"),
            format!("Program {us} success"),
            format!("Program {SYSTEM_PROGRAM} invoke [1]"),
            ev,
            format!("Program {SYSTEM_PROGRAM} success"),
        ];
        assert!(claimed_orders(&fake).is_empty());
    }

    #[test]
    fn record_is_due_only_when_it_can_succeed() {
        let mut l = parse_launch_full(&launch(1));
        (l.open_live, l.open_glob_id, l.open_slot, l.open_min_slots) = (true, 4, 100, 2);
        assert_eq!(record_due(&l, 500), None); // empty
        l.open_order_count = 1;
        assert_eq!(record_due(&l, 101), None);
        assert_eq!(record_due(&l, 102), Some(4));
        (l.pending_live, l.pending.glob_id) = (true, 3);
        assert_eq!(record_due(&l, 101), Some(3));
        l.status = 2;
        assert_eq!(record_due(&l, 500), None);
    }
}
