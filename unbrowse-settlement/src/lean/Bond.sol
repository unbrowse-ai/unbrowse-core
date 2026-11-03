// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @title Bond
/// @notice The one-bond-per-wallet economics, as pure functions matching the machine-checked proofs in
///         `formal/UnbEconomy.lean` §4 and `formal/UnbPool.lean`: the stake-independent capacity, claim vesting, the
///         fraud forfeit, the withheld half of every claim of a wallet that lists, staked on the claim's routes pro rata
///         (R6.8, R6.9), and the split of a line's contributor share between the serving entry and its route's pool
///         (R6.25, R6.26). The bond is stake only, from zero, with no price (spec §85): nothing here prices a join.
///         Amounts are a token's smallest unit; shares are basis points, rounded down.
library Bond {
    uint256 internal constant BPS = 10_000;
    /// @notice The share of every claim of a wallet that lists withheld and staked on its routes (`bond.withheld_share`,
    ///         R6.9).
    uint256 internal constant WITHHOLD_BPS = 5_000;
    /// @notice The serving entry's share of a line's contributor share, 70% (R6.25, `route_pool.entry_share`); the rest
    ///         goes to the route's pool.
    uint256 internal constant ENTRY_SHARE_BPS = 7_000;
    /// @notice The fixed-point scale of a route's running sum (R6.26, `K`). Large enough that a unit of a 6-decimal USDC
    ///         pooled over a billion UNB of stake still moves the sum.
    uint256 internal constant ACC_SCALE = 1e36;

    /// @notice The fees a day a wallet's entries may take: `k0` plus `gamma` (bps) of its clean fees. Stake is not an
    ///         input (proof `capacity`, `capacity_ignores_stake`).
    function capacity(uint256 k0, uint256 gamma, uint256 clean) internal pure returns (uint256) {
        return k0 + clean * gamma / BPS;
    }

    /// @notice Whether a claim made at `claimEpoch` has vested by `nowEpoch`: `v` epochs have passed (proof `vested`).
    function isVested(uint256 claimEpoch, uint256 v, uint256 nowEpoch) internal pure returns (bool) {
        return claimEpoch + v <= nowEpoch;
    }

    /// @notice The part of a claim `c` withheld for the bond of a wallet that lists: `⌊s·c⌋`, `s` = 50%, on every claim,
    ///         with no target (R6.9, spec §85; `Unb.withhold_conserves`, `UnbPool.stake_withhold_conserves`). The rest,
    ///         at least `c − ⌊s·c⌋`, is paid out.
    function withheld(uint256 c) internal pure returns (uint256) {
        return c * WITHHOLD_BPS / BPS;
    }

    /// @notice Route `i`'s part of `got` UNB withheld from a claim of `c` USDC whose lines on that route paid `paid`:
    ///         pro rata to what each route's lines paid (R6.8 (b)). The caller gives the last route what the others left,
    ///         so the parts sum to `got` exactly (`UnbPool.stake_fill_is_halves`).
    function routePart(uint256 got, uint256 paid, uint256 c) internal pure returns (uint256) {
        return c == 0 ? 0 : got * paid / c;
    }

    /// @notice What a fraud proof forfeits and burns: the bond plus every claim still vesting (proof `forfeit`).
    function forfeit(uint256 bond, uint256 unvested) internal pure returns (uint256) {
        return bond + unvested;
    }

    /// @notice The serving entry's part of a contributor share `c`: 7000 bps, rounded down (`UnbPool.entryPart`).
    function entryPart(uint256 c) internal pure returns (uint256) {
        return c * ENTRY_SHARE_BPS / BPS;
    }

    /// @notice The route pool's part of `c`: the rest, so rounding never loses a unit (`UnbPool.poolPart`,
    ///         `pool_split_conserves`).
    function poolPart(uint256 c) internal pure returns (uint256) {
        return c - entryPart(c);
    }

    /// @notice What pooling `p` adds to a route's running sum over counted stake `total`: `⌊p·K / total⌋` (R6.26); zero
    ///         when nothing counts, and then the entry is paid the pool's part too.
    function accStep(uint256 p, uint256 total) internal pure returns (uint256) {
        if (total == 0) return 0;
        return p * ACC_SCALE / total;
    }

    /// @notice A staker's pool earnings for counted stake `s` while the running sum moved by `delta`:
    ///         `⌊s·delta / K⌋` (`UnbPool.accPay`). Summed over the stakers of a route, never more than was pooled
    ///         (`acc_payouts_within_pool`).
    function accPay(uint256 s, uint256 delta) internal pure returns (uint256) {
        return s * delta / ACC_SCALE;
    }
}
