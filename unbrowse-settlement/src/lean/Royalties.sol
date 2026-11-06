// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Clones} from "@openzeppelin/contracts/proxy/Clones.sol";
import {RoyaltyUnits} from "./RoyaltyUnits.sol";

/// @dev What `Royalties` reads of the Settlement that made it, and the one write it makes there.
interface IRoyaltySettlement {
    function payRoyalty(address who, bytes32 entryId, uint256 amount) external;
}

/// @dev Whether an entry's credit can no longer move, opening its window at its first paid line if it never opened
///      (`Listings.finalOrOpen`).
interface ICreditFinal {
    function creditFinal(bytes32 entryId) external view returns (bool);
    function finalOrOpen(bytes32 entryId) external returns (bool);
}

/// @title Royalty units: an entry's credit as a stream its lister can sell (spec §96, R2.18a, R6.25)
/// @notice Once an entry's credit is final (`Listings.CREDIT_FINAL_EPOCHS` after its window opened), the first claimed
///         line on it mints `UNITS` royalty units for it, an ERC-20 clone (`RoyaltyUnits`), staked here for the
///         credited contributor. From then on the entry share of every line it serves (R6.25: the contributor share
///         less what its route's pool takes) is paid pro rata to its staked units through one running sum per entry,
///         and units held without staking earn nothing. Units move freely: the contributor may unstake and sell them,
///         in whole or in part, and whoever stakes them earns. Until the credit is final no units exist, so a
///         correction (`Listings.correctCredit`) moves nothing here, and Settlement pays the entry share to the
///         credited contributor as before; so it does, too, while no units are staked.
/// @dev Settlement keeps the USDC: `take` only moves the running sum, and `claim` has Settlement pay the holder its
///      claim through its own path (`LeanSettlement.payRoyalty`), withheld and vested like every claim (spec §96
///      item 4). No owner and no admin; made by Settlement's constructor, so the two always name each other.
contract Royalties {
    /// @notice Units minted for each entry (`royalty.units`, proposed), with 18 decimals.
    uint256 public constant UNITS = 1_000_000 ether;
    uint256 private constant ACC = 1e36;

    struct Position {
        uint256 staked;
        uint256 debt;
        uint256 owed;
    }

    /// @notice The Settlement that made this and that `take` and `claim` serve.
    IRoyaltySettlement public immutable settlement;
    /// @notice The Settlement's listings, which say when an entry's credit is final.
    ICreditFinal public immutable listings;
    /// @notice The token every entry's units are a clone of.
    address public immutable implementation;

    /// @notice Each entry's units, once minted; zero before.
    mapping(bytes32 entryId => address) public unitsOf;
    /// @notice Each entry's staked units: what its running sum is divided over.
    mapping(bytes32 entryId => uint256) public totalStaked;
    mapping(bytes32 entryId => uint256) private _acc;
    /// @notice The entry shares taken and not yet paid out: USDC Settlement holds for holders' claims, rounding dust
    ///         included.
    uint256 public held;
    mapping(bytes32 entryId => mapping(address holder => Position)) private _pos;

    event Minted(bytes32 indexed entryId, address units, address indexed contributor);
    event Paid(bytes32 indexed entryId, uint256 amount);
    event Staked(bytes32 indexed entryId, address indexed holder, uint256 units);
    event Unstaked(bytes32 indexed entryId, address indexed holder, uint256 units);
    event Claimed(bytes32 indexed entryId, address indexed holder, uint256 amount);

    error NotSettlement();
    error NotMinted();
    error ZeroAmount();
    error TooMuch();

    constructor(ICreditFinal listings_) {
        settlement = IRoyaltySettlement(msg.sender);
        listings = listings_;
        implementation = address(new RoyaltyUnits());
    }

    /// @notice Settlement offers the entry share `amount` of a claimed line on `entryId`, whose credited contributor is
    ///         `contributor`. Taken, it is owed to the entry's staked units, and Settlement keeps the USDC until a
    ///         holder claims it; not taken (no final credit, or no staked units), Settlement pays the contributor.
    ///         The first offer after the credit is final mints the entry's units, staked for the contributor. `use`:
    ///         the line is a use another payer made (passed, paying at least the fee), the only kind that may open the
    ///         credit window of an entry shown with no paying claim (`Listings.finalOrOpen`, R6.27).
    function take(bytes32 entryId, address contributor, uint256 amount, bool use) external returns (bool) {
        if (msg.sender != address(settlement)) revert NotSettlement();
        if (unitsOf[entryId] == address(0)) {
            if (!(use ? listings.finalOrOpen(entryId) : listings.creditFinal(entryId))) return false;
            _mint(entryId, contributor);
        }
        uint256 s = totalStaked[entryId];
        if (s == 0) return false;
        _acc[entryId] += amount * ACC / s;
        held += amount;
        emit Paid(entryId, amount);
        return true;
    }

    /// @notice Stakes `units` of `entryId`'s units, so they earn from the next line on.
    function stake(bytes32 entryId, uint256 units) external {
        address u = unitsOf[entryId];
        if (u == address(0)) revert NotMinted();
        if (units == 0) revert ZeroAmount();
        Position storage p = _settle(entryId, msg.sender);
        RoyaltyUnits(u).transferFrom(msg.sender, address(this), units);
        p.staked += units;
        totalStaked[entryId] += units;
        p.debt = p.staked * _acc[entryId] / ACC;
        emit Staked(entryId, msg.sender, units);
    }

    /// @notice Unstakes `units` of `entryId`'s units to the holder's wallet, where they earn nothing until staked
    ///         again. Units minted to the contributor move this way too, once the holder wants to sell them.
    function unstake(bytes32 entryId, uint256 units) external {
        if (units == 0) revert ZeroAmount();
        Position storage p = _settle(entryId, msg.sender);
        if (units > p.staked) revert TooMuch();
        p.staked -= units;
        totalStaked[entryId] -= units;
        p.debt = p.staked * _acc[entryId] / ACC;
        RoyaltyUnits(unitsOf[entryId]).transfer(msg.sender, units);
        emit Unstaked(entryId, msg.sender, units);
    }

    /// @notice Has Settlement pay the holder what its staked units on `entryId` have earned, withheld and vested like
    ///         any claim (spec §96 item 4). Returns the amount.
    function claim(bytes32 entryId) external returns (uint256 amount) {
        Position storage p = _settle(entryId, msg.sender);
        amount = p.owed;
        if (amount == 0) return 0;
        p.owed = 0;
        held -= amount;
        settlement.payRoyalty(msg.sender, entryId, amount);
        emit Claimed(entryId, msg.sender, amount);
    }

    /// @notice What `holder`'s staked units on `entryId` have earned and not claimed.
    function earned(bytes32 entryId, address holder) external view returns (uint256) {
        Position storage p = _pos[entryId][holder];
        return p.owed + p.staked * _acc[entryId] / ACC - p.debt;
    }

    /// @notice `holder`'s staked units on `entryId`.
    function stakedOf(bytes32 entryId, address holder) external view returns (uint256) {
        return _pos[entryId][holder].staked;
    }

    function _mint(bytes32 entryId, address contributor) private {
        address u = Clones.clone(implementation);
        RoyaltyUnits(u).initialize(entryId, "Unbrowse royalty", "UNBR", UNITS, address(this));
        unitsOf[entryId] = u;
        _pos[entryId][contributor].staked = UNITS;
        totalStaked[entryId] = UNITS;
        emit Minted(entryId, u, contributor);
        emit Staked(entryId, contributor, UNITS);
    }

    function _settle(bytes32 entryId, address holder) private returns (Position storage p) {
        p = _pos[entryId][holder];
        uint256 due = p.staked * _acc[entryId] / ACC;
        p.owed += due - p.debt;
        p.debt = due;
    }
}
