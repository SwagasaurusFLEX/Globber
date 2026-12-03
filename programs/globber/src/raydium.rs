//! Raydium CPMM (constant-product AMM) addresses and the one instruction Globber calls (SPEC 8).
//!
//! The CPI is hand-encoded instead of depending on Raydium's crate: it is one instruction with three
//! u64 arguments, and this keeps Raydium's dependency tree out of our build. Account order follows
//! `Initialize` in raydium-io/raydium-cp-swap `programs/cp-swap/src/instructions/initialize.rs`.
//! Tested against the real program dumped from mainnet (tests-litesvm/fixtures/raydium_cpmm.so).
//!
//! The program and the fee config are compile-time constants, not admin config, so no admin key can
//! redirect a graduation to a different program. Build with `--features devnet` for devnet.

use anchor_lang::prelude::*;

#[cfg(not(feature = "devnet"))]
pub const CPMM_PROGRAM: Pubkey = pubkey!("CPMMoo8L3F4NbTegBCKVNunggL7H1ZpdTHKxQB5qKP1C");
#[cfg(feature = "devnet")]
pub const CPMM_PROGRAM: Pubkey = pubkey!("DRaycpLY18LhpbydsBWbVJtxpNv9oXPgjRSfpF2bWpYb");

/// AmmConfig index 0: 0.25% trade fee, 0.15 SOL create fee (checked on-chain 2026-12-03, both clusters).
/// PDA of ["amm_config", 0u16 big-endian] under the CPMM program.
#[cfg(not(feature = "devnet"))]
pub const AMM_CONFIG: Pubkey = pubkey!("D4FPEruKEHrG5TenZ2mpDGEfu1iUvTiqBxvpU8HLBvC2");
#[cfg(feature = "devnet")]
pub const AMM_CONFIG: Pubkey = pubkey!("5MxLgy9oPdTC3YgkiePHqr3EoCRD9uLVYRQS2ANAs7wy");

pub const NATIVE_MINT: Pubkey = pubkey!("So11111111111111111111111111111111111111112");

pub const AUTH_SEED: &[u8] = b"vault_and_lp_mint_auth_seed";
pub const POOL_LP_MINT_SEED: &[u8] = b"pool_lp_mint";
pub const POOL_VAULT_SEED: &[u8] = b"pool_vault";
pub const OBSERVATION_SEED: &[u8] = b"observation";

/// Account sizes Raydium allocates during `initialize` (from its source), used to compute exactly how
/// many lamports the pool creator needs. A mismatch makes graduation fail loudly, never lose funds.
pub const POOL_STATE_LEN: usize = 8 + 10 * 32 + 5 + 8 * 7 + 2 + 6 + 2 * 8 + 8 * 28; // 637
pub const OBSERVATION_LEN: usize = 8 + 1 + 2 + 32 + 40 * 100 + 8 * 4; // 4075
pub const SPL_MINT_LEN: usize = 82;
pub const SPL_ACCOUNT_LEN: usize = 165;

/// AmmConfig layout (after the 8-byte discriminator): bump u8, disable_create_pool bool, index u16,
/// trade_fee_rate u64, protocol_fee_rate u64, fund_fee_rate u64, create_pool_fee u64, ...
pub struct AmmConfigView {
    pub disable_create_pool: bool,
    pub create_pool_fee: u64,
}

pub fn read_amm_config(info: &AccountInfo) -> Result<AmmConfigView> {
    require_keys_eq!(*info.key, AMM_CONFIG, crate::errors::GlobberError::BadAmmAccount);
    require_keys_eq!(*info.owner, CPMM_PROGRAM, crate::errors::GlobberError::BadAmmAccount);
    let d = info.try_borrow_data()?;
    require!(d.len() >= 44, crate::errors::GlobberError::BadAmmAccount);
    let disc = &solana_sha256_hasher::hash(b"account:AmmConfig").to_bytes()[..8];
    require!(&d[..8] == disc, crate::errors::GlobberError::BadAmmAccount);
    Ok(AmmConfigView {
        disable_create_pool: d[9] != 0,
        create_pool_fee: u64::from_le_bytes(d[36..44].try_into().unwrap()),
    })
}

