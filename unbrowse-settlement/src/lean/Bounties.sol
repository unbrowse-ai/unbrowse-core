// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import {SignatureChecker} from "@openzeppelin/contracts/utils/cryptography/SignatureChecker.sol";
import {LeanSettlement, IBurnable} from "./LeanSettlement.sol";
import {FixedDNSSEC} from "./dnssec/FixedDNSSEC.sol";

/// @title Bounties: UNB pledged on a site, released by the pledger's own paid use of a route there (spec §80)
/// @notice Anyone holding UNB, the treasury included, may `pledge` any amount on a site. There is no fee and no deadline.
///         A pledge names the payer wallet whose use releases it: the pledger's own, or one that signed its link to the
///         pledger (`linkDigest`). Each (site, payer wallet) has one pledge record, its first pledger's; pledges on it
///         stack.
///
///         **The release.** Settlement tells this contract of every claimed counting line (R4.33: passed, and paying at
///         least the entry's fee and more than nothing) with its payer and the site the entry's listing names (`paid`).
///         When the payer has an open pledge on that site, the pledge is released to the entry's contributor, on the
///         entry's route. It is one lookup keyed by (site, payer), and no loop. Builders do nothing beyond listing, and a
///         builder can't release a pledge by paying its own route from fresh wallets: only the pledger's own use does.
///
///         On release of `x` UNB (R8.9, R8.10, R8.27): the builder's part `⌊β·x⌋` (`BUILDER_SHARE_BPS`, 50%), less 5% of
///         `x` burned and 5% of `x` to the platform, is staked on the route in the builder's name. The rest,
///         `x − ⌊β·x⌋`, is staked on the route in the pledger's name. Both are ordinary route stake, weighed at the
///         route's early weight when staked (rule 4), that leaves only by unstaking (`unstakeFrom`).
///
///         **Withdrawal.** A pledger may withdraw its open pledge while no entry for its site is live
///         (`LeanSettlement.liveOn`), so it can't take a route's work and then pull the pledge that would pay for it.
///
/// @dev UNAUDITED. No owner, no admin, no reserve, no oracle or price feed, no swap. Escrowed UNB comes in only from
///      pledgers, and leaves only to a pledger (`withdraw`), onto a route as stake through Settlement (`bounty`), and to
///      the platform and the burn on release.
contract Bounties is ReentrancyGuard {
    using SafeERC20 for IERC20;

    uint256 private constant BPS = 10_000;
    /// @notice The burn's and the platform's shares of a release, both taken from the builder's part (`bounty.burn`,
    ///         `bounty.platform`, R8.9).
    uint256 public constant BURN_BPS = 500;
    uint256 public constant PLATFORM_BPS = 500;
    /// @notice β, the builder's part of a release (`bounty.builder_share`, R8.9), in basis points.
    uint256 public constant BUILDER_SHARE_BPS = 5_000;
    address private constant BURN = 0x000000000000000000000000000000000000dEaD;

    /// @notice One pledger's pledge on one site, released by the use of one payer wallet (its key): `open` is the UNB
    ///         escrowed here and waiting.
    struct Pledge {
        address pledger;
        uint256 open;
    }

    LeanSettlement public immutable settlement;
    IERC20 public immutable unb;

    mapping(bytes32 => Pledge) private _pledges;
    /// @notice UNB pledged and open on each site: the board clients sort by.
    mapping(bytes32 => uint256) public openOn;
    /// @notice UNB this contract holds for pledgers: every open pledge.
    uint256 public held;

    /// @notice `pledger` pledged `amount` UNB on `site` (named `name`), released by `payer`'s use; it now holds `open`.
    event Pledged(
        bytes32 indexed site, address indexed payer, address indexed pledger, uint256 amount, uint256 open, string name
    );
    event Withdrawn(bytes32 indexed site, address indexed payer, address indexed pledger, uint256 amount);
    /// @notice `payer`'s use of `entry` released its pledge on `site`, `pledged`: `toBuilder` is staked on `route` in the
    ///         builder's name, `staked` in the pledger's.
    event Released(
        bytes32 indexed site,
        address indexed payer,
        address indexed builder,
        bytes32 entry,
        bytes32 route,
        uint256 pledged,
        uint256 toBuilder,
        uint256 burned,
        uint256 toPlatform,
        uint256 staked
    );

    error BadAmount();
    error NotPledger();
    error NotOpen();
    error SiteLive();
    error NotSettlement();
    error BadLink();

    /// @param settlement_ The Settlement to be deployed next by the same key, naming this contract (`bounties`).
    /// @param unb_ The UNB it settles in: the same token as that Settlement's.
    constructor(LeanSettlement settlement_, IERC20 unb_) {
        settlement = settlement_;
        unb = unb_;
        unb_.forceApprove(address(settlement_), type(uint256).max);
    }

    // ─────────────────────────────────────────────────────────────── naming a pledge

    /// @notice The key a site is pledged on: its name in its one form, hashed, as Listings keys an entry's site
    ///         (`LeanSettlement.entry`'s `domainHash`).
    function siteOf(string calldata name) public view returns (bytes32) {
        return keccak256(FixedDNSSEC(settlement.dnssec()).canonicalDomain(name));
    }

    /// @notice The record a pledge on `site` released by `payer`'s use is kept under.
    function keyOf(bytes32 site, address payer) public pure returns (bytes32) {
        return keccak256(abi.encode(site, payer));
    }

    /// @notice What a payer wallet signs (EIP-191) to let its use release `pledger`'s pledges: the payer signs, since the
    ///         pledger sends the pledge, so nobody can load a busy payer's claims with pledges it never agreed to.
    function linkDigest(address pledger, address payer) public view returns (bytes32) {
        bytes32 h = keccak256(abi.encode("unbrowse/pledge-payer", block.chainid, address(this), pledger, payer));
        return keccak256(abi.encodePacked("\x19Ethereum Signed Message:\n32", h));
    }

    // ─────────────────────────────────────────────────────────────── pledgers

    /// @notice Pledges `amount` UNB, any amount, of the caller's on the site `name`, released by the use of `payer`: the
    ///         caller, or a wallet whose signature `sig` over `linkDigest(caller, payer)` links it to the caller. Pledges
    ///         on one (site, payer) stack into one record, whose pledger is the first to pledge on it.
    function pledge(string calldata name, uint256 amount, address payer, bytes calldata sig) external nonReentrant {
        if (amount == 0) revert BadAmount();
        if (payer != msg.sender && !SignatureChecker.isValidSignatureNow(payer, linkDigest(msg.sender, payer), sig)) {
            revert BadLink();
        }
        bytes32 site = siteOf(name);
        Pledge storage p = _pledges[keyOf(site, payer)];
        if (p.pledger == address(0)) p.pledger = msg.sender;
        else if (p.pledger != msg.sender) revert NotPledger();
        unb.safeTransferFrom(msg.sender, address(this), amount);
        uint256 open = p.open + amount;
        p.open = open;
        openOn[site] += amount;
        held += amount;
        emit Pledged(site, payer, msg.sender, amount, open, name);
    }

    /// @notice Returns the caller's open pledge on `site` released by `payer` in full. Only while no entry for the site is
    ///         live (`LeanSettlement.liveOn`).
    function withdraw(bytes32 site, address payer) external nonReentrant returns (uint256 amount) {
        Pledge storage p = _pledges[keyOf(site, payer)];
        if (p.pledger != msg.sender) revert NotPledger();
        amount = p.open;
        if (amount == 0) revert NotOpen();
        if (settlement.liveOn(site) != 0) revert SiteLive();
        p.open = 0;
        openOn[site] -= amount;
        held -= amount;
        unb.safeTransfer(msg.sender, amount);
        emit Withdrawn(site, payer, msg.sender, amount);
    }

    // ─────────────────────────────────────────────────────────────── the release

    /// @notice Only Settlement, as it claims a counting line (R4.33): `payer` paid a use of `entryId`, an entry of
    ///         `contributor`'s whose listing names `site`, on `route`. Releases `payer`'s open pledge on `site`, if it has
    ///         one, to `contributor` on `route`. Anything else changes nothing; Settlement pays the line either way, and
    ///         calls this under `try`, so nothing here can make a claim revert. It takes no reentrancy lock: a line with
    ///         no pledge behind it, nearly every line, costs one storage read here, and what a release calls
    ///         (Settlement's `bounty`, UNB) never calls back.
    function paid(address payer, bytes32 entryId, address contributor, bytes32 site, bytes32 route) external {
        if (msg.sender != address(settlement)) revert NotSettlement();
        Pledge storage p = _pledges[keyOf(site, payer)];
        uint256 x = p.open;
        if (x == 0) return;
        p.open = 0;
        openOn[site] -= x;
        held -= x;
        (uint256 toBuilder, uint256 burned, uint256 toPlatform, uint256 staked) = split(x);
        if (toBuilder != 0) settlement.bounty(contributor, toBuilder, route);
        if (toPlatform != 0) unb.safeTransfer(settlement.platform(), toPlatform);
        _burn(burned);
        if (staked != 0) settlement.bounty(p.pledger, staked, route);
        emit Released(site, payer, contributor, entryId, route, x, toBuilder, burned, toPlatform, staked);
    }

    /// @notice The split of a release of `x` UNB (R8.9): the builder's net part, the burn, the platform's share, and the
    ///         rest staked in the pledger's name. They add to `x`.
    function split(uint256 x)
        public
        pure
        returns (uint256 toBuilder, uint256 burned, uint256 toPlatform, uint256 staked)
    {
        uint256 part = x * BUILDER_SHARE_BPS / BPS;
        burned = x * BURN_BPS / BPS;
        toPlatform = x * PLATFORM_BPS / BPS;
        toBuilder = part - burned - toPlatform;
        staked = x - part;
    }

    function _burn(uint256 amount) private {
        if (amount == 0) return;
        try IBurnable(address(unb)).burn(amount) {}
        catch {
            unb.safeTransfer(BURN, amount);
        }
    }

    // ─────────────────────────────────────────────────────────────── reading

    /// @notice The pledge on `site` released by `payer`'s use.
    function pledgeOf(bytes32 site, address payer) external view returns (Pledge memory) {
        return _pledges[keyOf(site, payer)];
    }
}
