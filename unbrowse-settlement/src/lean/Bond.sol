// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @title Bond
/// @notice The one-bond-per-wallet economics of spec §33.2, as pure functions matching the machine-checked proofs in
///         `formal/UnbEconomy.lean` §4 and `formal/UnbPool.lean`: the network bond price's reaction to join pressure,
///         the stake-independent capacity, claim vesting, the fraud forfeit, the zero-stake fill (half of each claim
///         withheld into the bond until it meets the base price), and the split of a line's contributor share between
///         the serving entry and its route's pool (R6.25, R6.26). Amounts are a token's smallest unit; shares are basis
///         points, rounded down.
library Bond {
    uint256 internal constant BPS = 10_000;
    /// @notice Half of a claim, the most the zero-stake fill withholds (proof `withheld`).
    uint256 internal constant WITHHOLD_BPS = 5_000;
    /// @notice The serving entry's share of a line's contributor share, 70% (R6.25, `route_pool.entry_share`); the rest
    ///         goes to the route's pool.
    uint256 internal constant ENTRY_SHARE_BPS = 7_000;
    /// @notice The fixed-point scale of a route's running sum (R6.26, `K`). Large enough that a unit of a 6-decimal USDC
    ///         pooled over a billion UNB of stake still moves the sum.
    uint256 internal constant ACC_SCALE = 1e36;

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

    /// @notice The trailing mean join rate the price reacts to, floored at `minJ` (§33.2, `UnbLaunch.jbarOf`).
    function jbarOf(uint256 minJ, uint256 mean) internal pure returns (uint256) {
        return minJ > mean ? minJ : mean;
    }

    /// @notice What a join pays inside an epoch: the reaction price, but never under the epoch's opening price `b`
    ///         (R6.5, `UnbLaunch.joinPrice`). `n` joins and `f` frauds so far set the pressure.
    function joinPrice(uint256 floor_, uint256 alpha, uint256 b, uint256 n, uint256 f, uint256 jbar)
        internal
        pure
        returns (uint256)
    {
        uint256 bn = next(floor_, alpha, b, joinPressure(n, f), jbar);
        return bn > b ? bn : b;
    }

    /// @notice The price at an epoch's close: the reaction price, clamped so it never falls more than `fallBps` below
    ///         the open `b` (R6.4, `UnbLaunch.closePrice`). With `alpha <= fallBps` the clamp never binds.
    function closePrice(uint256 floor_, uint256 alpha, uint256 fallBps, uint256 b, uint256 n, uint256 f, uint256 jbar)
        internal
        pure
        returns (uint256)
    {
        uint256 bn = next(floor_, alpha, b, joinPressure(n, f), jbar);
        uint256 fall = b * fallBps / BPS;
        uint256 clamped = b > fall ? b - fall : 0;
        return bn > clamped ? bn : clamped;
    }

    /// @notice A wallet's base price after an epoch close: the lower of what it was and the close (R6.10,
    ///         `UnbShare.basePrice`). A rise never raises it; a fall lowers it, so a wave's price lands on the wave.
    function basePrice(uint256 joined, uint256 current) internal pure returns (uint256) {
        return joined < current ? joined : current;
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
