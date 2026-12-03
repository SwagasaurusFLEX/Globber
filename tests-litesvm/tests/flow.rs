//! End-to-end tests of the compiled program in LiteSVM.
//!
//! The central one, `full_launch_vault_invariants`, asserts after EVERY transaction that:
//!   - the trading vault exactly equals curve reserves + open buy escrow + seller proceeds owed
//!     + buyer refunds owed + rounding dust (computed independently by the test model);
//!   - the fee vault exactly equals total fees charged - fees refunded - fees swept;
//!   - the curve-sale token vault and the curve state match the model.

mod common;
use common::*;
use globber_math::{ClearParams, Curve};
use solana_keypair::Keypair;
use solana_signer::Signer;
use std::collections::HashMap;

struct Run {
    env: Env,
    m: Model,
    keeper: Keypair,
    holdings: HashMap<usize, u64>,
}

impl Run {
    fn new(cfg: Cfg, target: u64, band: u16) -> Run {
        Self::with_vesting(cfg, target, band, 0, 0, 0)
    }

    fn with_vesting(cfg: Cfg, target: u64, band: u16, alloc_bps: u16, cliff: u64, duration: u64) -> Run {
        let mut env = Env::new(cfg, 8);
        env.create_launch_vesting(target, band, alloc_bps, cliff, duration).unwrap();
        let l = env.launch_acc();
        let m = Model {
            q0: l.q0,
            curve: Some(Curve { quote: l.q0, base: l.t0 }),
            params: Some(ClearParams { graduation_quote: l.graduation_quote, band_bps: l.band_bps }),
            fee_bps: l.fee_bps,
            base_vault_initial: l.base_vault_amount,
            ..Default::default()
        };
        let keeper = Keypair::new();
        env.svm.airdrop(&keeper.pubkey(), 10 * SOL).unwrap();
        let r = Run { env, m, keeper, holdings: HashMap::new() };
        assert_vaults(&r.env, &r.m, "create_launch");
        r
    }

    /// Bring the model in line with any glob the program settled during the last transaction.
    fn sync(&mut self) {
        let open: Vec<u64> = self.m.open.keys().copied().collect();
        for id in open {
            if let Some(g) = self.env.glob_acc(id) {
                if g.settled {
                    if let Some(c) = self.m.settle(id) {
                        assert_eq!((g.price_num, g.price_den), (c.price_num, c.price_den), "price mismatch glob {id}");
                        assert_eq!((g.buy_eff, g.sell_eff), (c.buy_eff, c.sell_eff));
                    }
                }
            }
        }
    }

    /// Place an order into whichever glob is open, opening the next one if needed.
    fn place(&mut self, user: usize, buy: bool, amount: u64, limit: Option<(u64, u64)>) -> Result<u64, String> {
        let l = self.env.launch_acc();
        let u = self.env.users[user].insecure_clone();
        let side = if buy { Side::Buy } else { Side::Sell };
        let attempts: Vec<(u64, bool)> = if l.current_settled {
            vec![(l.current_glob_id + 1, false)]
        } else {
            vec![(l.current_glob_id, false), (l.current_glob_id + 1, true)]
        };
        let mut last = String::new();
        for (gid, prev) in attempts {
            let ix = self.env.ix_place(&u.pubkey(), gid, &side, amount, limit, prev);
            match self.env.send(&[ix], &[&u]) {
                Ok(()) => {
                    self.sync();
                    self.m.place(gid, user, buy, amount);
                    if !buy {
                        *self.holdings.get_mut(&user).unwrap() -= amount;
                    }
                    assert_vaults(&self.env, &self.m, &format!("place user {user} glob {gid}"));
                    return Ok(gid);
                }
                Err(e) if e.contains("StaleGlob") => last = e,
                Err(e) => return Err(e),
            }
        }
        Err(last)
    }

    fn settle(&mut self) -> Result<(), String> {
        let id = self.env.launch_acc().current_glob_id;
        let ix = self.env.ix_settle(id);
        let k = self.keeper.insecure_clone();
        self.env.send(&[ix], &[&k])?;
        self.sync();
        assert_vaults(&self.env, &self.m, &format!("settle glob {id}"));
        Ok(())
    }

