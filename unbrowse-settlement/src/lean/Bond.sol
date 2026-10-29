// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @title Bond
/// @notice The one-bond-per-wallet economics of spec §33.2, as pure functions matching the machine-checked proofs in
///         `formal/UnbEconomy.lean` §4: the network bond price's reaction to join pressure, the stake-independent
///         capacity, claim vesting, the fraud forfeit, and the zero-stake fill (half of each claim withheld into the
///         bond until it meets the price). Amounts are a token's smallest unit; shares are basis points, rounded down.
library Bond {
    uint256 internal constant BPS = 10_000;
    /// @notice Half of a claim, the most the zero-stake fill withholds (proof `withheld`).
    uint256 internal constant WITHHOLD_BPS = 5_000;

    /// @notice Join pressure for an epoch: joins, each proven fraud counted as ten (proof `joinPressure`).
    function joinPressure(uint256 joins, uint256 frauds) internal pure returns (uint256) {
        return joins + 10 * frauds;
    }

    /// @notice Next epoch's bond price: up in proportion to join pressure `j` above its trailing mean `m`, down in
    ///         proportion below it, at speed `alpha` (bps), never under `floor_` (proof `bondNext`). `m` is at least
    ///         1 by construction (§33.2: the mean is floored at 20); guarded here so it never divides by zero.
    function next(uint256 floor_, uint256 alpha, uint256 b, uint256 j, uint256 m) internal pure returns (uint256) {
        if (m == 0) return b > floor_ ? b : floor_;
        uint256 p;
        if (m <= j) {
            p = b + b * alpha * (j - m) / (BPS * m);
        } else {
            uint256 down = b * alpha * (m - j) / (BPS * m);
            p = down >= b ? 0 : b - down;
        }
        return p > floor_ ? p : floor_;
    }

    /// @notice The fees a day a wallet's entries may take: `k0` plus `gamma` (bps) of its clean fees. Stake is not an
    ///         input (proof `capacity`, `capacity_ignores_stake`).
    function capacity(uint256 k0, uint256 gamma, uint256 clean) internal pure returns (uint256) {
        return k0 + clean * gamma / BPS;
    }

    /// @notice Whether a claim made at `claimEpoch` has vested by `nowEpoch`: `v` epochs have passed (proof `vested`).
    function isVested(uint256 claimEpoch, uint256 v, uint256 nowEpoch) internal pure returns (bool) {
        return claimEpoch + v <= nowEpoch;
    }

    /// @notice What is held back from a claim `a` while the bond `p` is below the price `r`: half the claim, capped at
    ///         the shortfall (proof `withheld`). Zero once the bond meets the price.
    function withheld(uint256 a, uint256 p, uint256 r) internal pure returns (uint256) {
        if (r <= p) return 0;
        uint256 half = a * WITHHOLD_BPS / BPS;
        uint256 shortfall = r - p;
        return half < shortfall ? half : shortfall;
    }

    /// @notice What the earner is paid now: the claim less what is withheld (proof `paidNow`).
    function paidNow(uint256 a, uint256 p, uint256 r) internal pure returns (uint256) {
        return a - withheld(a, p, r);
    }

    /// @notice What a fraud proof forfeits and burns: the bond plus every claim still vesting (proof `forfeit`).
    function forfeit(uint256 bond, uint256 unvested) internal pure returns (uint256) {
        return bond + unvested;
    }
}
