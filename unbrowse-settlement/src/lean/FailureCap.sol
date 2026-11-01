// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @title The free-failure cap Settlement's claims are judged by (R4.20 to R4.25)
/// @notice A failed line pays nobody and costs its payer nothing while the payer's failed lines over the last
///         FAIL_WINDOW voucher epochs stay within ρ·max(n, N); past that it pays as a passed line (spec §70.1 item 2;
///         protocol/params.toml [refund]; formal/UnbLaunch.lean §13 `failFree`). `n` and `f` are the payer's lines and
///         failed lines over the window, summed over all its agent keys, from the counts its vouchers carry (R3.13,
///         R4.21). No record is needed: with none, `n` is taken as N, so a fresh payer fails free at most ρ·N = 5 times.
/// @dev The route stakes make this contract in their own constructor, naming the Settlement they were deployed for, so
///      its code is part of theirs and Settlement checks it at construction (`LeanSettlement.failures`). It is apart
///      only so Settlement stays within EIP-170's 24,576 bytes and its creation code within EIP-3860's. It has no owner
///      and nothing here can be changed. Its one write, `count`, is Settlement's alone, made in each claim after the
///      voucher's signature, the key and the line's proof have been checked, as `poolBuy` is callable only by
///      Settlement itself. Everything else is a view.
///
///      The counts are what the agent key signed: the contract can't check them against the lines behind the voucher's
///      root. A stream's counts only rise, so an older voucher never lowers them, and a count is added once however many
///      lines are claimed under it. The window is the FAIL_WINDOW voucher epochs ending with the voucher's own.
contract FailureCap {
    /// @notice ρ in basis points: the share of its lines a payer may fail for free (`refund.max_fail_rate`, R10.11).
    uint256 public constant FAIL_RATE_BPS = 2500;
    /// @notice N: the floor on the lines the cap is a share of (`refund.min_lines`).
    uint256 public constant FAIL_MIN_LINES = 20;
    /// @notice The voucher epochs a payer's lines are counted over, the voucher's own included (`refund.window`).
    uint64 public constant FAIL_WINDOW = 30;

    /// @notice The highest counts a claimed voucher of one stream (payer, agent, voucher epoch) carried.
    struct Stream {
        uint64 lines;
        uint64 failed;
    }

    /// @notice A payer's lines and failed lines in one voucher epoch, over all its agent keys' streams, and how many of
    ///         its failed lines of that epoch were charged as passed ones.
    struct Tally {
        uint96 lines;
        uint96 failed;
        uint64 charged;
    }

    /// @notice The Settlement this contract counts for: the only caller of `count`.
    address public immutable settlement;

    mapping(address => mapping(address => mapping(uint64 => Stream))) private _streams;
    mapping(address => mapping(uint64 => Tally)) private _tally;

    /// @notice A failed line within its payer's free-failure cap: it pays nobody (R4.20). Settlement's own error of the
    ///         same name, so a claim reverts with it.
    error LineFailed();
    error NotSettlement();

    constructor(address settlement_) {
        settlement = settlement_;
    }

    /// @notice Counts a claimed line's voucher, and, for a failed line, charges it if its payer is past the cap or
    ///         reverts `LineFailed` if not. Only as many of a payer's failed lines over the window as are past the cap
    ///         are charged: the first ρ·max(n, N) stay free, whichever are claimed first.
    function count(address payer, address agent, uint64 epoch, uint64 lines, uint64 passedLines, bool passed)
        external
    {
        if (msg.sender != settlement) revert NotSettlement();
        Stream storage s = _streams[payer][agent][epoch];
        (uint64 dl, uint64 df) = _rise(s, lines, passedLines);
        Tally storage t = _tally[payer][epoch];
        if (dl != 0 || df != 0) {
            (s.lines, s.failed) = (s.lines + dl, s.failed + df);
            // Saturates rather than reverts, so no count a payer signs can make a passed line unclaimable.
            (t.lines, t.failed) = (_add96(t.lines, dl), _add96(t.failed, df));
        }
        if (passed) return;
        if (_excess(payer, epoch, 0, 0) == 0) revert LineFailed();
        ++t.charged;
    }

    /// @notice Whether one more line of `payer` in a voucher for `epoch`, if it fails, is free by the counts claimed so
    ///         far (R4.21): what a server reads before releasing a body. Counts no claim has carried yet aren't in it.
    function failFree(address payer, uint64 epoch) external view returns (bool) {
        return _excess(payer, epoch, 1, 1) == 0;
    }

    /// @notice How many of `payer`'s failed lines a claim under a voucher for (`agent`, `epoch`) carrying these counts
    ///         may charge now, its counts counted as the claim would count them. Zero means every failed line the payer
    ///         has is free, so a claim of one reverts `LineFailed`. The node reads it before it sends a failed line.
    function chargeableFailures(address payer, address agent, uint64 epoch, uint64 lines, uint64 passedLines)
        external
        view
        returns (uint256)
    {
        (uint64 dl, uint64 df) = _rise(_streams[payer][agent][epoch], lines, passedLines);
        return _excess(payer, epoch, dl, df);
    }

    /// @notice `payer`'s lines, failed lines and charged failed lines over the window ending with `epoch`.
    function countsOf(address payer, uint64 epoch) external view returns (uint256 lines, uint256 failed, uint256 charged) {
        return _window(payer, epoch);
    }

    /// @dev How far a voucher's counts rise above those its stream holds. A voucher that says more passed than it has
    ///      lines counts no failures.
    function _rise(Stream storage s, uint64 lines, uint64 passedLines) private view returns (uint64 dl, uint64 df) {
        uint64 failed = lines > passedLines ? lines - passedLines : 0;
        dl = lines > s.lines ? lines - s.lines : 0;
        df = failed > s.failed ? failed - s.failed : 0;
    }

    function _add96(uint96 a, uint64 b) private pure returns (uint96) {
        uint256 c = uint256(a) + b;
        return c > type(uint96).max ? type(uint96).max : uint96(c);
    }

    function _window(address payer, uint64 e) private view returns (uint256 lines, uint256 failed, uint256 charged) {
        for (uint64 ep = e >= FAIL_WINDOW ? e - FAIL_WINDOW + 1 : 0; ep <= e; ++ep) {
            Tally storage t = _tally[payer][ep];
            (lines, failed, charged) = (lines + t.lines, failed + t.failed, charged + t.charged);
        }
    }

    /// @dev How many more of the payer's failed lines over the window ending with `e` may be charged, with `lines` and
    ///      `failed` more counted: those past ρ·max(n, N), less those charged already. The k-th failure is free while
    ///      k·10000 <= ρ·max(n, N) (`UnbLaunch.failFree`), so ρ·max(n, N) / 10000 of them, rounded down, are free.
    function _excess(address payer, uint64 e, uint256 lines, uint256 failed) private view returns (uint256) {
        (uint256 l, uint256 f, uint256 charged) = _window(payer, e);
        (l, f) = (l + lines, f + failed);
        uint256 free = FAIL_RATE_BPS * (l > FAIL_MIN_LINES ? l : FAIL_MIN_LINES) / 10_000;
        return f > free + charged ? f - free - charged : 0;
    }
}
