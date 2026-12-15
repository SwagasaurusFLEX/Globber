//! End-to-end tests of the compiled program in LiteSVM (SPEC v0.3: orders join whatever glob is open).
//!
//! The central one, `full_launch_vault_invariants`, asserts after EVERY transaction that:
//!   - the trading vault exactly equals curve reserves + open buy escrow + seller proceeds owed
//!     + buyer refunds owed + rounding dust (computed independently by the test model);
//!   - the fee vault exactly equals total fees charged - fees refunded - fees swept;
//!   - the curve-sale token vault and the curve state match the model.

mod common;
use common::*;
use globber_math::{ClearParams, Curve};
use solana_address::Address;
use solana_keypair::Keypair;
use solana_signer::Signer;
use std::collections::HashMap;

struct Run {
    env: Env,
    m: Model,
    keeper: Keypair,
    holdings: HashMap<usize, u64>,
    next_nonce: u64,
}

impl Run {
    fn new(cfg: Cfg, target: u64, band: u16) -> Run {
        Self::with_vesting(cfg, target, band, 0, 0, 0)
    }

    fn with_vesting(cfg: Cfg, target: u64, band: u16, alloc_bps: u16, cliff: u64, duration: u64) -> Run {
        Self::with_supply(cfg, target, band, alloc_bps, cliff, duration, 1_000_000_000 * 1_000_000)
    }

    fn with_supply(cfg: Cfg, target: u64, band: u16, alloc_bps: u16, cliff: u64, duration: u64, supply: u64) -> Run {
        let mut env = Env::new(cfg, 8);
        env.supply = supply;
        env.create_launch_vesting(target, band, alloc_bps, cliff, duration).unwrap();
        let l = env.launch_acc();
        let m = Model {
            q0: l.q0,
            curve: Some(Curve { quote: l.q0, base: l.t0 }),
            params: Some(ClearParams { graduation_quote: l.graduation_quote, band_bps: l.band_bps }),
            fee_bps: l.fee_bps,
            base_vault_initial: l.base_vault_amount,
            fees_charged: LAUNCH_FEE,
            ..Default::default()
        };
        let keeper = Keypair::new();
        env.svm.airdrop(&keeper.pubkey(), 10 * SOL).unwrap();
        let r = Run { env, m, keeper, holdings: HashMap::new(), next_nonce: 1 };
        assert_vaults(&r.env, &r.m, "create_launch");
        r
    }

    fn open_slot(&self) -> u64 {
        self.env.launch_acc().open_slot
    }

    /// Bring the model in line with any glob the program closed during the last transaction, and check
    /// the program's result (pending or recorded) against the model's own clearing.
    fn sync(&mut self) {
        let l = self.env.launch_acc();
        let open: Vec<u64> = self.m.open.keys().copied().collect();
        for id in open {
            let closed = id < l.open_glob_id || (id == l.open_glob_id && !l.open_live);
            if !closed {
                continue;
            }
            let got = if l.pending_live && l.pending.glob_id == id { Some(l.pending.clone()) } else { self.env.glob_acc(id) };
            let g = got.unwrap_or_else(|| panic!("glob {id} closed but neither pending nor recorded"));
            let c = self.m.settle(id).expect("non-empty glob");
            assert_eq!((g.price_num, g.price_den), (c.price_num, c.price_den), "price mismatch glob {id}");
            assert_eq!((g.buy_eff, g.sell_eff), (c.buy_eff, c.sell_eff));
        }
    }

    /// Place an order (no limit, no deadline, no inline recording). Returns the glob it joined.
    fn place(&mut self, user: usize, buy: bool, amount: u64, limit: Option<(u64, u64)>) -> Result<u64, String> {
        self.place_with(user, buy, amount, limit, None, None).map(|(g, _)| g)
    }

    /// Place an order with every option. Returns (glob joined, nonce).
    fn place_with(
        &mut self,
        user: usize,
        buy: bool,
        amount: u64,
        limit: Option<(u64, u64)>,
        deadline: Option<u64>,
        record: Option<u64>,
    ) -> Result<(u64, u64), String> {
        let u = self.env.users[user].insecure_clone();
        let nonce = self.next_nonce;
        self.next_nonce += 1;
        let side = if buy { Side::Buy } else { Side::Sell };
        let ix = self.env.ix_place(&u.pubkey(), nonce, &side, amount, limit, deadline, record);
        self.env.send(&[ix], &[&u])?;
        self.sync();
        let (gid, n) = self.env.order_acc(&u.pubkey(), nonce).expect("order account");
        assert_eq!(n, nonce);
        assert_eq!(gid, self.env.launch_acc().open_glob_id, "an order always joins the open glob");
        self.m.place(gid, user, nonce, buy, amount);
        if !buy {
            *self.holdings.get_mut(&user).unwrap() -= amount;
        }
        assert_vaults(&self.env, &self.m, &format!("place user {user} glob {gid}"));
        Ok((gid, nonce))
    }

    /// One `record_glob` by the keeper: the pending glob if any, else the open one.
    fn settle(&mut self) -> Result<(), String> {
        let l = self.env.launch_acc();
        let id = if l.pending_live { l.pending.glob_id } else { l.open_glob_id };
        let ix = self.env.ix_record(&self.keeper.pubkey(), id);
        let k = self.keeper.insecure_clone();
        self.env.send(&[ix], &[&k])?;
        self.sync();
        assert!(self.env.glob_acc(id).is_some(), "glob {id} recorded");
        assert_vaults(&self.env, &self.m, &format!("record glob {id}"));
        Ok(())
    }

    /// Record until nothing is pending and the open glob (if closed by now) is recorded too.
    fn flush(&mut self) {
        loop {
            let l = self.env.launch_acc();
            if l.pending_live {
                self.settle().unwrap();
                continue;
            }
            if l.open_live {
                match self.settle() {
                    Ok(()) => continue,
                    Err(e) if e.contains("GlobStillOpen") => {}
                    Err(e) => panic!("{e}"),
                }
            }
            break;
        }
    }

    fn recorder_of(&self, gid: u64) -> Address {
        self.env.glob_acc(gid).unwrap().recorder
    }

    /// The keeper delivers every closed order (recording its glob first if needed). Checks each owner
    /// receives exactly what the model says, and the recorder gets the glob's rent back at the end.
    fn claim_all(&mut self) {
        let globs: Vec<(u64, Vec<(usize, u64)>)> =
            self.m.settled.iter().map(|(id, (_, os))| (*id, os.iter().map(|o| (o.user, o.nonce)).collect())).collect();
        for (gid, orders) in globs {
            if self.env.glob_acc(gid).is_none() {
                let l = self.env.launch_acc();
                assert!(l.pending_live && l.pending.glob_id == gid, "glob {gid} closed but not pending or recorded");
                self.settle().unwrap();
            }
            let recorder = self.recorder_of(gid);
            let glob_rent = self.env.lamports(&self.env.glob(gid));
            let rec0 = self.env.lamports(&recorder);
            let mut recorder_gets = 0u64;
            for (user, nonce) in orders {
                let owner = self.env.users[user].pubkey();
                let ata = self.env.ata(&owner);
                let (lam0, tok0) = (self.env.lamports(&owner), self.env.token_balance(&ata));
                let order_rent = self.env.lamports(&self.env.order(&owner, nonce));
                let ix = self.env.ix_claim(&self.keeper.pubkey(), &owner, nonce, gid, &recorder);
                let k = self.keeper.insecure_clone();
                self.env.send(&[ix], &[&k]).unwrap();
                let last = self.m.settled.get(&gid).map(|(_, os)| os.len() == 1).unwrap();
                let (tokens, lamports) = self.m.claim(gid, nonce);
                *self.holdings.entry(user).or_default() += tokens;
                let mut expect_lam = lam0 + lamports + order_rent;
                if owner == recorder {
                    recorder_gets += lamports + order_rent;
                    if last {
                        expect_lam += glob_rent;
                    }
                }
                assert_eq!(self.env.lamports(&owner), expect_lam, "owner lamports, glob {gid} user {user}");
                assert_eq!(self.env.token_balance(&ata), tok0 + tokens, "owner tokens, glob {gid} user {user}");
                assert_vaults(&self.env, &self.m, &format!("claim glob {gid} user {user}"));
            }
            assert!(self.env.glob_acc(gid).is_none(), "glob {gid} should close after its last claim");
            // The recorder got the glob's rent back (the keeper as recorder pays no fee here: payer = keeper
            // is only charged by LiteSVM's fee, which is collected from the fee payer, already counted).
            if recorder != self.keeper.pubkey() {
                assert_eq!(self.env.lamports(&recorder), rec0 + recorder_gets + glob_rent, "recorder refund, glob {gid}");
            }
        }
    }

