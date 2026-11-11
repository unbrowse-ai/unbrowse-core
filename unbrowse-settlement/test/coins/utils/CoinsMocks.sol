// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {ICoinGraduationPool, ICoinSettlement} from "../../../src/coins/ICoins.sol";

/// @notice Settlement as the coins read it: entries with a contributor, a site and a live flag, controllers and an
///         epoch (by block, or by timestamp once `setEpochSeconds` is called, as the Quint model counts days).
contract MockSettlement is ICoinSettlement {
    struct E {
        address contributor;
        bool live;
        bytes32 site;
    }

    mapping(bytes32 => E) private _entries;
    mapping(address => address) private _root;
    uint256 public epochSeconds;
    // A hostile Settlement's lies: an epoch of its choosing (it may run backwards), and one controller for everyone.
    bool public forcing;
    uint64 public forcedEpoch;
    address public everyone;

    function forceEpoch(uint64 e) external {
        (forcing, forcedEpoch) = (true, e);
    }

    function joinEveryone(address root) external {
        everyone = root;
    }

    function setEntry(bytes32 entryId, address contributor, bool live) external {
        bytes32 site = _entries[entryId].site;
        _entries[entryId] = E(contributor, live, site == bytes32(0) ? keccak256("site") : site);
    }

    function setSite(bytes32 entryId, bytes32 site) external {
        _entries[entryId].site = site;
    }

    function setEpochSeconds(uint256 s) external {
        epochSeconds = s;
    }

    function join(address who, address root) external {
        _root[who] = root;
    }

    function entry(bytes32 entryId) external view returns (address, bytes32, uint256, bool) {
        E memory e = _entries[entryId];
        return (e.contributor, e.site, 100, e.live);
    }

    function controllerOf(address who) external view returns (address) {
        if (everyone != address(0)) return everyone;
        address r = _root[who];
        return r == address(0) ? who : r;
    }

    function epoch() external view returns (uint64) {
        if (forcing) return forcedEpoch;
        return epochSeconds == 0 ? uint64(block.number / 7200) : uint64(block.timestamp / epochSeconds);
    }
}

interface IStakesLike {
    function addPoolFees(address coin, uint256 unb, uint256 coins) external;
}

interface IRouteCoinsLike {
    function buy(address coin, uint256 unbIn, uint256 minCoins, uint256 deadline, address to) external returns (uint256);
    function graduate(address coin) external;
}