    /// The keeper delivers every settled order. Checks each owner receives exactly what the model says.
    fn claim_all(&mut self) {
        let globs: Vec<(u64, Vec<usize>)> =
            self.m.settled.iter().map(|(id, (_, os))| (*id, os.iter().map(|o| o.user).collect())).collect();
        for (gid, users) in globs {
            let opener = self.opener_of(gid);
            for user in users {
                let owner = self.env.users[user].pubkey();
                let ata = self.env.ata(&owner);
                let (lam0, tok0) = (self.env.lamports(&owner), self.env.token_balance(&ata));
                let order_rent = self.env.lamports(&self.env.order(gid, &owner));
                let ix = self.env.ix_claim(&self.keeper.pubkey(), &owner, gid, &opener);
                let k = self.keeper.insecure_clone();
                let opener_is_owner = opener == owner;
                let glob_rent = self.env.lamports(&self.env.glob(gid));
                self.env.send(&[ix], &[&k]).unwrap();
                let last = self.m.settled.get(&gid).map(|(_, os)| os.len() == 1).unwrap();
                let (tokens, lamports) = self.m.claim(gid, user);
                *self.holdings.entry(user).or_default() += tokens;
                let mut expect_lam = lam0 + lamports + order_rent;
                if last && opener_is_owner {
                    expect_lam += glob_rent;
                }
                assert_eq!(self.env.lamports(&owner), expect_lam, "owner lamports, glob {gid} user {user}");
                assert_eq!(self.env.token_balance(&ata), tok0 + tokens, "owner tokens, glob {gid} user {user}");
                assert_vaults(&self.env, &self.m, &format!("claim glob {gid} user {user}"));
            }
            assert!(self.env.glob_acc(gid).is_none(), "glob {gid} should close after its last claim");
        }
    }

    fn opener_of(&self, gid: u64) -> solana_address::Address {
        let d = self.env.svm.get_account(&self.env.glob(gid)).unwrap().data;
        // opener follows: launch, 8 u64, fee_refund_reserved(u64), 2 u32, 2 u8, 2 u64, 2 u128, 2 u64
        let off = 8 + 32 + 8 * 7 + 4 * 2 + 2 + 8 * 2 + 16 * 2 + 8 * 2;
        solana_address::Address::try_from(&d[off..off + 32]).unwrap()
    }

    /// Graduate into Raydium and check where every lamport and token went (SPEC 8.2).
    fn graduate(&mut self) {
        let l = self.env.launch_acc();
        let raise = l.curve_quote - l.q0;
        let keeper = self.keeper.insecure_clone();
        let k0 = self.env.lamports(&keeper.pubkey());
        let supply0 = self.env.mint_supply();
        let fee_rx0 = self.env.lamports(&create_pool_fee_receiver());
        let ix = self.env.ix_graduate(&keeper.pubkey());
        self.env.send(&[ix], &[&keeper]).unwrap();
        let g = self.env.launch_acc();
        assert_eq!(g.status, 2, "Graduated");
        assert_eq!(g.amm_pool, self.env.amm_pool());
        // Every lamport of the raise went into the pool or paid Raydium's create fee and rents.
        assert_eq!(g.pool_quote_in + g.pool_costs, raise);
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
        let share = (g.pool_costs as f64 / raise as f64) + 0.0011;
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
    let open = r.env.launch_acc().current_open_slot; // opening glob: closes at open + 24

    // Opening glob: three buys. The creator gets no edge: there is no order in create_launch.
    r.env.goto(open + 1);
    r.place(0, true, SOL, None).unwrap();
    r.place(1, true, 2 * SOL, None).unwrap();
    r.place(2, true, 3 * SOL, None).unwrap();
    r.place(2, true, SOL, None).unwrap(); // top-up of the same order

    // A future glob id is rejected while glob 0 is open.
    let u3 = r.env.users[3].insecure_clone();
    let ix = r.env.ix_place(&u3.pubkey(), 1, &Side::Buy, SOL, None, true);
    assert!(r.env.send(&[ix], &[&u3]).unwrap_err().contains("StaleGlob"));

    // After the opening glob closes, a stale tag for glob 0 is rejected...
    r.env.goto(open + 30);
    let ix = r.env.ix_place(&u3.pubkey(), 0, &Side::Buy, SOL, None, false);
    assert!(r.env.send(&[ix], &[&u3]).unwrap_err().contains("StaleGlob"));
    // ...and the next order settles glob 0 lazily and opens glob 1.
    assert_eq!(r.place(3, true, SOL, None).unwrap(), 1);
    assert!(r.env.glob_acc(0).unwrap().settled);
    r.claim_all();

    // Glob 1: user 0 sells half, user 4 buys. The keeper settles it after it closes.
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
        r.env.goto(r.env.slot() + 3);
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
                Err(e) if e.contains("NotCurvePhase") || e.contains("SideMismatch") || e.contains("OrderTooSmall") => {}
                Err(e) => panic!("unexpected: {e}"),
            }
            if r.env.launch_acc().status != 0 {
                break;
            }
        }
        let l = r.env.launch_acc();
        if !l.current_settled {
            r.env.goto(r.env.slot() + 3);
            r.settle().unwrap();
        }
        r.claim_all();
        if rounds % 7 == 0 && r.env.launch_acc().fees_accrued > 0 {
            r.sweep();
        }
    }

    // Graduating: lands exactly on the target, no new orders, claims (with refunds) still work.
    let l = r.env.launch_acc();
    assert_eq!(l.status, 1);
    assert_eq!(l.curve_quote, l.graduation_quote, "graduation glob must land exactly on the target");
    let u5 = r.env.users[5].insecure_clone();
    let ix = r.env.ix_place(&u5.pubkey(), l.current_glob_id + 1, &Side::Buy, SOL, None, false);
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