    /// Graduate into Raydium and check where every lamport and token went (SPEC 8.2).
    fn graduate(&mut self) {
        let l = self.env.launch_acc();
        let raise = l.curve_quote - l.q0;
        let keeper = self.keeper.insecure_clone();
        let k0 = self.env.lamports(&keeper.pubkey());
        let supply0 = self.env.mint_supply();
        let fee_rx0 = self.env.lamports(&create_pool_fee_receiver());
        let fv0 = self.env.rent_free(&self.env.fee_vault());
        let accrued0 = l.fees_accrued;
        let ix = self.env.ix_graduate(&keeper.pubkey());
        self.env.send(&[ix], &[&keeper]).unwrap();
        let g = self.env.launch_acc();
        assert_eq!(g.status, 2, "Graduated");
        assert_eq!(g.amm_pool, self.env.amm_pool());
        // Every lamport of the raise went into the pool, paid Raydium's create fee and rents, or is Globber's
        // 5% graduation cut, now earned in the fee vault (SPEC 15.6).
        let cut = cut_of(raise);
        assert!(cut > 0 && cut <= raise / 21 + 1, "cut {cut} of raise {raise}");
        assert_eq!(g.pool_quote_in + g.pool_costs + cut, raise);
        assert_eq!(self.env.rent_free(&self.env.fee_vault()), fv0 + cut);
        assert_eq!(g.fees_accrued, accrued0 + cut);
        self.m.fees_charged += cut;
        assert_eq!(self.env.lamports(&create_pool_fee_receiver()), fee_rx0 + 150_000_000, "0.15 SOL create fee");
        assert!(g.pool_costs < 200_000_000, "costs {} should be the fee plus ~0.04 SOL of rent", g.pool_costs);
        // The keeper fronted the temporary wSOL account's rent and got it back: it paid only the tx fee.
        assert_eq!(self.env.lamports(&keeper.pubkey()), k0 - 5_000);
        assert_eq!(self.env.lamports(&self.env.pool_authority()), 0, "nothing left with the pool creator");
        assert_eq!(self.env.lamports(&self.env.grad_wsol()), 0, "temporary wSOL account closed");
        // The pool holds exactly what we put in.
        assert_eq!(self.env.token_balance(&self.env.amm_vault(&native_mint())), g.pool_quote_in);
        assert_eq!(self.env.token_balance(&self.env.amm_vault(&self.env.mint)), g.pool_base_in);
        // It opens at the curve's final spot price: base_in = floor(quote_in * T' / Q').
        assert_eq!(g.pool_base_in as u128, g.pool_quote_in as u128 * l.curve_base as u128 / l.curve_quote as u128);
        // Every LP token we received is burned.
        assert_eq!(self.env.token_balance(&self.env.lp_token()), 0);
        assert_eq!(self.env.spl_mint_supply(&self.env.lp_mint()), 0, "LP supply after burn");
        // Burns: unused pool reserve + unsold curve tokens. The reserve's margin is ~0.1% (SPEC 8.3).
        let unsold = l.curve_base - (l.t0 - l.base_vault_amount);
        let pool_left = l.pool_reserve_amount - g.pool_base_in;
        assert_eq!(g.burned_at_graduation, pool_left + unsold);
        assert_eq!(self.env.token_balance(&self.env.pool_vault()), 0);
        assert_eq!(self.env.mint_supply(), supply0 - g.burned_at_graduation);
        // Unused reserve = the 0.1% margin plus the share matching Raydium's costs, which come out of
        // the raise (the pool gets raise - costs of quote, so it needs that much less base).
        let share = ((g.pool_costs + cut) as f64 / raise as f64) + 0.0011;
        assert!((pool_left as f64) <= l.pool_reserve_amount as f64 * share, "pool reserve leftover {pool_left} too large");
        self.m.graduated = true;
        self.m.base_burned += unsold;
        assert_vaults(&self.env, &self.m, "graduate");
        // A second graduation is impossible.
        let ix = self.env.ix_graduate(&keeper.pubkey());
        assert!(self.env.send(&[ix], &[&keeper]).unwrap_err().contains("NotGraduating"));
        println!(
            "graduated: raise {} lamports -> pool {} lamports + {} tokens; costs {}; burned {} tokens (pool reserve {} + unsold {})",
            raise, g.pool_quote_in, g.pool_base_in, g.pool_costs, g.burned_at_graduation, pool_left, unsold
        );
    }

    fn sweep(&mut self) {
        let accrued = self.env.launch_acc().fees_accrued;
        let ops0 = self.env.lamports(&self.env.ops);
        let ix = self.env.ix_sweep();
        let k = self.keeper.insecure_clone();
        self.env.send(&[ix], &[&k]).unwrap();
        self.m.fees_swept += accrued;
        assert_eq!(self.env.lamports(&self.env.ops), ops0 + accrued);
        assert_vaults(&self.env, &self.m, "sweep_fees");
    }
}

/// Tiny deterministic RNG for the random phase.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }
}

#[test]
fn full_launch_vault_invariants() {
    let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
    let open = r.open_slot(); // opening glob: closes at open + 24 (threshold MAX)

    // Opening glob: four buys. The creator gets no edge: there is no order in create_launch.
    r.env.goto(open + 1);
    r.place(0, true, SOL, None).unwrap();
    r.place(1, true, 2 * SOL, None).unwrap();
    r.place(2, true, 3 * SOL, None).unwrap();
    assert_eq!(r.place(2, true, SOL, None).unwrap(), 0); // a second order by the same user, same glob

    // After the opening glob closes, the next order closes it (and that sticks) and opens glob 1.
    r.env.goto(open + 30);
    assert_eq!(r.place(3, true, SOL, None).unwrap(), 1);
    let l = r.env.launch_acc();
    assert!(l.pending_live && l.pending.glob_id == 0 && l.pending.order_count == 4);
    r.claim_all();

    // Glob 1: user 0 sells half, user 4 buys. The keeper records it after it closes.
    let half = r.holdings[&0] / 2;
    r.place(0, false, half, None).unwrap();
    r.place(4, true, 5 * SOL, None).unwrap();
    assert!(r.settle().unwrap_err().contains("GlobStillOpen"));
    r.env.goto(r.env.slot() + 3);
    r.settle().unwrap();
    r.claim_all();
    r.sweep();

    // Random phase until the curve graduates.
    let mut rng = Rng(0x9e3779b97f4a7c15);
    let mut rounds = 0;
    while r.env.launch_acc().status == 0 {
        rounds += 1;
        assert!(rounds < 3_000, "never graduated");
        r.env.goto(r.env.slot() + rng.range(1, 4));
        for _ in 0..rng.range(1, 4) {
            let user = rng.range(0, 6) as usize;
            let held = r.holdings.get(&user).copied().unwrap_or(0);
            let res = if held > 0 && rng.next() % 3 == 0 {
                r.place(user, false, rng.range(held / 10 + 1, held), None)
            } else {
                r.place(user, true, rng.range(SOL / 10, 6 * SOL), None)
            };
            match res {
                Ok(_) => {}
                Err(e) if e.contains("NotCurvePhase") || e.contains("OrderTooSmall") => {}
                Err(e) => panic!("unexpected: {e}"),
            }
            if r.env.launch_acc().status != 0 {
                break;
            }
        }
        // Sometimes the keeper is slow: orders keep landing and closing globs on their own.
        if rng.next() % 3 != 0 {
            r.env.goto(r.env.slot() + 3);
            r.flush();
            r.claim_all();
        }
        if rounds % 7 == 0 && r.env.launch_acc().fees_accrued > 0 {
            r.sweep();
        }
    }
    r.env.goto(r.env.slot() + 3);
    r.flush();

    // Graduating: lands exactly on the target, no new orders, claims (with refunds) still work.
    let l = r.env.launch_acc();
    assert_eq!(l.status, 1);
    assert!(!l.open_live && !l.pending_live);
    assert_eq!(l.curve_quote, l.graduation_quote, "graduation glob must land exactly on the target");
    let u5 = r.env.users[5].insecure_clone();
    let ix = r.env.ix_place(&u5.pubkey(), 999_999, &Side::Buy, SOL, None, None, None);
    assert!(r.env.send(&[ix], &[&u5]).unwrap_err().contains("NotCurvePhase"));
    r.claim_all();
    r.sweep();
    assert_eq!(r.env.launch_acc().fees_reserved, 0, "every reserved fee is refunded or released once all claims are done");
    println!("graduated after {rounds} random rounds; trading vault dust = {} lamports", r.m.quote_dust);

    // Graduate into Raydium. Afterwards the trading vault holds only rounding dust.
    r.graduate();
    assert_eq!(r.env.rent_free(&r.env.quote_vault()), r.m.quote_dust);

    // The pool is a real Raydium pool: a holder sells into it.
    r.env.add_seconds(5);
    let seller = (0..7).max_by_key(|u| r.holdings.get(u).copied().unwrap_or(0)).unwrap();
    let amount = r.holdings[&seller] / 10;
    let u = r.env.users[seller].insecure_clone();
    let got = r.env.raydium_sell(&u, amount).unwrap();
    let g = r.env.launch_acc();
    // Constant product: about amount * quote_in / (base_in + amount), minus the 0.25% fee.
    let ideal = amount as u128 * g.pool_quote_in as u128 / (g.pool_base_in as u128 + amount as u128);
    assert!(got as u128 <= ideal && got as u128 * 1000 >= ideal * 996, "got {got}, ideal {ideal}");
    println!("sold {amount} tokens on Raydium for {got} lamports");
}

