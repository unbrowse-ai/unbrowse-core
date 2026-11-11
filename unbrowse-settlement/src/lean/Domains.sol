// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import {LeanSettlement} from "./LeanSettlement.sol";
import {FixedDNSSEC} from "./dnssec/FixedDNSSEC.sol";

/// @title Domain proofs: who a domain's escrow and site powers belong to (R4.14, R4.17)
/// @notice A domain is proven by DNSSEC alone, and this contract keeps the result for Settlement, which holds the escrow
///         and pays the site share wherever `payee` says.
///
///         `claimEscrow` checks a DNSSEC chain ending in a TXT record at `_unbrowse.<domain>` that names the wallet,
///         with ENS's verifier this contract makes in its constructor (`FixedDNSSEC`). `escrowWait` epochs after the
///         proof, `releaseEscrow` pays the escrow to the wallet, and `payee` names it, so later site shares are paid to
///         it as lines are claimed. The proven wallet sets the domain's site policy (R4.17).
///
///         A domain whose zone isn't signed can't be proven: its owner enables DNSSEC to claim, and its site share
///         accrues in escrow until then. The HTTP witnesses that once proved such a domain are gone (owner's decision,
///         2026-11-11): see the package's MIGRATION.md.
///
/// @dev   Deployed just before Settlement, naming the address Settlement will have; Settlement's constructor checks it.
///        Settlement is immutable and has no admin, and neither has this: every rule is fixed at deployment (R10.3).
///        It is a contract of its own because Settlement had no room left under EIP-170.
contract Domains is ReentrancyGuard {
    // ─────────────────────────────────────────────────────────────── parameters (Annex A)

    /// @notice Hosts a site policy may list (`routes.site_hosts_max`, R4.17).
    uint256 public constant HOSTS_MAX = 64;

    // ─────────────────────────────────────────────────────────────── types

    /// @notice A domain's wallet. `since` is the epoch the proof naming it was accepted; `inception` the DNSSEC
    ///         signature's, so only a proof signed after it may name another wallet.
    struct Site {
        address wallet;
        uint64 since;
        uint32 inception;
    }

    /// @notice R4.17's site policy: a floor on the detail fee for the domain's routes, an execute price, a delisting,
    ///         and the hosts its routes call. Stored for clients, which honour it.
    struct Policy {
        uint256 floor;
        uint256 executePrice;
        bool delisted;
        string[] hosts;
    }

    // ─────────────────────────────────────────────────────────────── state

    LeanSettlement public immutable settlement;
    /// @notice The DNSSEC verifier, ENS's oracle with its algorithms fixed and no owner (`FixedDNSSEC`), made here.
    address public immutable dnssec;
    /// @notice A proven domain's wait before its escrow is released and its site share paid to it (R4.14,
    ///         `escrow.wait`), in epochs from the proof that named its wallet.
    uint64 public immutable escrowWait;
    uint64 public immutable epochBlocks;

    mapping(bytes32 => Site) private _sites;
    mapping(bytes32 => Policy) private _policies;

    // ─────────────────────────────────────────────────────────────── events

    event DomainProven(bytes32 indexed domainHash, string domain, address indexed wallet, uint64 releaseAt);
    event EscrowClaimed(bytes32 indexed domainHash, address indexed owner, uint256 amount);
    event SitePolicySet(bytes32 indexed domainHash, uint256 floor, uint256 executePrice, bool delisted, string[] hosts);

    // ─────────────────────────────────────────────────────────────── errors

    error DomainUnproven();
    error TooEarly();
    error ZeroAmount();
    error ZeroAddress();
    error StaleProof();
    error NotTheOwner();
    error BadHost();

    /// @param settlement_ The Settlement deployed next by the same key, which checks it is named here.
    /// @param anchors_ The DNSSEC trust anchors, the root's DS records in wire form (`chain::ROOT_ANCHORS`).
    /// @param escrowWait_ The epochs between a domain's proof and its escrow's release.
    /// @param epochBlocks_ Settlement's epoch, in blocks (R1.28); Settlement checks it is its own.
    constructor(LeanSettlement settlement_, bytes memory anchors_, uint64 escrowWait_, uint64 epochBlocks_) {
        if (address(settlement_) == address(0)) revert ZeroAddress();
        if (epochBlocks_ == 0) revert ZeroAmount();
        settlement = settlement_;
        dnssec = address(new FixedDNSSEC(anchors_));
        escrowWait = escrowWait_;
        epochBlocks = epochBlocks_;
    }

    function epoch() public view returns (uint64) {
        return uint64(block.number / epochBlocks);
    }

    function _canon(string calldata domain) private view returns (bytes memory) {
        return FixedDNSSEC(dnssec).canonicalDomain(domain);
    }

    // ─────────────────────────────────────────────────────────────── the DNSSEC proof (R4.14)

    /// @notice Proves the wallet a domain's escrow is paid to with DNSSEC (R4.14). Anyone may submit the proof: a DNSSEC
    ///         chain, in the form ENS's `verifyRRSet` takes, ending in the TXT record set at `_unbrowse.<domain>`, one
    ///         string of which is `wallet=0x` and the wallet's 40 hex digits. `escrowWait` epochs after a wallet is
    ///         first proven, the escrow so far is released to it and later shares are paid to it as they are claimed.
    ///         Only a proof signed later than the last one accepted may name another wallet; one that does starts the
    ///         wait again and clears the site policy the last wallet set. A later proof of the same wallet only moves the
    ///         inception on. The name proven is the one claimed, exactly: each host under a domain proves its own.
    function claimEscrow(string calldata domain, bytes calldata proof) external {
        bytes memory name = _canon(domain);
        bytes32 h = keccak256(name);
        (address wallet, uint32 inception) = FixedDNSSEC(dnssec).walletOf(name, proof);
        Site storage st = _sites[h];
        bool newer;
        unchecked {
            newer = int32(inception - st.inception) > 0; // serial-number order (RFC 1982), as DNSSEC compares times
        }
        if (st.wallet == wallet) {
            if (newer) st.inception = inception;
            return;
        } else if (st.wallet != address(0) && !newer) {
            revert StaleProof();
        } else if (st.wallet != address(0)) {
            delete _policies[h];
        }
        st.wallet = wallet;
        st.since = epoch();
        st.inception = inception;
        emit DomainProven(h, string(name), wallet, epoch() + escrowWait);
    }

    // ─────────────────────────────────────────────────────────────── the escrow (R4.13, R4.14)

    /// @notice Pays a domain's escrow to its wallet, all of it, once `escrowWait` epochs have passed since the proof
    ///         that named the wallet. Anyone may.
    function releaseEscrow(string calldata domain) external nonReentrant {
        bytes32 h = keccak256(_canon(domain));
        Site storage st = _sites[h];
        if (st.wallet == address(0)) revert DomainUnproven();
        if (epoch() < st.since + escrowWait) revert TooEarly();
        uint256 amount = settlement.escrow(h);
        if (amount == 0) revert ZeroAmount();
        settlement.payEscrow(h, st.wallet, amount);
        emit EscrowClaimed(h, st.wallet, amount);
    }

    /// @notice Whom Settlement pays a domain's site share to as a line is claimed: its wallet once its wait has passed,
    ///         else nobody, and the share accrues to the escrow.
    function payee(bytes32 domainHash) external view returns (address) {
        Site storage st = _sites[domainHash];
        if (st.wallet == address(0) || epoch() < st.since + escrowWait) return address(0);
        return st.wallet;
    }

    /// @notice A domain's wallet, the epoch its escrow is released to it from, and the DNSSEC proof's inception; all
    ///         zero for a domain not proven.
    function siteOf(string calldata domain) external view returns (address wallet, uint64 releaseAt, uint32 inception) {
        Site storage st = _sites[keccak256(_canon(domain))];
        if (st.wallet == address(0)) return (address(0), 0, 0);
        return (st.wallet, st.since + escrowWait, st.inception);
    }

    // ─────────────────────────────────────────────────────────────── site policy (R4.17)

    /// @notice Sets the domain's site policy, by its wallet (R4.17): a floor on the detail fee for its routes, an
    ///         execute price, a delisting, and up to `HOSTS_MAX` hosts its routes call (R2.27 (b)), each an exact host
    ///         in lowercase ASCII, optionally with a path prefix that starts with `/`, with no wildcard. A proven wallet
    ///         may set it from its proof, during the escrow's wait or after it.
    function setSitePolicy(
        string calldata domain,
        uint256 floor,
        uint256 executePrice,
        bool delisted,
        string[] calldata hosts
    ) external {
        bytes32 h = keccak256(_canon(domain));
        Site storage st = _sites[h];
        if (st.wallet == address(0) || msg.sender != st.wallet) revert NotTheOwner();
        if (hosts.length > HOSTS_MAX) revert BadHost();
        Policy storage p = _policies[h];
        p.floor = floor;
        p.executePrice = executePrice;
        p.delisted = delisted;
        delete p.hosts;
        for (uint256 i; i < hosts.length; ++i) {
            _checkHost(hosts[i]);
            p.hosts.push(hosts[i]);
        }
        emit SitePolicySet(h, floor, executePrice, delisted, hosts);
    }

    /// @dev An exact host in lowercase ASCII, labels of letters, digits and '-' between dots, then optionally a path
    ///      prefix: '/' and printable ASCII, never '*'.
    function _checkHost(string calldata host) private pure {
        bytes calldata b = bytes(host);
        if (b.length == 0 || b.length > 512) revert BadHost();
        bool start = true;
        uint256 i;
        for (; i < b.length; ++i) {
            bytes1 c = b[i];
            if (c == "/") break;
            if (c == ".") {
                if (start) revert BadHost();
                start = true;
            } else if ((c >= "a" && c <= "z") || (c >= "0" && c <= "9") || c == "-") {
                start = false;
            } else {
                revert BadHost();
            }
        }
        if (start) revert BadHost();
        for (; i < b.length; ++i) {
            bytes1 c = b[i];
            if (c <= " " || c > "~" || c == "*") revert BadHost();
        }
    }

    function policyOf(string calldata domain)
        external
        view
        returns (uint256 floor, uint256 executePrice, bool delisted, string[] memory hosts)
    {
        Policy storage p = _policies[keccak256(_canon(domain))];
        return (p.floor, p.executePrice, p.delisted, p.hosts);
    }
}
