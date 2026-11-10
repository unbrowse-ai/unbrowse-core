// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {IHooks} from "@uniswap/v4-core/src/interfaces/IHooks.sol";
import {IUnlockCallback} from "@uniswap/v4-core/src/interfaces/callback/IUnlockCallback.sol";
import {PoolKey} from "@uniswap/v4-core/src/types/PoolKey.sol";
import {Currency} from "@uniswap/v4-core/src/types/Currency.sol";
import {BalanceDelta, BalanceDeltaLibrary} from "@uniswap/v4-core/src/types/BalanceDelta.sol";
import {ModifyLiquidityParams, SwapParams} from "@uniswap/v4-core/src/types/PoolOperation.sol";
import {TickMath} from "@uniswap/v4-core/src/libraries/TickMath.sol";

interface IGraduationLike {
    function collectFees(address coin) external;
}

/// @notice The stakes contract as graduation sees it: `addPoolFees` pulls what it is allowed (as the other worker's
///         `CoinStakes` does). Its mode makes the call succeed, revert, pull half, pull nothing, burn its gas, or
///         re-enter graduation. Records what it took, per coin.
contract GradStakesMock {
    using SafeERC20 for IERC20;

    enum Mode {
        Ok,
        Revert,
        PullHalf,
        PullNothing,
        Spin,
        Reenter
    }

    Mode public mode;
    address public graduation;
    address public unb;
    mapping(address coin => uint256) public gotUnb;
    mapping(address coin => uint256) public gotCoins;
    uint256 public calls;
    bool public reentered;

    error NotGraduation();
    error Refused();

    address public coinsAddr;

    /// @dev Born naming the graduation and the RouteCoins it serves, as the real `CoinStakes` reads them.
    constructor(address graduation_, address coins_) {
        (graduation, coinsAddr) = (graduation_, coins_);
    }

    function wire(address graduation_, address unb_) external {
        (graduation, unb) = (graduation_, unb_);
    }

    function wireCoins(address coins_) external {
        coinsAddr = coins_;
    }

    /// @dev The two wiring views `CoinGraduation`'s constructor checks.
    function GRADUATION() external view returns (address) {
        return graduation;
    }

    function COINS() external view returns (address) {
        return coinsAddr;
    }

    function setMode(Mode m) external {
        mode = m;
    }

    function addPoolFees(address coin, uint256 unbAmount, uint256 coins) external {
        if (msg.sender != graduation) revert NotGraduation();
        Mode m = mode;
        if (m == Mode.Revert) revert Refused();
        if (m == Mode.Spin) {
            while (true) {}
        }
        if (m == Mode.Reenter) {
            try IGraduationLike(graduation).collectFees(coin) {
                reentered = true;
            } catch {}
            revert Refused();
        }
        ++calls;
        if (m == Mode.PullNothing) return;
        if (m == Mode.PullHalf) (unbAmount, coins) = (unbAmount / 2, coins / 2);
        if (unbAmount != 0) IERC20(unb).safeTransferFrom(msg.sender, address(this), unbAmount);
        if (coins != 0) IERC20(coin).safeTransferFrom(msg.sender, address(this), coins);
        gotUnb[coin] += unbAmount;
        gotCoins[coin] += coins;
    }
}

/// @notice A UNB that behaves as a plain burnable ERC-20 until armed. Armed, a transfer to `trigger` first runs a list
///         of calls from the token itself (recording each result), or keeps `feeBps` of a transfer.
contract HookedUNB is ERC20 {
    address public trigger;
    address[] private _targets;
    bytes[] private _calls;
    bool[] public ok;
    bytes[] public results;
    uint256 public feeBps;
    bool private _running;

    constructor() ERC20("Hooked UNB", "hUNB") {}

    function mint(address to, uint256 amount) external {
        _mint(to, amount);
    }

    function burn(uint256 amount) external {
        _burn(msg.sender, amount);
    }

    function arm(address trigger_, address[] calldata targets, bytes[] calldata calls) external {
        trigger = trigger_;
        delete _targets;
        delete _calls;
        delete ok;
        delete results;
        for (uint256 i; i < calls.length; ++i) {
            _targets.push(targets[i]);
            _calls.push(calls[i]);
        }
    }

    function setFee(uint256 bps) external {
        feeBps = bps;
    }

    function resultCount() external view returns (uint256) {
        return results.length;
    }

    function _update(address from, address to, uint256 value) internal override {
        if (feeBps != 0 && from != address(0) && to != address(0)) {
            uint256 cut = value * feeBps / 10_000;
            super._update(from, address(0xFEE), cut);
            value -= cut;
        }
        super._update(from, to, value);
        if (to == trigger && trigger != address(0) && !_running) {
            _running = true;
            for (uint256 i; i < _calls.length; ++i) {
                (bool s, bytes memory r) = _targets[i].call(_calls[i]);
                ok.push(s);
                results.push(r);
            }
            _running = false;
            trigger = address(0); // one round per arming
        }
    }
}

