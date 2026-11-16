// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {ICoinSettlement, ICoinFetch} from "../../../src/coins/ICoins.sol";

/// @notice Settlement as the coins read it: entries with a contributor, a site and a live flag, controllers and an
///         epoch (by block, or by timestamp once `setEpochSeconds` is called, as the Quint model counts days).

/// A fetch that answers only the steady-price question the bounties ask (`ICoinFetch.steadyPrice`): steady until told not.
contract SteadyStub {
    bool public unsteady;

    function set(bool unsteady_) external {
        unsteady = unsteady_;
    }

    function steadyPrice(address) external view returns (bool) {
        return !unsteady;
    }
}

contract MockSettlement is ICoinSettlement {
    /// The fetch the bounties read a steady price from: a stub that says steady, until a test names the real one.
    ICoinFetch public fetch = ICoinFetch(address(new SteadyStub()));

    function setFetch(ICoinFetch f) external {
        fetch = f;
    }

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

/// @notice A contract that receives coins and has no way to react to them: route coins have no transfer callback.
contract SilentReceiver {}
