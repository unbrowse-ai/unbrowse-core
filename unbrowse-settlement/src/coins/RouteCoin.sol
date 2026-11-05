// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @title An entry's route coin (R6.1, spec §101 item 1)
/// @notice A fixed-supply ERC-20, one per entry, deployed by `RouteCoins` as a minimal-proxy clone of this contract at
///         `CREATE2(RouteCoins, salt = entryId)`, so an exact copy of an entry, being the same entry, can never launch a
///         second coin. The whole supply is minted to `RouteCoins` once, at launch. There is no owner, no mint after
///         that, no burn, no pause and no transfer hook: it is a plain token.
/// @dev Clank's `ClankLauncherToken` (MIT, recovered in lalalune/daosfun-source) is the pattern: fixed supply, no
///      privileged path. Cloned rather than constructed so a launch costs a proxy, not a token's bytecode.
contract RouteCoin {
    string public name;
    string public symbol;
    uint8 public constant decimals = 18;
    uint256 public totalSupply;
    /// @notice The entry this coin is for: the salt it was cloned at.
    bytes32 public entryId;

    mapping(address => uint256) public balanceOf;
    mapping(address => mapping(address => uint256)) public allowance;

    event Transfer(address indexed from, address indexed to, uint256 amount);
    event Approval(address indexed owner, address indexed spender, uint256 amount);

    error AlreadyInitialized();
    error Insufficient();
    error ZeroAddress();

    /// @dev The implementation itself is born initialised, so nobody can mint on it.
    constructor() {
        totalSupply = 1;
    }

    /// @notice Mints `supply` to `to` once. Called by `RouteCoins` in the transaction that clones the coin.
    function initialize(bytes32 entryId_, string calldata name_, string calldata symbol_, uint256 supply, address to)
        external
    {
        if (totalSupply != 0) revert AlreadyInitialized();
        if (to == address(0)) revert ZeroAddress();
        entryId = entryId_;
        name = name_;
        symbol = symbol_;
        totalSupply = supply;
        balanceOf[to] = supply;
        emit Transfer(address(0), to, supply);
    }

    function approve(address spender, uint256 amount) external returns (bool) {
        allowance[msg.sender][spender] = amount;
        emit Approval(msg.sender, spender, amount);
        return true;
    }

    function transfer(address to, uint256 amount) external returns (bool) {
        _move(msg.sender, to, amount);
        return true;
    }

    function transferFrom(address from, address to, uint256 amount) external returns (bool) {
        uint256 a = allowance[from][msg.sender];
        if (a != type(uint256).max) {
            if (a < amount) revert Insufficient();
            allowance[from][msg.sender] = a - amount;
        }
        _move(from, to, amount);
        return true;
    }

    function _move(address from, address to, uint256 amount) private {
        if (to == address(0)) revert ZeroAddress();
        uint256 b = balanceOf[from];
        if (b < amount) revert Insufficient();
        unchecked {
            balanceOf[from] = b - amount;
            balanceOf[to] += amount;
        }
        emit Transfer(from, to, amount);
    }
}
