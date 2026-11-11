// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @dev What the cap asks of Settlement besides its claims: who the chain sees behind a wallet.
interface IControllers {
    function controllerOf(address who) external view returns (address);
}

/// @title The free-failure cap Settlement's claims are judged by (R4.20 to R4.25)
/// @notice A failed line pays nobody and costs its payer nothing while the payer's failed lines over the last
///         FAIL_WINDOW voucher epochs stay within ρ·max(n, N); past that it pays as a passed line (spec §70.1 item 2;
///         protocol/params.toml [refund]; formal/UnbLaunch.lean §13 `failFree`). No record is needed: with none, `n` is
///         taken as N, so a fresh payer fails free at most ρ·N = 5 times.
/// @dev Settlement makes this contract in its own constructor, naming itself (`LeanSettlement.failures`). It is apart
///      only so Settlement stays within EIP-170's 24,576 bytes. It has no owner
///      and nothing here can be changed. Its one write, `count`, is Settlement's alone, made in each claim after the
///      voucher's signature, the key and the line's proof have been checked, as `poolBuy` is callable only by
///      Settlement itself. Everything else is a view.
///
///      Neither count is the payer's word alone (issue #180). `n` is the payer's paid lines: the passed lines claimed
///      that paid at least their contributor's fee, summed over all its agent keys, so a voucher's signed `lines` buys
///      nothing, and a payer raises `n` only by paying for lines. It counts only the window's epochs whose claims have
///      closed: a voucher's lines are claimable in its own epoch and the next (`CLAIM_WINDOW`), so those two are left
///      out, and every failed line of an epoch is judged against the same `n` whenever it is claimed. A failed line
///      claimed early can't be charged for passed lines not claimed yet. `f` is, stream by stream (payer, agent, voucher
///      epoch), the higher of the failed lines the stream's vouchers signed and the failed lines claimed under it. A free
///      failed line is recorded, not refused, so a server that holds failed lines a voucher left out of its count can
///      show them, and they count. The window is the FAIL_WINDOW voucher epochs ending with the voucher's own.
///
///      Paid use is counted only when the chain can't link it to the payer, and by what it paid (10 November 2026). A
///      paid line counts toward `n` only if its entry's contributor is neither the payer, nor the voucher's key, nor of
///      the payer's controller (`LeanSettlement.controllerOf`). And past the `ρ·N` failures every payer has free, a
///      failure is free only while the window's free failed lines, by value, stay within `FAIL_VALUE_BPS` of the paid
///      lines' value: a payer that pads `n` with one-unit lines to its own entry at a zero fee buys nothing, and one
///      that pays a wallet the chain can't link loses at least what of each line never comes back to it, which
///      `FAIL_VALUE_BPS` bounds what it may fail free by (10%, set when that loss was the platform's and the burn's 5%
///      each; under the 65 / 30 / 5 split the site's 30% and the burn's 5% leave the payer, so the bound is the owner's to
///      confirm). The views (`failFree`, `chargeableFailures`) read the count rule
///      alone; the value rule only ever charges more.
contract FailureCap {
    /// @notice ρ in basis points: the share of its lines a payer may fail for free (`refund.max_fail_rate`, R10.11).
    uint256 public constant FAIL_RATE_BPS = 2500;
    /// @notice N: the floor on the lines the cap is a share of (`refund.min_lines`).
    uint256 public constant FAIL_MIN_LINES = 20;
    /// @notice The voucher epochs a payer's lines are counted over, the voucher's own included (`refund.window`).
    uint64 public constant FAIL_WINDOW = 30;
    /// @notice The last epochs of the window whose paid lines aren't counted in `n`: the voucher's own and the one
    ///         before, whose passed lines may still be claimed while a failed line of the voucher's epoch is
    ///         (Settlement's `CLAIM_WINDOW` + 1).
    uint64 public constant FAIL_OPEN = 2;
    /// @notice Past the `ρ·N` floor, the most of its paid lines' value a payer's free failed lines may come to over the
    ///         window, in basis points (OPEN, owner-tunable; 10%, set as the least a payer then lost paying an entry of its
    ///         own through a wallet the chain can't link, the platform's 5% and the burn's 5%; under the 65 / 30 / 5 split
    ///         that loss is the site's and the burn's, and the value is the owner's to confirm).
    uint256 public constant FAIL_VALUE_BPS = 1_000;

    /// @notice One stream's (payer, agent, voucher epoch) failed lines: the most any of its claimed vouchers signed, and
    ///         how many were claimed. The stream counts the higher.
    struct Stream {
        uint64 signed;
        uint64 shown;
    }

    /// @notice A payer's paid lines and failed lines in one voucher epoch, over all its agent keys' streams, and how
    ///         many of its failed lines of that epoch were charged as passed ones.
    struct Tally {
        uint96 lines;
        uint96 failed;
        uint64 charged;
        uint128 paidValue; // what the counted paid lines paid
        uint96 freeValue; // what the free failed lines past the floor would have paid
        uint32 freed; // failed lines that were free
    }

    /// @notice The Settlement this contract counts for: the only caller of `count`.
    address public immutable settlement;

    mapping(address => mapping(address => mapping(uint64 => Stream))) private _streams;
    mapping(address => mapping(uint64 => Tally)) private _tally;

    error NotSettlement();

    constructor(address settlement_) {
        settlement = settlement_;
    }

    /// @notice Counts a claimed line of `amount` on an entry of `contributor`'s: a passed one that `paid` its
    ///         contributor's fee adds one to its payer's paid lines, and its amount to their value, when the chain can't
    ///         link the contributor to the payer; a failed one is shown. Says whether the line is paid: a passed line
    ///         always, a failed one only if its payer is past the cap. Only as many of a payer's failed lines over the
    ///         window as are past the cap are charged: the first ρ·max(n, N) stay free, whichever are claimed first, and
    ///         past ρ·N only while their value stays within FAIL_VALUE_BPS of the paid lines'. A free one is recorded and
    ///         pays nobody.
    function count(
        address payer,
        address agent,
        uint64 epoch,
        uint64 lines,
        uint64 passedLines,
        bool passed,
        bool paid,
        address contributor,
        uint256 amount
    ) external returns (bool) {
        if (msg.sender != settlement) revert NotSettlement();
        Stream storage s = _streams[payer][agent][epoch];
        Tally storage t = _tally[payer][epoch];
        (uint64 signed, uint64 shown) = (s.signed, s.shown);
        uint64 was = _max(signed, shown);
        uint64 said = _signedFailed(lines, passedLines);
        bool rose = said > signed;
        if (rose) signed = said;
        if (!passed) ++shown;
        if (rose || !passed) (s.signed, s.shown) = (signed, shown);
        uint64 f = _max(signed, shown);
        // Saturates rather than reverts, so no count a payer signs can make a passed line unclaimable.
        if (f != was) t.failed = _add96(t.failed, f - was);
        if (passed) {
            if (paid && _apart(payer, agent, contributor)) {
                t.lines = _add96(t.lines, 1);
                t.paidValue = uint128(_sat(uint256(t.paidValue) + amount, type(uint128).max));
            }
            return true;
        }
        (uint256 l, uint256 all, uint256 charged, uint256 paidValue, uint256 freeValue, uint256 freed) =
            _windowOf(payer, epoch);
        if (_over(l, all, charged) != 0) {
            ++t.charged;
            return true;
        }
        // Within the count. The first ρ·N free failures every payer has; past them a failure is free only while the
        // free failures' value is covered by paid use. One the value refuses is paid, and not counted as `charged`, so
        // the count rule never lets another go free in its place.
        if (freed * BPS >= FAIL_RATE_BPS * FAIL_MIN_LINES) {
            if ((freeValue + amount) * BPS > FAIL_VALUE_BPS * paidValue) return true;
            t.freeValue = uint96(_sat(uint256(t.freeValue) + amount, type(uint96).max));
        }
        t.freed = uint32(_sat(uint256(t.freed) + 1, type(uint32).max));
        return false;
    }

    uint256 private constant BPS = 10_000;

    /// @dev Whether a line the payer paid on `contributor`'s entry is use the chain can't link to the payer: the
    ///      contributor is neither the payer nor its key, nor of the payer's controller.
    function _apart(address payer, address agent, address contributor) private view returns (bool) {
        if (contributor == payer || contributor == agent) return false;
        IControllers c = IControllers(settlement);
        return c.controllerOf(contributor) != c.controllerOf(payer);
    }

    function _sat(uint256 c, uint256 max) private pure returns (uint256) {
        return c > max ? max : c;
    }

    /// @notice Whether one more line of `payer` in a voucher for `epoch`, if it fails, is free by the counts claimed so
    ///         far (R4.21): what a server reads before releasing a body. Counts no claim has carried yet aren't in it.
    function failFree(address payer, uint64 epoch) external view returns (bool) {
        return _excess(payer, epoch, 1) == 0;
    }

    /// @notice How many of `payer`'s failed lines a claim under a voucher for (`agent`, `epoch`) carrying these counts
    ///         may charge now, its counts counted as the claim would count them. Zero means every failed line the payer
    ///         has is free, so a claim of one pays nobody. The node reads it before it sends a failed line. A failed line
    ///         the counts left out raises them by one when it is claimed, which this doesn't see.
    function chargeableFailures(address payer, address agent, uint64 epoch, uint64 lines, uint64 passedLines)
        external
        view
        returns (uint256)
    {
        Stream storage s = _streams[payer][agent][epoch];
        uint64 was = _max(s.signed, s.shown);
        uint64 said = _signedFailed(lines, passedLines);
        return _excess(payer, epoch, said > was ? said - was : 0);
    }

    /// @notice `payer`'s paid lines, failed lines and charged failed lines over the window ending with `epoch`. The
    ///         paid lines are those the cap counts: the window's epochs but its last FAIL_OPEN.
    function countsOf(address payer, uint64 epoch) external view returns (uint256 lines, uint256 failed, uint256 charged) {
        return _window(payer, epoch);
    }

    /// @dev The failed lines a voucher's counts say. One that says more passed than it has lines says none.
    function _signedFailed(uint64 lines, uint64 passedLines) private pure returns (uint64) {
        return lines > passedLines ? lines - passedLines : 0;
    }

    function _max(uint64 a, uint64 b) private pure returns (uint64) {
        return a > b ? a : b;
    }

    function _add96(uint96 a, uint64 b) private pure returns (uint96) {
        uint256 c = uint256(a) + b;
        return c > type(uint96).max ? type(uint96).max : uint96(c);
    }

    function _window(address payer, uint64 e) private view returns (uint256 lines, uint256 failed, uint256 charged) {
        (lines, failed, charged,,,) = _windowOf(payer, e);
    }

    /// @dev `_window`, with the paid lines' value (the closed epochs', as `lines`), the free failed lines' value past the
    ///      floor, and how many failed lines were free.
    function _windowOf(address payer, uint64 e)
        private
        view
        returns (uint256 lines, uint256 failed, uint256 charged, uint256 paidValue, uint256 freeValue, uint256 freed)
    {
        for (uint64 ep = e >= FAIL_WINDOW ? e - FAIL_WINDOW + 1 : 0; ep <= e; ++ep) {
            Tally storage t = _tally[payer][ep];
            if (ep + FAIL_OPEN <= e) (lines, paidValue) = (lines + t.lines, paidValue + t.paidValue);
            (failed, charged) = (failed + t.failed, charged + t.charged);
            (freeValue, freed) = (freeValue + t.freeValue, freed + t.freed);
        }
    }

    /// @dev How many more of the payer's failed lines over the window ending with `e` may be charged, with `failed` more
    ///      counted: those past ρ·max(n, N), less those charged already. The k-th failure is free while
    ///      k·10000 <= ρ·max(n, N) (`UnbLaunch.failFree`), so ρ·max(n, N) / 10000 of them, rounded down, are free.
    function _excess(address payer, uint64 e, uint256 failed) private view returns (uint256) {
        (uint256 l, uint256 f, uint256 charged) = _window(payer, e);
        return _over(l, f + failed, charged);
    }

    /// @dev Failed lines `f` past ρ·max(l, N), less `charged` already charged.
    function _over(uint256 l, uint256 f, uint256 charged) private pure returns (uint256) {
        uint256 free = FAIL_RATE_BPS * (l > FAIL_MIN_LINES ? l : FAIL_MIN_LINES) / 10_000;
        return f > free + charged ? f - free - charged : 0;
    }
}
