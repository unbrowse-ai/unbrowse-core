// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @title A price averaged over a window of blocks, the reference Settlement's swaps are held to (R4.6, R9.27)
/// @notice A running sum of a price times the blocks it held (`cum`), as a constant-product TWAP keeps one, counted in
///         blocks, never timestamps (R1.28). Two anchors a window apart give the mean over the last `window` blocks or
///         a little more: the newest anchor at least `window` blocks old. The price is UNB per USDC, so a higher price
///         is better for a buyer of UNB, as Settlement is.
///
///         A pool that sees every change to its price (`UnbPool`) notes the price each stretch of blocks really held
///         (`exact`). An adapter that sees the price only when it is called (`V4UnbPool`) notes samples, and values the
///         blocks between two samples at whichever of the two is nearer what the stretch before was valued at
///         (`held`), and the blocks since the last sample at `held` itself. A sample taken at a price pushed either way
///         and let go is never the nearer end of either stretch beside it, so it weighs nothing, up or down: it can
///         neither cheapen what Settlement buys nor, by raising the mean, keep its swaps refused (R3-CONTRACTS-1). Only
///         consecutive samples at the pushed price move the mean, and a stretch's value steps at most `STEP_BPS` (1%)
///         from the one before, so moving it by `d` takes about `d/1%` stretches in a row of samples at the pushed
///         price: a price held, against arbitrage, across that many samples. A pushed run let go moves it at most 1%
///         for the stretches it covered.
///
///         Moving the mean costs holding the price: a price pushed by `d` against a buyer and held `k` of the
///         `window` blocks moves the mean by `d·k/window`, and a quote is refused while the price now is more than
///         the drift below the mean, so a push of `d` passes only once held about `(1 − drift/d)` of the window.
library Twap {
    /// @notice The most an adapter's stretch of blocks may be valued away from the stretch before, in basis points
    ///         (OPEN, owner-tunable; 1%, the drift Settlement's swaps are held to).
    uint256 internal constant STEP_BPS = 100;

    struct State {
        uint256 cum; // Σ price × blocks, up to `last`, wrapping
        uint256 cum0; // `cum` at anchor `at0`
        uint256 cum1; // `cum` at anchor `at1`, the newer
        uint256 price; // the latest sample (inexact notes), or the price since `last`
        uint256 prev; // the sample before it
        uint256 held; // what the last stretch of blocks was valued at
        uint64 last; // the block `cum` is counted to
        uint64 at0;
        uint64 at1;
    }

    /// @notice Starts the clock at price `p`, held from this block: no mean until a window has passed.
    function start(State storage t, uint256 p) internal {
        uint64 b = uint64(block.number);
        (t.last, t.at0, t.at1, t.cum1, t.price, t.prev, t.held) = (b, 0, b, t.cum, p, p, p);
    }

    /// @notice Notes price `p`. `exact`: `p` held over every block since the last note, this one's start included.
    ///         Otherwise `p` is a sample taken now, and the blocks since the last sample are valued at whichever of it
    ///         and that sample is nearer `held`.
    function note(State storage t, uint256 p, uint64 window, bool exact) internal {
        uint64 b = uint64(block.number);
        if (t.at1 == 0) return start(t, p); // the clock has not started
        if (b > t.last) {
            uint256 v = exact || _dist(p, t.held) < _dist(t.price, t.held) ? p : t.price;
            if (!exact) {
                // A stretch steps at most STEP_BPS from the one before, so only a run of samples moves the mean far.
                uint256 h = t.held;
                uint256 step = h * STEP_BPS / 10_000;
                if (v > h + step) v = h + step;
                else if (v + step < h) v = h - step;
            }
            unchecked {
                t.cum += v * (b - t.last);
            }
            t.last = b;
            if (b - t.at1 >= window) (t.cum0, t.at0, t.cum1, t.at1) = (t.cum1, t.at1, t.cum, b);
            t.prev = t.price;
            t.held = v;
        }
        t.price = p;
    }

    /// @notice The mean over at least the last `window` blocks, the blocks since the last note valued at `trailing`;
    ///         zero when the clock hasn't run a window yet.
    function mean(State storage t, uint256 trailing, uint64 window) internal view returns (uint256) {
        uint64 b = uint64(block.number);
        if (t.at1 == 0) return 0;
        (uint256 c0, uint64 a) = b - t.at1 >= window ? (t.cum1, t.at1) : (t.cum0, t.at0);
        if (a == 0 || b - a < window) return 0;
        uint256 c = t.cum;
        unchecked {
            c += trailing * (b - t.last);
            return (c - c0) / (b - a);
        }
    }

    /// @notice What the blocks since the last sample are valued at for an adapter's samples: what the stretch before
    ///         was valued at, so the last sample, pushed or not, weighs nothing until the next one confirms it.
    function trailingSample(State storage t) internal view returns (uint256) {
        return t.held;
    }

    function _dist(uint256 a, uint256 b) private pure returns (uint256) {
        return a > b ? a - b : b - a;
    }
}