/// Supply is the creator's choice (1 token to 1 trillion tokens; 6 decimals). Both extremes run a random launch to
/// graduation with the vault invariants checked after every transaction, then sell into the Raydium pool.
#[test]
fn supply_extremes_launch_to_graduation() {
    for (name, supply) in [("1 token", 1_000_000u64), ("1 trillion tokens", 1_000_000_000_000 * 1_000_000)] {
        let mut r = Run::with_supply(Cfg::default(), 10 * SOL, 0, 1_000, CLIFF, 1_000, supply);
        let mut rng = Rng(0x2545f4914f6cdd1d);
        let mut rounds = 0;
        r.env.goto(r.open_slot() + 1);
        while r.env.launch_acc().status == 0 {
            rounds += 1;
            assert!(rounds < 3_000, "{name}: never graduated");
            r.env.goto(r.env.slot() + rng.range(1, 4));
            let user = rng.range(0, 6) as usize;
            let held = r.holdings.get(&user).copied().unwrap_or(0);
            let res = if held > 1 && rng.next() % 3 == 0 {
                r.place(user, false, rng.range(held / 10 + 1, held), None)
            } else {
                r.place(user, true, rng.range(SOL / 100, SOL), None)
            };
            match res {
                Ok(_) => {}
                Err(e) if e.contains("NotCurvePhase") || e.contains("OrderTooSmall") => {}
                Err(e) => panic!("{name}: unexpected: {e}"),
            }
            if rng.next() % 2 == 0 {
                r.env.goto(r.env.slot() + 3);
                r.flush();
                r.claim_all();
            }
        }
        r.env.goto(r.env.slot() + 3);
        r.flush();
        r.claim_all();
        let l = r.env.launch_acc();
        assert_eq!(l.curve_quote, l.graduation_quote, "{name}: graduation lands exactly on the target");
        r.graduate();
        assert_eq!(r.env.rent_free(&r.env.quote_vault()), r.m.quote_dust);
        r.env.add_seconds(5);
        let seller = (0..7).max_by_key(|u| r.holdings.get(u).copied().unwrap_or(0)).unwrap();
        let amount = r.holdings[&seller] / 10;
        let u = r.env.users[seller].insecure_clone();
        let got = r.env.raydium_sell(&u, amount).unwrap();
        let g = r.env.launch_acc();
        println!("{name}: graduated after {rounds} rounds; pool {} lamports + {} units; sold {amount} units for {got} lamports; dust {}",
            g.pool_quote_in, g.pool_base_in, r.m.quote_dust);
        assert!(got > 0);
    }
}

// ───────────── SPEC 14.9: orders never go stale ─────────────

#[test]
fn late_order_joins_the_next_glob_and_the_close_sticks() {
    let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
    let open = r.open_slot();
    r.env.goto(open + 1);
    r.place(0, true, 2 * SOL, None).unwrap();
    let curve0 = r.env.launch_acc().curve_quote;
    // Long after glob 0 closed, and nobody has touched it: a "late" order lands.
    r.env.goto(open + 60);
    assert_eq!(r.place(1, true, SOL, None).unwrap(), 1);
    let l = r.env.launch_acc();
    assert!(l.pending_live && l.pending.glob_id == 0, "glob 0 closed for good");
    assert!(l.curve_quote > curve0, "the curve moved at the close, inside the order's transaction");
    assert_eq!((l.open_glob_id, l.open_slot, l.open_order_count), (1, open + 60, 1));
    r.env.goto(r.env.slot() + 3);
    r.flush();
    r.claim_all();
}

#[test]
fn occupied_pending_slot_extends_the_open_glob() {
    let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
    let open = r.open_slot();
    r.env.goto(open + 1);
    r.place(0, true, 2 * SOL, None).unwrap();
    r.env.goto(open + 30);
    assert_eq!(r.place(1, true, SOL, None).unwrap(), 1); // glob 0 -> pending, not recorded
    // Glob 1 is long past its max length, but glob 0 still occupies the pending slot (keeper down).
    r.env.goto(open + 50);
    assert_eq!(r.place(2, true, SOL, None).unwrap(), 1, "joins glob 1, which simply runs long");
    let l = r.env.launch_acc();
    assert!(l.open_live && l.pending.glob_id == 0 && l.open_order_count == 2);
    // Recording glob 0 frees the slot; the same instruction closes glob 1 (at its own rule's slot).
    r.settle().unwrap();
    let l = r.env.launch_acc();
    assert!(l.pending_live && l.pending.glob_id == 1 && !l.open_live);
    assert_eq!(l.pending.close_slot, open + 31, "close slot = the rule's slot (normal glob closes at open + 1)");
    assert_eq!(l.pending.order_count, 2);
    r.flush();
    r.claim_all();
}

#[test]
fn inline_recording_and_wrong_accounts_are_ignored() {
    let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
    let open = r.open_slot();
    r.env.goto(open + 1);
    r.place(0, true, 2 * SOL, None).unwrap();
    r.place(1, true, SOL, None).unwrap();
    r.env.goto(open + 30);
    // A wrong glob account (a future id) is ignored: the order still lands, nothing is recorded.
    r.place_with(2, true, SOL, None, None, Some(7)).unwrap();
    assert!(r.env.launch_acc().pending_live);
    assert!(r.env.glob_acc(7).is_none() && r.env.glob_acc(0).is_none());
    // The right one: the order records glob 0 itself; user 3 fronts the rent and is the recorder.
    let u3 = r.env.users[3].pubkey();
    r.place_with(3, true, SOL, None, None, Some(0)).unwrap();
    assert!(!r.env.launch_acc().pending_live);
    assert_eq!(r.recorder_of(0), u3);
    // A record account that is already recorded is ignored too.
    r.place_with(4, true, SOL, None, None, Some(0)).unwrap();
    // claim_all checks user 3 gets the glob's rent back when the last order of glob 0 is delivered.
    r.claim_all();
    r.env.goto(r.env.slot() + 3);
    r.flush();
    r.claim_all();
}

#[test]
fn prefunded_glob_address_cannot_block_recording() {
    let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
    let open = r.open_slot();
    r.env.goto(open + 1);
    r.place(0, true, 2 * SOL, None).unwrap();
    // Griefing attempt: send lamports to glob 0's address before it is created.
    // (The smallest transfer the runtime accepts to an empty address is its rent-exempt minimum.)
    let g0 = r.env.glob(0);
    let min = r.env.svm.minimum_balance_for_rent_exemption(0);
    r.env.svm.airdrop(&g0, min).unwrap();
    r.env.goto(open + 30);
    r.settle().unwrap();
    r.claim_all();
}

