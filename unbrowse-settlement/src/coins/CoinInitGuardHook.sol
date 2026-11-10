// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IHooks} from "@uniswap/v4-core/src/interfaces/IHooks.sol";
import {PoolKey} from "@uniswap/v4-core/src/types/PoolKey.sol";

/// @title The coin pools' initialisation guard (`coin.graduate`, `build.clank`, brief Part 3 item 6)
/// @notice A Uniswap v4 hook whose one job is that no pool naming it is opened by anyone but its graduation contract.
///         A coin's pool key is predictable (coin, UNB, fee, spacing, this hook), so without the guard anyone could
///         open the coin's pool at a false price before the curve sells out, and graduation would then revert or seed
///         at that price. With it, `PoolManager.initialize` on any key that names this hook reverts unless
///         `CoinGraduation` itself called it, which it does only inside `seed`, at the curve's last price.
///
///         It runs `beforeInitialize` and nothing else: its address carries that one permission bit and no other (the
///         v4 PoolManager reads permissions from a hook's address), so it never runs on a swap, a liquidity change or
///         a donation, takes no fee and returns no delta. It has no owner, no setter, no payable function and no
///         fallback, holds nothing, and never calls the PoolManager (v4 skips a hook's own calls, so a hook that could
///         call `initialize` could pass itself).
/// @dev After Clank's `ClankInitializationGuardHook` (lalalune/daosfun-source@a39151699, MIT; see `lib/clank/UPSTREAM`),
///      without its owner: Clank wires the factory with a one-shot `setFactory` by an `Ownable2Step` owner. Here the
///      graduation contract deploys this hook in its own constructor, at a CREATE2 salt mined so the address carries
///      exactly `FLAGS`, and the hook names its deployer for good.
contract CoinInitGuardHook {
    /// @notice v4's `Hooks.BEFORE_INITIALIZE_FLAG`: the only permission bit this hook's address carries.
    uint160 public constant FLAGS = 1 << 13;
    /// @dev v4's `Hooks.ALL_HOOK_MASK`: the 14 low address bits that are permissions.
    uint160 private constant ALL_HOOK_MASK = (1 << 14) - 1;

    /// @notice The PoolManager whose `initialize` calls this hook; nothing else may call it.
    address public immutable POOL_MANAGER;
    /// @notice The only address a pool naming this hook may be opened by: the graduation contract that deployed it.
    address public immutable GRADUATION;

    error ZeroAddress();
    error WrongAddressFlags(address hook);
    error NotPoolManager();
    error NotGraduation(address sender);

    /// @dev Deployed by `CoinGraduation`'s constructor with a mined salt; reverts at any address whose permission
    ///      bits are not exactly `FLAGS`, so a wrong salt fails the graduation contract's deployment.
    constructor(address poolManager) {
        if (poolManager == address(0)) revert ZeroAddress();
        if (uint160(address(this)) & ALL_HOOK_MASK != FLAGS) revert WrongAddressFlags(address(this));
        POOL_MANAGER = poolManager;
        GRADUATION = msg.sender;
    }

    /// @notice Lets the PoolManager open a pool naming this hook only when `CoinGraduation` asked it to.
    /// @param sender who called `PoolManager.initialize`, as the PoolManager reports it.
    function beforeInitialize(address sender, PoolKey calldata, uint160) external view returns (bytes4) {
        if (msg.sender != POOL_MANAGER) revert NotPoolManager();
        if (sender != GRADUATION) revert NotGraduation(sender);
        return IHooks.beforeInitialize.selector;
    }
}