#[test]
fn graduation_glob_refunds_and_fee_refunds() {
    // Small target so one glob crosses it with plenty left over.
    let mut r = Run::new(Cfg::default(), 10 * SOL, 0);
    let open = r.env.launch_acc().current_open_slot;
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
    let open = r.env.launch_acc().current_open_slot;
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
    // 10% creator allocation, cliff 100 slots, then linear over 1000 slots (SPEC 10).
    let mut r = Run::with_vesting(Cfg::default(), 10 * SOL, 0, 1_000, 100, 1_000);
    let creator = r.env.creator.insecure_clone();
    let alloc = r.env.launch_acc().creator_alloc;
    assert_eq!(alloc, 100_000_000 * 1_000_000);
    assert_eq!(r.env.token_balance(&r.env.vesting_vault()), alloc);
    let ix = r.env.ix_claim_vested(&creator.pubkey());
    assert!(r.env.send(&[ix], &[&creator]).unwrap_err().contains("NotGraduated"));

    let open = r.env.launch_acc().current_open_slot;
    r.env.goto(open + 1);
    r.place(0, true, 15 * SOL, None).unwrap();
    r.env.goto(open + 30);
    r.settle().unwrap();
    r.graduate();
    let gs = r.env.launch_acc().graduated_slot;
    let ata = r.env.ata(&creator.pubkey());

    r.env.goto(gs + 50); // inside the cliff
    let ix = r.env.ix_claim_vested(&creator.pubkey());
    assert!(r.env.send(&[ix], &[&creator]).unwrap_err().contains("NothingVested"));

    r.env.goto(gs + 100 + 250); // a quarter of the way through
    let ix = r.env.ix_claim_vested(&creator.pubkey());
    r.env.send(&[ix], &[&creator]).unwrap();
    assert_eq!(r.env.token_balance(&ata), alloc / 4);

    // Someone else cannot claim it.
    let stranger = r.env.users[3].insecure_clone();
    let mut ix = r.env.ix_claim_vested(&stranger.pubkey());
    ix.accounts[4].pubkey = r.env.ata(&stranger.pubkey());
    assert!(r.env.send(&[ix], &[&stranger]).is_err());

    r.env.goto(gs + 100 + 1_000 + 7); // fully vested
    let ix = r.env.ix_claim_vested(&creator.pubkey());
    r.env.send(&[ix], &[&creator]).unwrap();
    assert_eq!(r.env.token_balance(&ata), alloc);
    assert_eq!(r.env.token_balance(&r.env.vesting_vault()), 0);
    assert_eq!(r.env.launch_acc().creator_claimed, alloc);
    let ix = r.env.ix_claim_vested(&creator.pubkey());
    assert!(r.env.send(&[ix], &[&creator]).unwrap_err().contains("NothingVested"));
    r.claim_all();
}