#[test]
fn same_nonce_retry_cannot_double_place() {
    let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
    let open = r.open_slot();
    r.env.goto(open + 1);
    let (_, nonce) = r.place_with(0, true, 2 * SOL, None, None, None).unwrap();
    let u = r.env.users[0].insecure_clone();
    let ix = r.env.ix_place(&u.pubkey(), nonce, &Side::Buy, 2 * SOL, None, None, None);
    let e = r.env.send(&[ix], &[&u]).unwrap_err();
    assert!(e.contains("already in use"), "{e}");
    assert_vaults(&r.env, &r.m, "retry"); // escrow taken once
    assert_eq!(r.env.launch_acc().open_order_count, 1);
}

#[test]
fn failed_orders_leave_nothing_behind() {
    let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
    let open = r.open_slot();
    r.env.goto(open + 1);
    r.place(0, true, 20 * SOL, None).unwrap();
    let u = r.env.users[1].insecure_clone();
    let l = r.env.launch_acc();
    // Limit below the glob's price: rejected, and no order account exists afterwards.
    let ix = r.env.ix_place(&u.pubkey(), 500, &Side::Buy, SOL, Some((l.q0, l.t0)), None, None);
    assert!(r.env.send(&[ix], &[&u]).unwrap_err().contains("LimitExceeded"));
    assert!(r.env.order_acc(&u.pubkey(), 500).is_none());
    // Deadline already passed: rejected before anything else.
    let ix = r.env.ix_place(&u.pubkey(), 501, &Side::Buy, SOL, None, Some(r.env.slot() - 1), None);
    assert!(r.env.send(&[ix], &[&u]).unwrap_err().contains("DeadlinePassed"));
    assert!(r.env.order_acc(&u.pubkey(), 501).is_none());
    assert_vaults(&r.env, &r.m, "after failed orders");
    // A deadline in the future is fine.
    let d = r.env.slot() + 150;
    r.place_with(1, true, SOL, None, Some(d), None).unwrap();
}

#[test]
fn same_user_can_buy_and_sell_in_one_glob() {
    let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
    let open = r.open_slot();
    r.env.goto(open + 1);
    r.place(0, true, 3 * SOL, None).unwrap();
    r.env.goto(open + 30);
    r.place(1, true, SOL, None).unwrap();
    r.env.goto(r.env.slot() + 3);
    r.flush();
    r.claim_all();
    // Glob 2: user 0 buys twice and sells once, all in the same glob. Each order fills on its own.
    let held = r.holdings[&0];
    let (g1, _) = r.place_with(0, true, SOL, None, None, None).unwrap();
    let (g2, _) = r.place_with(0, false, held / 3, None, None, None).unwrap();
    let (g3, _) = r.place_with(0, true, 2 * SOL, None, None, None).unwrap();
    assert!(g1 == g2 && g2 == g3);
    r.env.goto(r.env.slot() + 3);
    r.flush();
    r.claim_all();
}

#[test]
fn claim_plus_order_in_one_transaction() {
    // SPEC 5.1 fallback with the keeper down: one transaction records the closed glob (inline),
    // places a new order, and delivers the previous one.
    let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
    let open = r.open_slot();
    r.env.goto(open + 1);
    let (_, n0) = r.place_with(0, true, 2 * SOL, None, None, None).unwrap();
    r.env.goto(open + 30);
    let u = r.env.users[0].insecure_clone();
    let place = r.env.ix_place(&u.pubkey(), 77, &Side::Buy, SOL, None, None, Some(0));
    let claim = r.env.ix_claim(&u.pubkey(), &u.pubkey(), n0, 0, &u.pubkey());
    r.env.send(&[place, claim], &[&u]).unwrap();
    assert!(r.env.token_balance(&r.env.ata(&u.pubkey())) > 0);
    assert_eq!(r.env.launch_acc().open_glob_id, 1);
    assert!(r.env.glob_acc(0).is_none(), "glob 0 recorded and already fully delivered");
}

#[test]
fn compute_units() {
    // Every instruction must stay far below the 1.4M CU transaction cap; place_order also bounds
    // how many orders one launch can take per block (SPEC T7).
    let cfg = Cfg { opening_threshold: 0x0444_4444_4444_4444, ..Cfg::default() }; // 1/60: long opening glob
    let mut r = Run::new(cfg, 85 * SOL, 0);
    let open = r.open_slot();
    let u0 = r.env.users[0].insecure_clone();
    let u1 = r.env.users[1].insecure_clone();
    r.env.goto(open + 1);
    let ix = r.env.ix_place(&u0.pubkey(), 1, &Side::Buy, SOL, None, None, None);
    let first = r.env.send_cu(&[ix], &[&u0]).unwrap(); // creates the token account
    let ix = r.env.ix_place(&u0.pubkey(), 2, &Side::Buy, SOL, Some((10 * SOL, 1)), Some(open + 500), None);
    let plain = r.env.send_cu(&[ix], &[&u0]).unwrap();
    // Worst case scan: nobody touched the opening glob, it is checked across up to ~125 slots at once.
    r.env.goto(open + 149);
    let ix = r.env.ix_place(&u1.pubkey(), 3, &Side::Buy, SOL, None, None, None);
    let scan = r.env.send_cu(&[ix], &[&u1]).unwrap();
    r.env.goto(open + 160);
    let l = r.env.launch_acc();
    let pend = if l.pending_live { l.pending.glob_id } else { l.open_glob_id };
    let ix = r.env.ix_place(&u0.pubkey(), 4, &Side::Buy, SOL, None, None, Some(pend));
    let rollover = r.env.send_cu(&[ix], &[&u0]).unwrap();
    r.env.goto(r.env.slot() + 3);
    let l = r.env.launch_acc();
    let id = if l.pending_live { l.pending.glob_id } else { l.open_glob_id };
    let k = r.keeper.insecure_clone();
    let ix = r.env.ix_record(&k.pubkey(), id);
    let record = r.env.send_cu(&[ix], &[&k]).unwrap();
    println!("CU: first order {first}, plain order with limit+deadline {plain}, order with long scan {scan}, order + close + inline record {rollover}, record_glob {record}");
    for cu in [first, plain, scan, rollover, record] {
        assert!(cu < 200_000, "{cu} CU");
    }
}

// ───────────── carried over from v0.2 ─────────────

#[test]
fn graduation_glob_refunds_and_fee_refunds() {
    // Small target so one glob crosses it with plenty left over.
    let mut r = Run::new(Cfg::default(), 10 * SOL, 0);
    let open = r.open_slot();
    r.env.goto(open + 1);
    r.place(0, true, 8 * SOL, None).unwrap();
    r.place(1, true, 12 * SOL, None).unwrap();
    r.env.goto(open + 30);
    r.settle().unwrap();
    let g = r.env.glob_acc(0).unwrap();
    assert_eq!(g.cap, 3, "graduation cap");
    assert!(g.buy_eff < g.buy_total);
    assert!(g.fee_refund_reserved > 0);
    assert_eq!(r.env.launch_acc().status, 1);
    // Graduate before anyone claims: claims (fills and refunds) keep working afterwards.
    r.graduate();
    r.claim_all();
    r.sweep();
    assert_eq!(r.env.launch_acc().fees_reserved, 0);
}

#[test]
fn graduate_only_when_graduating() {
    let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
    let k = r.keeper.insecure_clone();
    let ix = r.env.ix_graduate(&k.pubkey());
    assert!(r.env.send(&[ix], &[&k]).unwrap_err().contains("NotGraduating"));
    // A fake "Raydium" program cannot be substituted.
    let open = r.open_slot();
    r.env.goto(open + 1);
    r.place(0, true, 100 * SOL, None).unwrap();
    r.env.goto(open + 30);
    r.settle().unwrap();
    let mut ix = r.env.ix_graduate(&k.pubkey());
    let n = ix.accounts.len();
    ix.accounts[n - 1].pubkey = system_program();
    assert!(r.env.send(&[ix], &[&k]).is_err());
    let mut ix = r.env.ix_graduate(&k.pubkey());
    ix.accounts[9].pubkey = r.env.amm_pool(); // wrong AmmConfig
    assert!(r.env.send(&[ix], &[&k]).is_err());
    r.graduate();
}

