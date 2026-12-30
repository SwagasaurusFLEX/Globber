//! The close rule (`oracle::closed_at`) against a direct reading of SPEC 7.1, on random globs and SlotHashes contents.
//!
//! With GLOBBER_VECTORS set to a directory, every case is also written to `<dir>/close_rule.jsonl`, for the JavaScript
//! port (ui/test/math.test.mjs) and the Lean model behind the proofs (proofs/Parity.lean).

use anchor_lang::prelude::{AccountInfo, Pubkey};
use globber::oracle::{closed_at, flip_closes, SLOT_HASHES_ID};
use std::io::Write as _;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }
    fn bytes(&mut self) -> [u8; 32] {
        let mut b = [0; 32];
        b.chunks_mut(8).for_each(|c| c.copy_from_slice(&self.next().to_le_bytes()));
        b
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn close_rule() {
    let mut r = Rng(12);
    let mut out = std::env::var_os("GLOBBER_VECTORS").map(|d| {
        std::fs::create_dir_all(&d).unwrap();
        std::io::BufWriter::new(std::fs::File::create(std::path::Path::new(&d).join("close_rule.jsonl")).unwrap())
    });
    let (mut open, mut by_flip, mut forced) = (0, 0, 0);
    for i in 0..4_000 {
        let launch = Pubkey::new_from_array(r.bytes());
        let glob_id = r.next() >> r.range(0, 63);
        let open_slot = r.range(1_000, 1 << 40);
        // Mostly short globs; some as long as the opening glob may be. Zero lengths too, which the config forbids.
        let max = if i % 16 == 0 { r.range(0, 400) } else { r.range(0, 12) } as u16;
        let min = r.range(0, max as u64 + 1) as u16;
        let threshold = match r.next() % 6 { 0 => 0, 1 => u64::MAX, _ => u64::MAX / r.range(2, 60) };
        let now = open_slot + r.range(0, max as u64 + 4);
        let checked_to = if r.next() % 3 == 0 { r.range(open_slot, now) } else { 0 };
        // SlotHashes: newest first, some slots skipped, and sometimes only the newest few left.
        let keep = if r.next() % 4 == 0 { r.range(0, 8) } else { 512 };
        let slots: Vec<(u64, [u8; 32])> =
            (now.saturating_sub(keep).max(open_slot.saturating_sub(3))..now).rev().filter(|_| r.next() % 6 != 0).collect::<Vec<_>>()
                .into_iter().map(|s| (s, r.bytes())).collect();
        let mut data = (slots.len() as u64).to_le_bytes().to_vec();
        for (s, h) in &slots {
            data.extend(s.to_le_bytes());
            data.extend(h);
        }
        let mut lamports = 1;
        let owner = Pubkey::default();
        let info = AccountInfo::new(&SLOT_HASHES_ID, false, false, &mut lamports, &mut data, &owner, false);
        let got = closed_at(&info, &launch, glob_id, open_slot, min, max, threshold, checked_to, now).unwrap();

        let first = open_slot + (min.max(1) - 1) as u64;
        let last = open_slot + (max.max(min).max(1) - 1) as u64;
        let closes = |c: u64| slots.iter().any(|(s, h)| *s == c && flip_closes(h, &launch, glob_id, threshold));
        let want = (first.max(checked_to)..now).find(|&c| c <= last && (c == last || closes(c)));
        assert_eq!(got, want);
        match got {
            None => open += 1,
            Some(c) if c == last => forced += 1,
            Some(_) => by_flip += 1,
        }

        if let Some(w) = out.as_mut() {
            let rows: Vec<String> = slots.iter()
                .map(|(s, h)| format!(r#"["{s}","{}","{}"]"#, hex(h), flip_closes(h, &launch, glob_id, threshold) as u8)).collect();
            writeln!(
                w,
                r#"{{"k":"close","launch":"{}","glob_id":"{glob_id}","open":"{open_slot}","min":{min},"max":{max},"threshold":"{threshold}","checked_to":"{checked_to}","now":"{now}","slots":[{}],"out":"{}"}}"#,
                hex(launch.as_ref()), rows.join(","), got.map_or("none".into(), |c| c.to_string())
            )
            .unwrap();
        }
    }
    assert!(open > 300 && by_flip > 300 && forced > 300, "unbalanced cases: {open} open, {by_flip} by flip, {forced} forced");
}
