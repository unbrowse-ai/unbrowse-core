// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @title When a voucher's key is honoured (R3.13, §27.1)
/// @notice The one rule a voucher's key is judged by, both when a line is claimed (`LeanSettlement.claimBatch`) and when
///         a line is shown without being claimed (`Breaks`), so a shown line is held to exactly what a claim is.
library Vouchers {
    /// @notice A voucher for epoch e can be claimed, or its line shown, through epoch e + CLAIM_WINDOW.
    uint64 internal constant CLAIM_WINDOW = 1;

    /// @notice Why a voucher is refused, or `None`.
    enum Refusal {
        None,
        NotAuthorized, // the payer never granted the key
        Revoked, // the key was revoked before the voucher's epoch
        Expired, // the key's expiry falls at or before the voucher epoch's start
        OutsideWindow // the voucher's epoch is still to come, or more than CLAIM_WINDOW epochs gone
    }

    /// @dev Why a voucher for `epoch_` is refused at epoch `now_`, signed by a key the payer granted `cap` a voucher
    ///      epoch (zero: never), revoked from voucher epoch `revokedAt` on (zero: never), with `expiry` in unix seconds
    ///      (zero: none), its terms kept for that epoch (`LeanSettlement.termsFor`). Vouchers for epochs before a
    ///      revocation were signed before it, so they stay honoured.
    function refusal(uint256 cap, uint64 revokedAt, uint64 expiry, uint64 epoch_, uint64 epochLength, uint64 now_)
        internal
        pure
        returns (Refusal)
    {
        if (cap == 0) return Refusal.NotAuthorized;
        if (revokedAt != 0 && epoch_ >= revokedAt) return Refusal.Revoked;
        if (expiry != 0 && expiry <= uint256(epoch_) * epochLength) return Refusal.Expired;
        if (now_ < epoch_ || now_ > epoch_ + CLAIM_WINDOW) return Refusal.OutsideWindow;
        return Refusal.None;
    }
}