#[test]
fn creator_vesting_after_graduation() {
    // 10% creator allocation, the minimum 3-day cliff, then linear over 1000 slots (SPEC 10).
    let mut r = Run::with_vesting(Cfg::default(), 10 * SOL, 0, 1_000, CLIFF, 1_000);
    let creator = r.env.creator.insecure_clone();
    let alloc = r.env.launch_acc().creator_alloc;
    assert_eq!(alloc, 100_000_000 * 1_000_000);
    assert_eq!(r.env.token_balance(&r.env.vesting_vault()), alloc);
    let ix = r.env.ix_claim_vested(&creator.pubkey());
    assert!(r.env.send(&[ix], &[&creator]).unwrap_err().contains("NotGraduated"));

    let open = r.open_slot();
    r.env.goto(open + 1);
    r.place(0, true, 15 * SOL, None).unwrap();
    r.env.goto(open + 30);
    r.settle().unwrap();
    r.graduate();
    let gs = r.env.launch_acc().graduated_slot;
    let ata = r.env.ata(&creator.pubkey());

    r.env.goto(gs + CLIFF - 1); // last slot of the cliff
    let ix = r.env.ix_claim_vested(&creator.pubkey());
    assert!(r.env.send(&[ix], &[&creator]).unwrap_err().contains("NothingVested"));

    r.env.goto(gs + CLIFF + 250); // a quarter of the way through
    let ix = r.env.ix_claim_vested(&creator.pubkey());
    r.env.send(&[ix], &[&creator]).unwrap();
    assert_eq!(r.env.token_balance(&ata), alloc / 4);

    // Someone else cannot claim it.
    let stranger = r.env.users[3].insecure_clone();
    let mut ix = r.env.ix_claim_vested(&stranger.pubkey());
    ix.accounts[4].pubkey = r.env.ata(&stranger.pubkey());
    assert!(r.env.send(&[ix], &[&stranger]).is_err());

    r.env.goto(gs + CLIFF + 1_000 + 7); // fully vested
    let ix = r.env.ix_claim_vested(&creator.pubkey());
    r.env.send(&[ix], &[&creator]).unwrap();
    assert_eq!(r.env.token_balance(&ata), alloc);
    assert_eq!(r.env.token_balance(&r.env.vesting_vault()), 0);
    assert_eq!(r.env.launch_acc().creator_claimed, alloc);
    let ix = r.env.ix_claim_vested(&creator.pubkey());
    assert!(r.env.send(&[ix], &[&creator]).unwrap_err().contains("NothingVested"));
    r.claim_all();
}

/// The minimum cliff on a creator allocation: 3 days of ~400 ms slots (SPEC 10).
const CLIFF: u64 = 648_000;

#[test]
fn graduation_target_minimum_is_7_sol() {
    let mut env = Env::new(Cfg::default(), 2);
    let err = env.create_launch(7 * SOL - 1, 0).unwrap_err();
    assert!(err.contains("GraduationTargetTooSmall"), "{err}");
    let err = env.create_launch(SOL, 0).unwrap_err();
    assert!(err.contains("GraduationTargetTooSmall"), "{err}");
    env.create_launch(7 * SOL, 0).unwrap();
}

#[test]
fn creator_allocation_needs_a_three_day_cliff() {
    let mut env = Env::new(Cfg::default(), 2);
    let err = env.create_launch_vesting(10 * SOL, 0, 1_000, CLIFF - 1, 1_000).unwrap_err();
    assert!(err.contains("VestCliffTooShort"), "{err}");
    env.create_launch_vesting(10 * SOL, 0, 1_000, CLIFF, 1_000).unwrap();
    // No allocation: no cliff needed.
    env.create_launch_vesting(10 * SOL, 0, 0, 0, 0).unwrap();
}

#[test]
fn creator_burns_allocation_before_and_after_claims() {
    let mut r = Run::with_vesting(Cfg::default(), 10 * SOL, 0, 1_000, CLIFF, 1_000);
    let creator = r.env.creator.insecure_clone();
    let alloc = r.env.launch_acc().creator_alloc;
    let supply = r.env.mint_supply();

    // Nobody else can burn it, and zero or more than the allocation is refused.
    let stranger = r.env.users[3].insecure_clone();
    let ix = r.env.ix_burn_allocation(&stranger.pubkey(), 1);
    assert!(r.env.send(&[ix], &[&stranger]).is_err());
    for bad in [0, alloc + 1] {
        let ix = r.env.ix_burn_allocation(&creator.pubkey(), bad);
        assert!(r.env.send(&[ix], &[&creator]).unwrap_err().contains("BadBurnAmount"));
    }

    // Before graduation, during the curve: burn 40%. Trading is untouched.
    let burn1 = alloc / 10 * 4;
    let ix = r.env.ix_burn_allocation(&creator.pubkey(), burn1);
    r.env.send(&[ix], &[&creator]).unwrap();
    assert_eq!(r.env.launch_acc().creator_alloc, alloc - burn1);
    assert_eq!(r.env.token_balance(&r.env.vesting_vault()), alloc - burn1);
    assert_eq!(r.env.mint_supply(), supply - burn1);

    let open = r.open_slot();
    r.env.goto(open + 1);
    r.place(0, true, 15 * SOL, None).unwrap();
    r.env.goto(open + 30);
    r.settle().unwrap();
    r.graduate();
    let gs = r.env.launch_acc().graduated_slot;
    let ata = r.env.ata(&creator.pubkey());
    let left = alloc - burn1;

    // Half vested: claim it.
    r.env.goto(gs + CLIFF + 500);
    let ix = r.env.ix_claim_vested(&creator.pubkey());
    r.env.send(&[ix], &[&creator]).unwrap();
    assert_eq!(r.env.token_balance(&ata), left / 2);

    // Burn half of what is still locked (a quarter of `left`). The schedule now runs over 3/4 of `left`,
    // so at 50% the vested amount (3/8 of `left`) is below what was claimed (1/2): nothing to claim yet.
    let burn2 = left / 4;
    let ix = r.env.ix_burn_allocation(&creator.pubkey(), burn2);
    r.env.send(&[ix], &[&creator]).unwrap();
    // A burn larger than what is left in the vault is refused.
    let ix = r.env.ix_burn_allocation(&creator.pubkey(), left / 4 + 1);
    assert!(r.env.send(&[ix], &[&creator]).unwrap_err().contains("BadBurnAmount"));
    let ix = r.env.ix_claim_vested(&creator.pubkey());
    assert!(r.env.send(&[ix], &[&creator]).unwrap_err().contains("NothingVested"));

    // Fully vested: the rest comes out, and everything adds up.
    r.env.goto(gs + CLIFF + 1_000 + 1);
    let ix = r.env.ix_claim_vested(&creator.pubkey());
    r.env.send(&[ix], &[&creator]).unwrap();
    assert_eq!(r.env.token_balance(&ata), alloc - burn1 - burn2);
    assert_eq!(r.env.token_balance(&r.env.vesting_vault()), 0);
    let l = r.env.launch_acc();
    assert_eq!(l.creator_alloc, alloc - burn1 - burn2);
    assert_eq!(l.creator_claimed, l.creator_alloc);
    assert_eq!(r.env.mint_supply(), supply - burn1 - burn2 - l.burned_at_graduation);
    // Nothing left to burn.
    let ix = r.env.ix_burn_allocation(&creator.pubkey(), 1);
    assert!(r.env.send(&[ix], &[&creator]).unwrap_err().contains("BadBurnAmount"));
    r.claim_all();
}

#[test]
fn band_caps_a_frenzy_glob() {
    let mut r = Run::new(Cfg::default(), 85 * SOL, 1_000);
    let open = r.open_slot();
    r.env.goto(open + 1);
    // ~116 SOL virtual quote: 30 SOL of buying would move the price far more than 10%.
    r.place(0, true, 15 * SOL, None).unwrap();
    r.place(1, true, 15 * SOL, None).unwrap();
    r.env.goto(open + 30);
    r.settle().unwrap();
    let g = r.env.glob_acc(0).unwrap();
    assert_eq!(g.cap, 1, "band cap on buys");
    assert!(g.buy_eff < g.buy_total);
    // Clearing price <= 1.1 x opening price: Pn * 10000 * T0 <= Q0 * 11000 * Pd.
    let l = r.env.launch_acc();
    assert!(g.price_num * 10_000 * l.t0 as u128 <= l.q0 as u128 * 11_000 * g.price_den);
    r.claim_all();
}

