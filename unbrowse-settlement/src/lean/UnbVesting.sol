// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {LeanSettlement} from "./LeanSettlement.sol";

/// @dev A token that can burn its holder's own balance; one without `burn` is sent to the burn address instead.
interface IBurnableUnb {
    function burn(uint256 amount) external;
}

/// @title UNB that vests, and is clawed back by a conviction (capability rewards, proposed spec §8)
/// @notice UNB this contract owes vests `VEST_EPOCHS` epochs after the epoch it was paid in, as Settlement's claims do
///         (`LeanSettlement.VEST_EPOCHS`). A fraud conviction recorded by the route stakes (`RouteStakes.frauds`,
///         `fraudEpoch`), the existing fraud path, made while a payment was still vesting forfeits it: anyone may burn
///         it (`clawback`), and it is burned rather than paid when it would otherwise vest. Vested UNB is the
///         recipient's, as in Settlement.
/// @dev UNAUDITED. Used by `RewardsReserve` for sponsorship; `Bounties` holds its releases whole instead, so it can
///      reopen them. One bucket per epoch in a ring of `VEST_EPOCHS` slots, so withdrawing walks `VEST_EPOCHS` slots
///      whatever the history. Each bucket keeps the recipient's conviction count
///      when it was opened: a conviction after that, in an epoch before the bucket vests, claws the bucket back.
abstract contract UnbVesting {
    using SafeERC20 for IERC20;

    /// @notice Equal to `LeanSettlement.VEST_EPOCHS`, which Settlement's own constructor can't be asked at this
    ///         contract's (it is deployed before Settlement).
    uint64 public constant VEST_EPOCHS = 14;
    address private constant BURN = 0x000000000000000000000000000000000000dEaD;

    struct Vest {
        uint64 epoch;
        uint32 frauds;
        uint256 amount;
    }

    /// @notice The Settlement whose clock, UNB, pool and route stakes this contract reads. Deployed after this
    ///         contract, naming it (`LeanSettlement.rewards`).
    LeanSettlement public immutable settlement;

    mapping(address => Vest[VEST_EPOCHS]) private _vesting;
    mapping(address => uint256) private _matured;
    /// @notice UNB vesting or vested and not yet withdrawn or clawed back: what this contract owes.
    uint256 public owedUnb;

    event Vesting(address indexed who, uint64 epoch, uint256 amount);
    event VestedWithdrawn(address indexed who, uint256 amount);
    event ClawedBack(address indexed who, uint256 amount);

    error NothingVested();

    constructor(LeanSettlement settlement_) {
        settlement = settlement_;
    }

    function _unb() internal view returns (IERC20) {
        return settlement.unb();
    }

    /// @dev Adds `amount` UNB to `who`'s bucket for this epoch. A slot holding an older bucket holds one that has vested
    ///      (it is a multiple of VEST_EPOCHS epochs old): it matures, or is clawed back, before the slot is reused.
    function _vest(address who, uint256 amount) internal {
        if (amount == 0) return;
        uint64 e = settlement.epoch();
        Vest storage b = _vesting[who][e % VEST_EPOCHS];
        if (b.amount == 0 || b.epoch != e) {
            if (b.amount != 0) _close(who, b);
            b.epoch = e;
            b.frauds = _frauds(who);
            b.amount = amount;
        } else {
            b.amount += amount;
        }
        owedUnb += amount;
        emit Vesting(who, e, amount);
    }

    function _frauds(address who) private view returns (uint32) {
        return settlement.stakes().frauds(who);
    }

    /// @notice Whether a bucket opened with `frauds` convictions in `epoch` is forfeit: a later conviction landed while
    ///         it was still vesting.
    function _forfeit(address who, Vest storage b) private view returns (bool) {
        uint32 n = _frauds(who);
        if (n <= b.frauds) return false;
        return settlement.stakes().fraudEpoch(who, b.frauds + 1) < b.epoch + VEST_EPOCHS;
    }

    /// @dev Empties a vested bucket into `_matured`, or burns it when forfeit; says whether it burned.
    function _close(address who, Vest storage b) private returns (bool burned) {
        uint256 amount = b.amount;
        b.amount = 0;
        burned = _forfeit(who, b);
        if (burned) {
            owedUnb -= amount;
            _burnUnb(amount);
            emit ClawedBack(who, amount);
        } else {
            _matured[who] += amount;
        }
    }

    /// @notice Burns every bucket of `who`'s that a conviction made while it vested forfeits. Anyone may.
    function clawback(address who) external returns (uint256 burned) {
        Vest[VEST_EPOCHS] storage vs = _vesting[who];
        for (uint256 i; i < VEST_EPOCHS; ++i) {
            Vest storage b = vs[i];
            if (b.amount != 0 && _forfeit(who, b)) {
                burned += b.amount;
                b.amount = 0;
            }
        }
        if (burned != 0) {
            owedUnb -= burned;
            _burnUnb(burned);
            emit ClawedBack(who, burned);
        }
    }

    /// @notice Withdraws the caller's UNB that has vested and was not forfeited; forfeited UNB it finds is burned.
    ///         Reverts `NothingVested` only when it neither pays nor burns anything.
    function withdrawVested() external returns (uint256 paid) {
        Vest[VEST_EPOCHS] storage vs = _vesting[msg.sender];
        uint64 nowEpoch = settlement.epoch();
        bool burned;
        for (uint256 i; i < VEST_EPOCHS; ++i) {
            Vest storage b = vs[i];
            if (b.amount != 0 && b.epoch + VEST_EPOCHS <= nowEpoch && _close(msg.sender, b)) burned = true;
        }
        paid = _matured[msg.sender];
        if (paid == 0) {
            if (burned) return 0;
            revert NothingVested();
        }
        _matured[msg.sender] = 0;
        owedUnb -= paid;
        _unb().safeTransfer(msg.sender, paid);
        emit VestedWithdrawn(msg.sender, paid);
    }

    /// @notice `who`'s UNB still vesting, forfeit or not.
    function vestingOf(address who) public view returns (uint256 total) {
        Vest[VEST_EPOCHS] storage vs = _vesting[who];
        uint64 nowEpoch = settlement.epoch();
        for (uint256 i; i < VEST_EPOCHS; ++i) {
            if (vs[i].epoch + VEST_EPOCHS > nowEpoch) total += vs[i].amount;
        }
    }

    /// @notice `who`'s UNB that has vested, including any a withdrawal would find forfeit and burn.
    function vestedOf(address who) public view returns (uint256 total) {
        Vest[VEST_EPOCHS] storage vs = _vesting[who];
        uint64 nowEpoch = settlement.epoch();
        total = _matured[who];
        for (uint256 i; i < VEST_EPOCHS; ++i) {
            if (vs[i].epoch + VEST_EPOCHS <= nowEpoch) total += vs[i].amount;
        }
    }

    function _burnUnb(uint256 amount) internal {
        if (amount == 0) return;
        IERC20 unb = _unb();
        try IBurnableUnb(address(unb)).burn(amount) {}
        catch {
            unb.safeTransfer(BURN, amount);
        }
    }
}