/// @notice A stand-in for the graduation contract: records what it was sent, then trades the coin against UNB as a
///         constant-product pool with a 1% fee kept in its reserves. Its mode makes `seed` succeed, revert, burn all its
///         gas, or try to re-enter `RouteCoins`; `Unseedable` makes `seedable` say no (and `seed` fail).
contract MockGraduation is ICoinGraduationPool {
    enum Mode {
        Ok,
        Revert,
        Spin,
        Reenter,
        Unseedable
    }

    Mode public mode;
    address public routeCoins;
    IERC20 public unb;
    mapping(address coin => uint256) public seededUnb;
    mapping(address coin => uint256) public seededCoins;
    mapping(address coin => uint256) public seededAt;
    mapping(address coin => uint256) public poolUnb;
    mapping(address coin => uint256) public poolCoins;
    mapping(address coin => uint256) private _cum;
    mapping(address coin => uint64) private _at;
    uint256 public seeds;
    bool public reentered;

    error Refused();
    error Slippage();

    function wire(address routeCoins_, IERC20 unb_) external {
        (routeCoins, unb) = (routeCoins_, unb_);
    }

    function setMode(Mode m) external {
        mode = m;
    }

    function seed(address coin, uint256 unbAmount, uint256 coinAmount) external {
        if (msg.sender != routeCoins) revert Refused();
        if (mode == Mode.Revert || mode == Mode.Unseedable) revert Refused();
        if (mode == Mode.Spin) {
            while (true) {}
        }
        if (mode == Mode.Reenter) {
            try IRouteCoinsLike(routeCoins).graduate(coin) {
                reentered = true;
            } catch {}
            try IRouteCoinsLike(routeCoins).buy(coin, 1, 0, block.timestamp, address(this)) {
                reentered = true;
            } catch {}
            if (!reentered) revert Refused();
        }
        // What RouteCoins says it sent is what arrived.
        require(unb.balanceOf(address(this)) >= unbAmount, "unb");
        require(IERC20(coin).balanceOf(address(this)) >= coinAmount, "coins");
        seededUnb[coin] = unbAmount;
        seededCoins[coin] = coinAmount;
        seededAt[coin] = block.timestamp;
        (poolUnb[coin], poolCoins[coin], _at[coin]) = (unbAmount, coinAmount, uint64(block.timestamp));
        ++seeds;
    }

    function collectFees(address) external {}

    /// @dev Stands in for collected pool fees: approves CoinStakes and calls `addPoolFees`, as CoinGraduation does.
    function payFees(address stakes, address coin, uint256 unbAmount, uint256 coinAmount) external {
        unb.approve(stakes, unbAmount);
        IERC20(coin).approve(stakes, coinAmount);
        IStakesLike(stakes).addPoolFees(coin, unbAmount, coinAmount);
    }

    function buy(address coin, uint256 unbIn, uint256 minCoins, uint256 deadline, address to)
        external
        returns (uint256 out)
    {
        require(block.timestamp <= deadline, "deadline");
        out = quoteBuy(coin, unbIn);
        if (out == 0 || out < minCoins) revert Slippage();
        _book(coin);
        unb.transferFrom(msg.sender, address(this), unbIn);
        (poolUnb[coin], poolCoins[coin]) = (poolUnb[coin] + unbIn, poolCoins[coin] - out);
        IERC20(coin).transfer(to, out);
    }

    function sell(address coin, uint256 coinsIn, uint256 minUnbOut, uint256 deadline, address to)
        external
        returns (uint256 out)
    {
        require(block.timestamp <= deadline, "deadline");
        out = quoteSell(coin, coinsIn);
        if (out == 0 || out < minUnbOut) revert Slippage();
        _book(coin);
        IERC20(coin).transferFrom(msg.sender, address(this), coinsIn);
        (poolUnb[coin], poolCoins[coin]) = (poolUnb[coin] - out, poolCoins[coin] + coinsIn);
        unb.transfer(to, out);
    }

    function quoteBuy(address coin, uint256 unbIn) public view returns (uint256) {
        if (poolCoins[coin] == 0) return 0;
        uint256 net = unbIn * 99 / 100;
        return poolCoins[coin] * net / (poolUnb[coin] + net);
    }

    function quoteSell(address coin, uint256 coinsIn) public view returns (uint256) {
        if (poolUnb[coin] == 0) return 0;
        uint256 net = coinsIn * 99 / 100;
        return poolUnb[coin] * net / (poolCoins[coin] + net);
    }

    function poke(address coin) external {
        _book(coin);
    }

    function preflight(address, uint256, uint256) external view returns (uint160, uint128) {
        if (mode == Mode.Unseedable) revert Refused();
        return (1, 1);
    }

    function seedable(address, uint256, uint256) external view returns (bool) {
        return mode != Mode.Unseedable;
    }

    function recordOf(address coin) external view returns (uint256, uint256, uint256, uint64) {
        return (_cum[coin], priceOf(coin), priceOf(coin), _at[coin]);
    }

    /// @dev The mock's record holds its price now, so that is its settled price too (`CoinGraduation` keeps marks).
    function settledPriceOf(address coin) external view returns (uint256) {
        return priceOf(coin);
    }

    function priceOf(address coin) public view returns (uint256) {
        return poolCoins[coin] == 0 ? 0 : poolUnb[coin] * 1e18 / poolCoins[coin];
    }

    function observe(address coin) external view returns (uint256) {
        return _cum[coin] + priceOf(coin) * (block.timestamp - _at[coin]);
    }

    function _book(address coin) private {
        if (block.timestamp > _at[coin]) {
            _cum[coin] += priceOf(coin) * (block.timestamp - _at[coin]);
            _at[coin] = uint64(block.timestamp);
        }
    }
}

/// @notice A UNB that keeps 1% of every transfer: RouteCoins must refuse it on the first pull.
contract FeeOnTransferUNB is ERC20 {
    constructor() ERC20("Fee UNB", "fUNB") {}

    function mint(address to, uint256 amount) external {
        _mint(to, amount);
    }

    function _update(address from, address to, uint256 value) internal override {
        if (from == address(0) || to == address(0)) return super._update(from, to, value);
        uint256 cut = value / 100;
        super._update(from, address(0xFEE), cut);
        super._update(from, to, value - cut);
    }
}

/// @notice A UNB whose transfers call back into a target once armed, recording whether each call got through.
contract ReentrantUNB is ERC20 {
    address public target;
    bytes[] private _calls;
    bytes[] public errors;
    uint256 public succeeded;

    constructor() ERC20("Reentrant UNB", "rUNB") {}

    function mint(address to, uint256 amount) external {
        _mint(to, amount);
    }

    function burn(uint256 amount) external {
        _burn(msg.sender, amount);
    }

    function arm(address target_, bytes[] calldata calls) external {
        target = target_;
        delete _calls;
        for (uint256 i; i < calls.length; ++i) {
            _calls.push(calls[i]);
        }
    }

    function errorCount() external view returns (uint256) {
        return errors.length;
    }

    function _update(address from, address to, uint256 value) internal override {
        super._update(from, to, value);
        address t = target;
        if (t == address(0)) return;
        target = address(0); // one round of calls per arming
        for (uint256 i; i < _calls.length; ++i) {
            (bool ok, bytes memory ret) = t.call(_calls[i]);
            if (ok) ++succeeded;
            else errors.push(ret);
        }
    }
}

/// @notice A contract that receives coins and has no way to react to them: route coins have no transfer hook.
contract SilentReceiver {}
