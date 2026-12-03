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
    #[msg("Glob id is not the open glob; refresh and retry")]
    StaleGlob,
    #[msg("Previous glob account required to settle it first")]
    PrevGlobRequired,
    #[msg("Order is below the minimum size")]
    OrderTooSmall,
    #[msg("Order side differs from your existing order in this glob")]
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
}

impl From<globber_math::MathError> for GlobberError {
    fn from(e: globber_math::MathError) -> Self {
        match e {
            globber_math::MathError::Overflow => GlobberError::Overflow,
            _ => GlobberError::MathError,
        }
    }
}
