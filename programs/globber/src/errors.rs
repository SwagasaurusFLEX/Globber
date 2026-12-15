use anchor_lang::prelude::*;

#[error_code]
pub enum GlobberError {
    #[msg("Signer is not the program's upgrade authority")]
    NotUpgradeAuthority,
    #[msg("Config value out of range")]
    BadConfig,
    #[msg("Launch parameter out of range")]
    BadLaunchParams,
    #[msg("Metadata string too long")]
    MetadataTooLong,
    #[msg("Launch is not in its curve phase")]
    NotCurvePhase,
    #[msg("Unused since v0.3 (orders no longer name a glob)")]
    StaleGlob,
    #[msg("Unused since v0.3")]
    PrevGlobRequired,
    #[msg("Order is below the minimum size")]
    OrderTooSmall,
    #[msg("Unused since v0.3")]
    SideMismatch,
    #[msg("Glob price is already past your limit")]
    LimitExceeded,
    #[msg("Glob is still open")]
    GlobStillOpen,
    #[msg("Glob is not settled yet")]
    GlobNotSettled,
    #[msg("Wrong glob account")]
    WrongGlob,
    #[msg("Wrong SlotHashes account")]
    BadSlotHashes,
    #[msg("Arithmetic overflow")]
    Overflow,
    #[msg("Clearing math error")]
    MathError,
    #[msg("Vault balance insufficient (invariant violated)")]
    VaultShort,
    #[msg("Nothing to sweep")]
    NothingToSweep,
    #[msg("Launch is not waiting to graduate")]
    NotGraduating,
    #[msg("Launch has not graduated")]
    NotGraduated,
    #[msg("Wrong Raydium account")]
    BadAmmAccount,
    #[msg("Raydium pool creation is disabled for this config")]
    AmmCreateDisabled,
    #[msg("Raise too small to cover pool creation costs")]
    RaiseTooSmall,
    #[msg("Nothing vested to claim yet")]
    NothingVested,
    #[msg("Order landed after its deadline slot")]
    DeadlinePassed,
    #[msg("Wrong system program")]
    BadSystemProgram,
    #[msg("Creator allocation must stay locked at least 3 days after graduation")]
    VestCliffTooShort,
    #[msg("Burn amount is zero or more than the locked allocation")]
    BadBurnAmount,
    #[msg("Graduation target must be at least 7 SOL")]
    GraduationTargetTooSmall,
    #[msg("Trading can reopen only after a day stuck in graduation")]
    ReopenTooEarly,
}

impl From<globber_math::MathError> for GlobberError {
    fn from(e: globber_math::MathError) -> Self {
        match e {
            globber_math::MathError::Overflow => GlobberError::Overflow,
            _ => GlobberError::MathError,
        }
    }
}
