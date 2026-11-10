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
///         blocks between two samples at the better of the two for a buyer: one sample taken at a pushed price weighs
///         nothing, so only a price held across samples on both sides, against arbitrage, moves the mean.
///
///         Moving the mean costs holding the price: a price pushed by `d` against a buyer and held `k` of the
///         `window` blocks moves the mean by `d·k/window`, and a quote is refused while the price now is more than
///         the drift below the mean, so a push of `d` passes only once held about `(1 − drift/d)` of the window.
library Twap {
    struct State {
        uint256 cum; // Σ price × blocks, up to `last`, wrapping
        uint256 cum0; // `cum` at anchor `at0`
        uint256 cum1; // `cum` at anchor `at1`, the newer
        uint256 price; // the latest sample (inexact notes), or the price since `last`
        uint256 prev; // the sample before it
        uint64 last; // the block `cum` is counted to
        uint64 at0;
        uint64 at1;
    }

    /// @notice Starts the clock at price `p`, held from this block: no mean until a window has passed.
    function start(State storage t, uint256 p) internal {
        uint64 b = uint64(block.number);
        (t.last, t.at0, t.at1, t.cum1, t.price, t.prev) = (b, 0, b, t.cum, p, p);
    }

    /// @notice Notes price `p`. `exact`: `p` held over every block since the last note, this one's start included.
    ///         Otherwise `p` is a sample taken now, and the blocks since the last sample are valued at the better of
    ///         it and that sample.
    function note(State storage t, uint256 p, uint64 window, bool exact) internal {
        uint64 b = uint64(block.number);
        if (t.at1 == 0) return start(t, p); // the clock has not started
        if (b > t.last) {
            uint256 v = exact || p > t.price ? p : t.price;
            unchecked {
                t.cum += v * (b - t.last);
            }
            t.last = b;
            if (b - t.at1 >= window) (t.cum0, t.at0, t.cum1, t.at1) = (t.cum1, t.at1, t.cum, b);
            t.prev = t.price;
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

    /// @notice What the blocks since the last sample are valued at for an adapter's samples: the better of the last two
    ///         for a buyer, so a single sample at a pushed price weighs nothing until another confirms it.
    function trailingSample(State storage t) internal view returns (uint256) {
        return t.price > t.prev ? t.price : t.prev;
    }
}