#[test]
fn limit_price_rejects_an_already_expensive_glob() {
    let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
    let open = r.open_slot();
    r.env.goto(open + 1);
    r.place(0, true, 20 * SOL, None).unwrap();
    let l = r.env.launch_acc();
    // Limit = the opening spot price Q0/T0: the glob is already well above it.
    let e = r.place(1, true, SOL, Some((l.q0, l.t0))).unwrap_err();
    assert!(e.contains("LimitExceeded"), "{e}");
    // A limit at 2x spot is fine.
    r.place(1, true, SOL, Some((2 * l.q0, l.t0))).unwrap();
}

/// Independent computation of a glob's close slot (SPEC 7.1).
fn expected_close(launch: &Address, glob_id: u64, open: u64, min: u64, max: u64, threshold: u64) -> u64 {
    let flips = |c: u64| {
        let h = sha(&[b"slot", &c.to_le_bytes()]);
        let x = sha(&[&h, launch.as_ref(), &glob_id.to_le_bytes()]);
        u64::from_le_bytes(x[0..8].try_into().unwrap()) < threshold
    };
    let last = open + max - 1;
    (open + min - 1..last).find(|&c| flips(c)).unwrap_or(last)
}

#[test]
fn random_opening_glob_close_rule_matches_spec() {
    // SPEC 14.8 (v0.3): min 25, then a per-slot flip with q = 1/60, max 150. Nobody knows the last safe slot.
    opening_glob_rule(25, 150);
}

#[test]
fn one_minute_opening_glob_close_rule() {
    // v0.4 devnet settings: at least 150 slots (~60 s), then q = 1/60 per slot, forced close at 400 (~2 min 40 s).
    opening_glob_rule(150, 400);
}

fn opening_glob_rule(min: u16, max: u16) {
    let threshold = u64::MAX / 60;
    let cfg = Cfg { opening_threshold: threshold, opening_glob_slots: min, opening_max_slots: max, ..Cfg::default() };
    let (min, max) = (min as u64, max as u64);
    let mut r = Run::new(cfg, 85 * SOL, 0);
    let open = r.open_slot();
    let launch = r.env.launch;
    let expected = expected_close(&launch, 0, open, min, max, threshold);
    println!("opening glob (min {min}, max {max}) closes at open + {}", expected - open);
    assert!(expected >= open + min - 1 && expected <= open + max - 1);
    // Orders at several slots before the close all join glob 0 (and advance the scan cache).
    let mut user = 0;
    for now in [open + 1, open + min - 1, (open + min - 1 + expected) / 2, expected] {
        if now > open + min - 1 || now == open + 1 {
            r.env.goto(now);
            assert_eq!(r.place(user % 7, true, SOL, None).unwrap(), 0, "still glob 0 at open + {}", now - open);
            user += 1;
        }
    }
    assert!(r.env.launch_acc().open_checked_to > open + min - 1 || expected <= open + min);
    r.env.goto(expected);
    assert!(r.settle().unwrap_err().contains("GlobStillOpen"), "closed too early");
    r.env.goto(expected + 1);
    r.settle().unwrap();
    assert_eq!(r.env.glob_acc(0).unwrap().close_slot, expected);
    r.claim_all();
}

#[test]
fn normal_glob_coin_flip_matches_spec() {
    // Normal globs: min 2, max 6, q = 1/2.
    let cfg = Cfg { close_threshold: 1 << 63, ..Cfg::default() };
    let mut r = Run::new(cfg, 85 * SOL, 0);
    let open = r.open_slot();
    r.env.goto(open + 1);
    r.place(0, true, SOL, None).unwrap();
    r.env.goto(open + 40);
    r.place(1, true, SOL, None).unwrap(); // closes glob 0, opens glob 1 at open + 40
    r.settle().unwrap(); // records glob 0
    let o1 = r.open_slot();
    let expected = expected_close(&r.env.launch, 1, o1, 2, 6, 1 << 63);
    for now in o1 + 1..=expected {
        r.env.goto(now);
        assert!(r.settle().unwrap_err().contains("GlobStillOpen"), "closed too early at {now}");
    }
    r.env.goto(expected + 1);
    r.settle().unwrap();
    assert_eq!(r.env.glob_acc(1).unwrap().close_slot, expected);
    r.claim_all();
}

#[test]
fn order_independence_on_chain() {
    // Same orders, two different arrival orders, two fresh chains: identical fills per user.
    let orders: Vec<(usize, u64)> = vec![(0, 3 * SOL), (1, 7 * SOL), (2, SOL), (3, 11 * SOL), (4, 2 * SOL)];
    let mut results = Vec::new();
    for perm in [vec![0, 1, 2, 3, 4], vec![4, 2, 0, 3, 1]] {
        let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
        let open = r.open_slot();
        r.env.goto(open + 1);
        for &i in &perm {
            r.place(orders[i].0, true, orders[i].1, None).unwrap();
        }
        r.env.goto(open + 30);
        r.settle().unwrap();
        r.claim_all();
        let got: Vec<u64> = (0..5).map(|u| r.holdings.get(&u).copied().unwrap_or(0)).collect();
        results.push(got);
    }
    assert_eq!(results[0], results[1]);
}

#[test]
fn claim_cannot_be_redirected() {
    let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
    let open = r.open_slot();
    r.env.goto(open + 1);
    let (_, nv) = r.place_with(0, true, 2 * SOL, None, None, None).unwrap();
    r.place(6, true, SOL, None).unwrap(); // gives the attacker (user 6) a token account
    r.env.goto(open + 30);
    r.settle().unwrap();
    let rec = r.recorder_of(0);
    let victim = r.env.users[0].pubkey();
    let attacker = r.env.users[6].insecure_clone();
    let mut ix = r.env.ix_claim(&attacker.pubkey(), &victim, nv, 0, &rec);
    ix.accounts[6].pubkey = r.env.ata(&attacker.pubkey()); // victim's tokens to the attacker's account
    assert!(r.env.send(&[ix], &[&attacker]).is_err());
    let mut ix = r.env.ix_claim(&attacker.pubkey(), &victim, nv, 0, &rec);
    ix.accounts[1].pubkey = attacker.pubkey(); // attacker as "owner" of the victim's order
    assert!(r.env.send(&[ix], &[&attacker]).is_err());
    let mut ix = r.env.ix_claim(&attacker.pubkey(), &victim, nv, 0, &attacker.pubkey());
    ix.accounts[10].pubkey = attacker.pubkey(); // attacker as the glob's rent recipient
    assert!(r.env.send(&[ix], &[&attacker]).is_err());
    r.claim_all(); // the honest delivery still works and pays the victim
}

#[test]
fn only_upgrade_authority_can_initialize_config() {
    let mut env = Env::new_with(Cfg::default(), 1, false);
    let stranger = env.users[0].insecure_clone();
    let mut ix = env.ix_initialize_config(&Cfg::default());
    ix.accounts[0].pubkey = stranger.pubkey();
    let e = env.send(&[ix], &[&stranger]).unwrap_err();
    assert!(e.contains("NotUpgradeAuthority"), "{e}");
    let ix = env.ix_initialize_config(&Cfg::default());
    let admin = env.admin.insecure_clone();
    env.send(&[ix], &[&admin]).unwrap();
}