/// @notice Any party's direct use of the PoolManager: adds or removes its own liquidity, swaps, donates, and pays or
///         takes the balances from its own token holdings. Stands for every other router, LP and arbitrageur.
contract PoolActor is IUnlockCallback {
    using BalanceDeltaLibrary for BalanceDelta;

    enum Act {
        Modify,
        Swap,
        Donate
    }

    IPoolManager public immutable manager;

    constructor(IPoolManager manager_) {
        manager = manager_;
    }

    function modify(PoolKey memory key, int24 lower, int24 upper, int256 delta, bytes32 salt)
        external
        returns (BalanceDelta d)
    {
        d = abi.decode(
            manager.unlock(abi.encode(Act.Modify, key, abi.encode(ModifyLiquidityParams(lower, upper, delta, salt)))),
            (BalanceDelta)
        );
    }

    function swap(PoolKey memory key, bool zeroForOne, int256 amountSpecified) external returns (BalanceDelta d) {
        uint160 limit = zeroForOne ? TickMath.MIN_SQRT_PRICE + 1 : TickMath.MAX_SQRT_PRICE - 1;
        d = abi.decode(
            manager.unlock(abi.encode(Act.Swap, key, abi.encode(SwapParams(zeroForOne, amountSpecified, limit)))),
            (BalanceDelta)
        );
    }

    function donate(PoolKey memory key, uint256 a0, uint256 a1) external returns (BalanceDelta d) {
        d = abi.decode(manager.unlock(abi.encode(Act.Donate, key, abi.encode(a0, a1))), (BalanceDelta));
    }

    function unlockCallback(bytes calldata data) external returns (bytes memory) {
        require(msg.sender == address(manager), "not manager");
        (Act act, PoolKey memory key, bytes memory args) = abi.decode(data, (Act, PoolKey, bytes));
        BalanceDelta d;
        if (act == Act.Modify) {
            (d,) = manager.modifyLiquidity(key, abi.decode(args, (ModifyLiquidityParams)), "");
        } else if (act == Act.Swap) {
            d = manager.swap(key, abi.decode(args, (SwapParams)), "");
        } else {
            (uint256 a0, uint256 a1) = abi.decode(args, (uint256, uint256));
            d = manager.donate(key, a0, a1, "");
        }
        _settle(key.currency0, d.amount0());
        _settle(key.currency1, d.amount1());
        return abi.encode(d);
    }

    function _settle(Currency c, int128 amount) private {
        if (amount < 0) {
            manager.sync(c);
            IERC20(Currency.unwrap(c)).transfer(address(manager), uint256(uint128(-amount)));
            manager.settle();
        } else if (amount > 0) {
            manager.take(c, address(this), uint256(uint128(amount)));
        }
    }
}

/// @notice Tries to reach graduation's callback, and the PoolManager on graduation's behalf, from every side: a direct
///         call, from inside its own unlock, and from inside a hook call the PoolManager makes on its own pool.
contract CallbackAttacker is IUnlockCallback {
    IPoolManager public immutable manager;
    address public target;
    bytes public payload;
    bool public hit;
    bytes public lastError;

    constructor(IPoolManager manager_) {
        manager = manager_;
    }

    /// @notice Calls `target` with `payload` from inside this contract's own unlock; records whether it got through.
    function viaUnlock(address target_, bytes calldata payload_) external {
        (target, payload) = (target_, payload_);
        manager.unlock("");
    }

    function unlockCallback(bytes calldata) external returns (bytes memory) {
        (bool ok, bytes memory ret) = target.call(payload);
        hit = ok;
        lastError = ret;
        return "";
    }
}

/// @notice A hook an attacker controls, for a sibling pool of the same pair: on every call the PoolManager makes it
///         tries the payload against `target` and lets the PoolManager carry on. Deployed by `vm.etch` at an address
///         carrying every permission bit that has no delta (initialise, liquidity, swap, donate).
contract EvilHook {
    address public target;
    bytes public payload;
    uint256 public attempts;
    uint256 public successes;

    function set(address target_, bytes calldata payload_) external {
        (target, payload) = (target_, payload_);
    }

    function _try() private {
        if (target == address(0)) return;
        ++attempts;
        (bool ok,) = target.call(payload);
        if (ok) ++successes;
    }

    function beforeInitialize(address, PoolKey calldata, uint160) external returns (bytes4) {
        _try();
        return IHooks.beforeInitialize.selector;
    }

    function afterInitialize(address, PoolKey calldata, uint160, int24) external returns (bytes4) {
        _try();
        return IHooks.afterInitialize.selector;
    }

    function beforeAddLiquidity(address, PoolKey calldata, ModifyLiquidityParams calldata, bytes calldata)
        external
        returns (bytes4)
    {
        _try();
        return IHooks.beforeAddLiquidity.selector;
    }

    function afterAddLiquidity(
        address,
        PoolKey calldata,
        ModifyLiquidityParams calldata,
        BalanceDelta,
        BalanceDelta,
        bytes calldata
    ) external returns (bytes4, BalanceDelta) {
        _try();
        return (IHooks.afterAddLiquidity.selector, BalanceDelta.wrap(0));
    }

    function beforeSwap(address, PoolKey calldata, SwapParams calldata, bytes calldata)
        external
        returns (bytes4, int256, uint24)
    {
        _try();
        return (IHooks.beforeSwap.selector, 0, 0);
    }

    function afterSwap(address, PoolKey calldata, SwapParams calldata, BalanceDelta, bytes calldata)
        external
        returns (bytes4, int128)
    {
        _try();
        return (IHooks.afterSwap.selector, 0);
    }
}