#[test]
fn band_caps_a_frenzy_glob() {
    let mut r = Run::new(Cfg::default(), 85 * SOL, 1_000);
    let open = r.env.launch_acc().current_open_slot;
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
    let open = r.env.launch_acc().current_open_slot;
    r.env.goto(open + 1);
    r.place(0, true, 20 * SOL, None).unwrap();
    let l = r.env.launch_acc();
    // Limit = the opening spot price Q0/T0: the glob is already well above it.
    let e = r.place(1, true, SOL, Some((l.q0, l.t0))).unwrap_err();
    assert!(e.contains("LimitExceeded"), "{e}");
    // A limit at 2x spot is fine.
    r.place(1, true, SOL, Some((2 * l.q0, l.t0))).unwrap();
}

#[test]
fn coin_flip_close_rule_matches_spec() {
    // q = 1/2, opening glob 25 slots, max = 25 + (6 - 2) = 29.
    let cfg = Cfg { close_threshold: 1 << 63, ..Cfg::default() };
    let mut r = Run::new(cfg, 85 * SOL, 0);
    let open = r.env.launch_acc().current_open_slot;
    r.env.goto(open + 1);
    r.place(0, true, SOL, None).unwrap();
    // Independent computation of the close slot (SPEC 7.1).
    let launch = r.env.launch;
    let flips = |c: u64| {
        let h = sha(&[b"slot", &c.to_le_bytes()]);
        let x = sha(&[&h, launch.as_ref(), &0u64.to_le_bytes()]);
        u64::from_le_bytes(x[0..8].try_into().unwrap()) < (1 << 63)
    };
    let last = open + 28;
    let expected = (open + 24..last).find(|&c| flips(c)).unwrap_or(last);
    for now in open + 24..=expected {
        r.env.goto(now);
        assert!(r.settle().unwrap_err().contains("GlobStillOpen"), "closed too early at {now}");
    }
    r.env.goto(expected + 1);
    r.settle().unwrap();
    assert_eq!(r.env.glob_acc(0).unwrap().close_slot, expected);
}

#[test]
fn order_independence_on_chain() {
    // Same orders, two different arrival orders, two fresh chains: identical fills per user.
    let orders: Vec<(usize, u64)> = vec![(0, 3 * SOL), (1, 7 * SOL), (2, SOL), (3, 11 * SOL), (4, 2 * SOL)];
    let mut results = Vec::new();
    for perm in [vec![0, 1, 2, 3, 4], vec![4, 2, 0, 3, 1]] {
        let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
        let open = r.env.launch_acc().current_open_slot;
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
    let open = r.env.launch_acc().current_open_slot;
    r.env.goto(open + 1);
    r.place(0, true, 2 * SOL, None).unwrap();
    r.place(6, true, SOL, None).unwrap(); // gives the attacker (user 6) a token account
    r.env.goto(open + 30);
    r.settle().unwrap();
    let victim = r.env.users[0].pubkey();
    let attacker = r.env.users[6].insecure_clone();
    let mut ix = r.env.ix_claim(&attacker.pubkey(), &victim, 0, &r.env.creator.pubkey());
    ix.accounts[6].pubkey = r.env.ata(&attacker.pubkey()); // victim's tokens to the attacker's account
    assert!(r.env.send(&[ix], &[&attacker]).is_err());
    let mut ix = r.env.ix_claim(&attacker.pubkey(), &victim, 0, &r.env.creator.pubkey());
    ix.accounts[1].pubkey = attacker.pubkey(); // attacker as "owner" of the victim's order
    ix.accounts[5].pubkey = r.env.order(0, &victim);
    assert!(r.env.send(&[ix], &[&attacker]).is_err());
    r.claim_all(); // the honest delivery still works and pays the victim
}

#[test]
fn claim_plus_order_in_one_transaction() {
    // SPEC 5.1 fallback: claim your previous order and place a new one in the same transaction.
    let mut r = Run::new(Cfg::default(), 85 * SOL, 0);
    let open = r.env.launch_acc().current_open_slot;
    r.env.goto(open + 1);
    r.place(0, true, 2 * SOL, None).unwrap();
    r.env.goto(open + 30);
    let u = r.env.users[0].insecure_clone();
    let claim = r.env.ix_claim(&u.pubkey(), &u.pubkey(), 0, &r.env.creator.pubkey());
    let place = r.env.ix_place(&u.pubkey(), 1, &Side::Buy, SOL, None, false);
    // The claim settles glob 0 lazily, then the order opens glob 1.
    r.env.send(&[claim, place], &[&u]).unwrap();
    assert!(r.env.token_balance(&r.env.ata(&u.pubkey())) > 0);
    assert_eq!(r.env.launch_acc().current_glob_id, 1);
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