#[test]
fn account_sizes_and_config_migration() {
    // The keeper filters accounts by these sizes (keeper/src/lib.rs).
    let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
    let len = |r: &Run, a: &Address| r.env.svm.get_account(a).unwrap().data.len();
    assert_eq!(len(&r, &r.env.config()), 121, "CONFIG_LEN");
    assert_eq!(len(&r, &r.env.launch), 484, "LAUNCH_LEN");
    let open = r.open_slot();
    r.env.goto(open + 1);
    let (_, n) = r.place_with(0, true, SOL, None, None, None).unwrap();
    assert_eq!(len(&r, &r.env.order(&r.env.users[0].pubkey(), n)), 106, "ORDER_LEN");
    r.env.goto(open + 30);
    r.settle().unwrap();
    assert_eq!(len(&r, &r.env.glob(0)), 202, "GLOB_LEN");

    // A v0.2 config account is the v0.3 one without its last 10 bytes (the two opening-glob fields).
    let mut env = Env::new(Cfg::default(), 1);
    let cfg_addr = env.config();
    let mut acc = env.svm.get_account(&cfg_addr).unwrap();
    acc.data.truncate(111);
    env.svm.set_account(cfg_addr, acc).unwrap();
    let mut ix = env.ix_initialize_config(&Cfg::default());
    ix.data[..8].copy_from_slice(&sha(&[b"global:migrate_config"])[..8]);
    ix.accounts = vec![
        solana_instruction::AccountMeta::new(env.admin.pubkey(), true),
        solana_instruction::AccountMeta::new(cfg_addr, false),
        solana_instruction::AccountMeta::new_readonly(system_program(), false),
    ];
    // Only the admin.
    let stranger = env.users[0].insecure_clone();
    let mut bad = ix.clone();
    bad.accounts[0].pubkey = stranger.pubkey();
    assert!(env.send(&[bad], &[&stranger]).unwrap_err().contains("NotUpgradeAuthority"));
    let admin = env.admin.insecure_clone();
    env.send(&[ix], &[&admin]).unwrap();
    assert_eq!(env.svm.get_account(&cfg_addr).unwrap().data.len(), 121);
    // Launches created after the migration get the opening-glob rule.
    env.create_launch(85 * SOL, 0).unwrap();
    let l = env.launch_acc();
    assert_eq!((l.open_min_slots, l.open_max_slots), (25, 150));
}

#[test]
fn launch_fee_is_charged_and_swept_to_ops() {
    let mut env = Env::new(Cfg::default(), 2);
    let c0 = env.lamports(&env.creator.pubkey());
    env.create_launch_vesting(10 * SOL, 0, 1_000, CLIFF, 1_000).unwrap();
    let c1 = env.lamports(&env.creator.pubkey());

    // The fee sits in the fee vault above rent, already earned.
    assert_eq!(env.rent_free(&env.fee_vault()), LAUNCH_FEE);
    let l = env.launch_acc();
    assert_eq!((l.fees_accrued, l.fees_reserved), (LAUNCH_FEE, 0));

    // The creator paid exactly: the fee + every new account's rent + signature fees.
    let created = [env.mint, env.launch, env.quote_vault(), env.fee_vault(), env.base_vault(), env.pool_vault(), env.vesting_vault()];
    let deposits: u64 = created.iter().map(|a| env.lamports(a)).sum();
    let sig_fees = c0 - c1 - deposits;
    assert!(sig_fees <= 20_000, "unexpected extra cost {sig_fees}");
    println!("launch cost: {} lamports = fee {} + rent {} + signatures {}", c0 - c1, LAUNCH_FEE, deposits - LAUNCH_FEE, sig_fees);

    // Anyone can sweep it to ops.
    let ops0 = env.lamports(&env.ops);
    let ix = env.ix_sweep();
    let u = env.users[0].insecure_clone();
    env.send(&[ix], &[&u]).unwrap();
    assert_eq!(env.lamports(&env.ops), ops0 + LAUNCH_FEE);
    assert_eq!(env.rent_free(&env.fee_vault()), 0);

    // A creator who can cover the rent but not the fee is refused, and nothing is created.
    let poor = Keypair::new();
    let rent_only = deposits - LAUNCH_FEE + 20_000;
    env.svm.set_account(poor.pubkey(), solana_account::Account { lamports: rent_only, ..Default::default() }).unwrap();
    env.creator = poor;
    assert!(env.create_launch_vesting(10 * SOL, 0, 1_000, CLIFF, 1_000).is_err());
    assert_eq!(env.lamports(&env.launch), 0);
}

#[test]
fn graduation_cut_keeps_the_full_pool_target() {
    for target in [7 * SOL, 20 * SOL, 7 * SOL + 123_456_789] {
        let mut r = Run::with_vesting(Cfg::default(), target, 0, 0, 0, 0);
        let l = r.env.launch_acc();
        // The curve raises the target plus 5%.
        assert_eq!(l.graduation_quote - l.q0, raise_for(target));
        let mut rng = Rng(0x9e3779b97f4a7c15);
        r.env.goto(r.open_slot() + 1);
        while r.env.launch_acc().status == 0 {
            r.env.goto(r.env.slot() + rng.range(1, 4));
            let _ = r.place(rng.range(0, 6) as usize, true, rng.range(SOL / 2, 2 * SOL), None); // late buys may be refused
            r.env.goto(r.env.slot() + 3);
            r.flush();
            r.claim_all();
        }
        r.env.goto(r.env.slot() + 3);
        r.flush();
        r.claim_all();
        let before = r.env.launch_acc();
        let raise = before.curve_quote - before.q0;
        assert_eq!(raise, raise_for(target));
        r.graduate();
        let g = r.env.launch_acc();
        // The pool's share is exactly the creator's target (Raydium's own costs come out of it, as before).
        assert_eq!(g.pool_quote_in + g.pool_costs, target, "pool share");
        let cut = raise - target;
        assert_eq!(cut, cut_of(raise));
        assert_eq!(g.fees_accrued, before.fees_accrued + cut);
        println!("target {} SOL: raise {} -> pool {} + Raydium costs {} + Globber cut {} lamports ({:.3}%)",
            target as f64 / SOL as f64, raise, g.pool_quote_in, g.pool_costs, cut, cut as f64 * 100.0 / target as f64);
        // And it's swept to ops with the launch fee and the trading fees.
        let ops0 = r.env.lamports(&r.env.ops);
        r.sweep();
        assert!(r.env.lamports(&r.env.ops) >= ops0 + cut + LAUNCH_FEE);
    }
}

/// Buy until the launch is Graduating and its last glob is claimed, ready for `graduate`.
fn run_to_graduating(target: u64) -> Run {
    let mut r = Run::with_vesting(Cfg::default(), target, 0, 0, 0, 0);
    let mut rng = Rng(0x2545f4914f6cdd1d);
    r.env.goto(r.open_slot() + 1);
    while r.env.launch_acc().status == 0 {
        r.env.goto(r.env.slot() + rng.range(1, 4));
        let _ = r.place(rng.range(0, 6) as usize, true, rng.range(SOL / 2, 2 * SOL), None);
        r.env.goto(r.env.slot() + 3);
        r.flush();
        r.claim_all();
    }
    r.env.goto(r.env.slot() + 3);
    r.flush();
    r.claim_all();
    r
}

#[test]
fn prefunded_grad_wsol_cannot_block_graduation() {
    // Griefing attempt: send lamports to the temporary wSOL account's predictable address before graduation.
    // Before the fix, create_account refused the address and the launch was stuck in Graduating forever.
    // An odd amount (not just the rent minimum) also checks the spare lamports end up somewhere sane.
    let mut r = run_to_graduating(7 * SOL);
    let wsol = r.env.grad_wsol();
    let gift = 1_234_567_891;
    r.env.svm.airdrop(&wsol, gift).unwrap();
    let keeper = r.keeper.insecure_clone();
    let k0 = r.env.lamports(&keeper.pubkey());
    let before = r.env.launch_acc();
    let raise = before.curve_quote - before.q0;
    let ix = r.env.ix_graduate(&keeper.pubkey());
    r.env.send(&[ix], &[&keeper]).unwrap();
    let g = r.env.launch_acc();
    assert_eq!(g.status, 2, "Graduated");
    // The pool is exactly as it would have been: the gift didn't leak into it.
    assert_eq!(g.pool_quote_in + g.pool_costs + cut_of(raise), raise);
    assert_eq!(r.env.token_balance(&r.env.amm_vault(&native_mint())), g.pool_quote_in);
    assert_eq!(r.env.lamports(&wsol), 0, "temporary wSOL account closed");
    assert_eq!(r.env.lamports(&r.env.pool_authority()), 0, "nothing left with the pool creator");
    // The gift went to whoever paid for graduation; the keeper paid only the tx fee otherwise.
    assert_eq!(r.env.lamports(&keeper.pubkey()), k0 - 5_000 + gift);
    r.m.fees_charged += cut_of(raise);
    r.claim_all();
}

