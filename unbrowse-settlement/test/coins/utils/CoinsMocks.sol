// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {ICoinGraduation, ICoinSettlement} from "../../../src/coins/ICoins.sol";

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
        address r = _root[who];
        return r == address(0) ? who : r;
    }

    function epoch() external view returns (uint64) {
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

/// @notice A stand-in for the graduation contract: records what it was sent. Its mode makes `seed` succeed, revert,
///         burn all its gas, or try to re-enter `RouteCoins`.
contract MockGraduation is ICoinGraduation {
    enum Mode {
        Ok,
        Revert,
        Spin,
        Reenter
    }

    Mode public mode;
    address public routeCoins;
    IERC20 public unb;
    mapping(address coin => uint256) public seededUnb;
    mapping(address coin => uint256) public seededCoins;
    mapping(address coin => uint256) public seededAt;
    uint256 public seeds;
    bool public reentered;

    error Refused();

    function wire(address routeCoins_, IERC20 unb_) external {
        (routeCoins, unb) = (routeCoins_, unb_);
    }

    function setMode(Mode m) external {
        mode = m;
    }

    function seed(address coin, uint256 unbAmount, uint256 coinAmount) external {
        if (msg.sender != routeCoins) revert Refused();
        if (mode == Mode.Revert) revert Refused();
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
        ++seeds;
    }

    function collectFees(address) external {}

    /// @dev Stands in for collected pool fees: approves CoinStakes and calls `addPoolFees`, as CoinGraduation will.
    function payFees(address stakes, address coin, uint256 unbAmount, uint256 coinAmount) external {
        unb.approve(stakes, unbAmount);
        IERC20(coin).approve(stakes, coinAmount);
        IStakesLike(stakes).addPoolFees(coin, unbAmount, coinAmount);
    }

    function priceOf(address coin) public view returns (uint256) {
        return seededUnb[coin] * 1e18 / seededCoins[coin];
    }

    function observe(address coin) external view returns (uint256) {
        return priceOf(coin) * (block.timestamp - seededAt[coin]);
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