pub struct InitializeAccounts<'a, 'info> {
    pub creator: &'a AccountInfo<'info>,
    pub amm_config: &'a AccountInfo<'info>,
    pub authority: &'a AccountInfo<'info>,
    pub pool_state: &'a AccountInfo<'info>,
    pub token_0_mint: &'a AccountInfo<'info>,
    pub token_1_mint: &'a AccountInfo<'info>,
    pub lp_mint: &'a AccountInfo<'info>,
    pub creator_token_0: &'a AccountInfo<'info>,
    pub creator_token_1: &'a AccountInfo<'info>,
    pub creator_lp_token: &'a AccountInfo<'info>,
    pub token_0_vault: &'a AccountInfo<'info>,
    pub token_1_vault: &'a AccountInfo<'info>,
    pub create_pool_fee: &'a AccountInfo<'info>,
    pub observation_state: &'a AccountInfo<'info>,
    pub token_program: &'a AccountInfo<'info>,
    pub token_0_program: &'a AccountInfo<'info>,
    pub token_1_program: &'a AccountInfo<'info>,
    pub associated_token_program: &'a AccountInfo<'info>,
    pub system_program: &'a AccountInfo<'info>,
    pub rent: &'a AccountInfo<'info>,
    pub cpmm_program: &'a AccountInfo<'info>,
}

/// CPI `initialize(init_amount_0, init_amount_1, open_time)`. `creator` and `pool_state` must sign
/// (both are Globber PDAs; `signers` carries their seeds).
pub fn initialize(a: InitializeAccounts, amount_0: u64, amount_1: u64, open_time: u64, signers: &[&[&[u8]]]) -> Result<()> {
    require_keys_eq!(*a.cpmm_program.key, CPMM_PROGRAM, crate::errors::GlobberError::BadAmmAccount);
    let mut data = solana_sha256_hasher::hash(b"global:initialize").to_bytes()[..8].to_vec();
    data.extend_from_slice(&amount_0.to_le_bytes());
    data.extend_from_slice(&amount_1.to_le_bytes());
    data.extend_from_slice(&open_time.to_le_bytes());
    let metas = vec![
        AccountMeta::new(*a.creator.key, true),
        AccountMeta::new_readonly(*a.amm_config.key, false),
        AccountMeta::new_readonly(*a.authority.key, false),
        AccountMeta::new(*a.pool_state.key, true),
        AccountMeta::new_readonly(*a.token_0_mint.key, false),
        AccountMeta::new_readonly(*a.token_1_mint.key, false),
        AccountMeta::new(*a.lp_mint.key, false),
        AccountMeta::new(*a.creator_token_0.key, false),
        AccountMeta::new(*a.creator_token_1.key, false),
        AccountMeta::new(*a.creator_lp_token.key, false),
        AccountMeta::new(*a.token_0_vault.key, false),
        AccountMeta::new(*a.token_1_vault.key, false),
        AccountMeta::new(*a.create_pool_fee.key, false),
        AccountMeta::new(*a.observation_state.key, false),
        AccountMeta::new_readonly(*a.token_program.key, false),
        AccountMeta::new_readonly(*a.token_0_program.key, false),
        AccountMeta::new_readonly(*a.token_1_program.key, false),
        AccountMeta::new_readonly(*a.associated_token_program.key, false),
        AccountMeta::new_readonly(*a.system_program.key, false),
        AccountMeta::new_readonly(*a.rent.key, false),
    ];
    let ix = anchor_lang::solana_program::instruction::Instruction { program_id: CPMM_PROGRAM, accounts: metas, data };
    let infos = [
        a.creator.clone(),
        a.amm_config.clone(),
        a.authority.clone(),
        a.pool_state.clone(),
        a.token_0_mint.clone(),
        a.token_1_mint.clone(),
        a.lp_mint.clone(),
        a.creator_token_0.clone(),
        a.creator_token_1.clone(),
        a.creator_lp_token.clone(),
        a.token_0_vault.clone(),
        a.token_1_vault.clone(),
        a.create_pool_fee.clone(),
        a.observation_state.clone(),
        a.token_program.clone(),
        a.token_0_program.clone(),
        a.token_1_program.clone(),
        a.associated_token_program.clone(),
        a.system_program.clone(),
        a.rent.clone(),
        a.cpmm_program.clone(),
    ];
    anchor_lang::solana_program::program::invoke_signed(&ix, &infos, signers)?;
    Ok(())
}