#[test]
fn prefunding_every_graduation_address_cannot_block_it() {
    // Same attack on every address graduation creates: ours and Raydium's.
    let mut r = run_to_graduating(7 * SOL);
    let min = r.env.svm.minimum_balance_for_rent_exemption(0);
    let targets = [
        ("grad_wsol", r.env.grad_wsol()),
        ("amm_pool", r.env.amm_pool()),
        ("lp_mint", r.env.lp_mint()),
        ("lp_token", r.env.lp_token()),
        ("observation", r.env.observation()),
        ("vault wsol", r.env.amm_vault(&native_mint())),
        ("vault coin", r.env.amm_vault(&r.env.mint)),
    ];
    for (_, a) in &targets {
        r.env.svm.airdrop(a, min).unwrap();
    }
    let keeper = r.keeper.insecure_clone();
    let ix = r.env.ix_graduate(&keeper.pubkey());
    if let Err(e) = r.env.send(&[ix], &[&keeper]) {
        panic!("graduation blocked by pre-funded addresses: {e}");
    }
    assert_eq!(r.env.launch_acc().status, 2, "Graduated");
    assert_eq!(r.env.lamports(&r.env.grad_wsol()), 0);
    assert_eq!(r.env.lamports(&r.env.pool_authority()), 0, "pre-funded Raydium rent swept back to the vault");
}

// ───────────── reopen_curve: a launch stuck in Graduating reopens normal trading (SPEC 8.5) ─────────────

fn reopen(r: &mut Run) -> Result<(), String> {
    let k = r.keeper.insecure_clone();
    let ix = r.env.ix_reopen_curve();
    r.env.send(&[ix], &[&k])
}

fn try_graduate(r: &mut Run) -> Result<(), String> {
    let k = r.keeper.insecure_clone();
    let ix = r.env.ix_graduate(&k.pubkey());
    r.env.send(&[ix], &[&k])
}

/// One glob of sells only (the biggest holder sells a third), settled and claimed.
fn sell_glob(r: &mut Run) {
    let seller = (0..8).max_by_key(|u| r.holdings.get(u).copied().unwrap_or(0)).unwrap();
    let amount = r.holdings[&seller] / 3;
    assert!(amount > 0, "someone holds tokens");
    r.env.goto(r.env.slot() + 1);
    r.place(seller, false, amount, None).unwrap();
    r.env.goto(r.env.slot() + 40);
    r.flush();
    r.claim_all();
}

/// Trade both ways (mostly buys) until the launch reaches its target again; every step checks the vaults.
fn trade_until_graduating(r: &mut Run, seed: u64) {
    let mut rng = Rng(seed);
    let mut steps = 0;
    while r.env.launch_acc().status == 0 {
        steps += 1;
        assert!(steps < 500, "never reached the target again");
        r.env.goto(r.env.slot() + rng.range(1, 4));
        let user = rng.range(0, 6) as usize;
        let held = r.holdings.get(&user).copied().unwrap_or(0);
        if rng.range(0, 3) == 0 && held > 0 {
            let _ = r.place(user, false, held / 2, None);
        } else {
            let _ = r.place(user, true, rng.range(SOL / 2, 2 * SOL), None);
        }
        r.env.goto(r.env.slot() + 3);
        r.flush();
        r.claim_all();
    }
    r.env.goto(r.env.slot() + 3);
    r.flush();
    r.claim_all();
}

#[test]
fn stuck_graduation_reopens_trading_after_a_day() {
    let mut r = run_to_graduating(7 * SOL);
    let l = r.env.launch_acc();
    assert_eq!(l.status, 1, "Graduating");
    let gs = l.graduated_slot;
    assert!(gs > 0, "the slot it entered Graduating is stored");
    // Raydium turns pool creation off: graduate fails, and keeps failing.
    r.env.set_raydium_create_disabled(true);
    let e = try_graduate(&mut r).unwrap_err();
    assert!(e.contains("AmmCreateDisabled"), "{e}");
    assert_eq!(r.env.launch_acc().status, 1);
    // No trading while Graduating, and no reopening before a full day.
    let e = r.place(0, true, SOL, None).unwrap_err();
    assert!(e.contains("NotCurvePhase"), "{e}");
    r.env.goto(gs + REOPEN_AFTER_SLOTS - 1);
    let e = reopen(&mut r).unwrap_err();
    assert!(e.contains("ReopenTooEarly"), "{e}");
    assert_eq!(r.env.launch_acc().status, 1);
    // A day later anyone can reopen it. Nothing but the status changes.
    r.env.goto(gs + REOPEN_AFTER_SLOTS);
    let before = r.env.launch_acc();
    reopen(&mut r).unwrap();
    let l = r.env.launch_acc();
    assert_eq!(l.status, 0, "Curve again");
    assert_eq!((l.curve_quote, l.curve_base, l.fees_accrued, l.fees_reserved), (before.curve_quote, before.curve_base, before.fees_accrued, before.fees_reserved));
    assert_eq!(l.curve_quote, l.graduation_quote, "the curve sits exactly on the target");
    assert_vaults(&r.env, &r.m, "reopen");
    // Reopening twice is refused (it's not Graduating any more).
    assert!(reopen(&mut r).unwrap_err().contains("NotGraduating"));
    // Trading works both ways: sells move it below the target...
    sell_glob(&mut r);
    let l = r.env.launch_acc();
    assert_eq!(l.status, 0);
    assert!(l.curve_quote < l.graduation_quote);
    // ...and buys and sells take it back to the target, which restarts the timer.
    trade_until_graduating(&mut r, 0xd1b54a32d192ed03);
    let gs2 = r.env.launch_acc().graduated_slot;
    assert!(gs2 >= gs + REOPEN_AFTER_SLOTS, "timer restarted at {gs2}");
    // Raydium is back: graduation succeeds as usual, pool share exactly the target.
    r.env.set_raydium_create_disabled(false);
    r.graduate();
    let g = r.env.launch_acc();
    assert_eq!(g.pool_quote_in + g.pool_costs, 7 * SOL, "pool share");
    r.claim_all();
    assert!(reopen(&mut r).unwrap_err().contains("NotGraduating"), "a graduated launch can't reopen");
}

#[test]
fn second_failed_graduation_reopens_again() {
    let mut r = run_to_graduating(7 * SOL);
    let gs = r.env.launch_acc().graduated_slot;
    r.env.set_raydium_create_disabled(true);
    assert!(try_graduate(&mut r).is_err());
    r.env.goto(gs + REOPEN_AFTER_SLOTS);
    reopen(&mut r).unwrap();
    // Buys alone at the target: nothing fills, every buyer is refunded in full (checked by the model in
    // claim_all), and it's Graduating again with a fresh timer.
    let q = r.env.launch_acc().curve_quote;
    r.env.goto(r.env.slot() + 1);
    r.place(1, true, SOL, None).unwrap();
    r.place(2, true, 2 * SOL, None).unwrap();
    r.env.goto(r.env.slot() + 40);
    r.flush();
    r.claim_all();
    let l = r.env.launch_acc();
    assert_eq!(l.status, 1, "Graduating again");
    assert_eq!(l.curve_quote, q, "no buys filled");
    let gs2 = l.graduated_slot;
    assert!(gs2 > gs + REOPEN_AFTER_SLOTS);
    // Graduation fails again; the second timer runs from the second entry.
    assert!(try_graduate(&mut r).unwrap_err().contains("AmmCreateDisabled"));
    r.env.goto(gs2 + REOPEN_AFTER_SLOTS - 1);
    assert!(reopen(&mut r).unwrap_err().contains("ReopenTooEarly"));
    r.env.goto(gs2 + REOPEN_AFTER_SLOTS);
    reopen(&mut r).unwrap();
    assert_eq!(r.env.launch_acc().status, 0);
    // Then trading, the target again, and a working Raydium: it graduates.
    sell_glob(&mut r);
    trade_until_graduating(&mut r, 0x8cb92ba72f3d8dd7);
    r.env.set_raydium_create_disabled(false);
    r.graduate();
    r.claim_all();
}
