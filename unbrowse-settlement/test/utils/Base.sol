// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {Settlement} from "../../src/Settlement.sol";
import {TestUNB} from "./TestUNB.sol";
import {Merkle} from "./Merkle.sol";

abstract contract Base is Test {
    uint64 internal constant EPOCH = 1 days;
    uint256 internal constant WINDOW = 1 days;
    uint256 internal constant SUPPLY = 1_000_000_000 ether;

    TestUNB internal unb;
    Settlement internal s;

    address internal admin = makeAddr("admin");
    address internal poster = makeAddr("poster");
    address internal council = makeAddr("council");
    address internal arbiter = makeAddr("arbiter");

    address internal payer1 = makeAddr("payer1");
    address internal payer2 = makeAddr("payer2");
    uint256 internal agent1Pk = 0xA11CE;
    uint256 internal agent2Pk = 0xB0B;
    address internal agent1;
    address internal agent2;

    function setUp() public virtual {
        vm.warp(1_790_000_000);
        unb = new TestUNB(SUPPLY);
        s = new Settlement(unb, uint64(block.timestamp), EPOCH, admin, poster, council, arbiter, WINDOW);
        agent1 = vm.addr(agent1Pk);
        agent2 = vm.addr(agent2Pk);
        _deposit(payer1, 1_000 ether);
        _deposit(payer2, 1_000 ether);
    }

    // ── payers and agents

    function _fund(address who, uint256 amount) internal {
        unb.transfer(who, amount);
        vm.prank(who);
        unb.approve(address(s), type(uint256).max);
    }

    function _deposit(address who, uint256 amount) internal {
        _fund(who, amount);
        vm.prank(who);
        s.deposit(amount);
    }

    function _authorize(address wallet, address agent, uint256 cap) internal {
        bytes memory consent = _consent(agent == agent1 ? agent1Pk : agent2Pk, wallet);
        vm.prank(wallet);
        s.authorizeAgent(agent, cap, type(uint64).max, consent);
    }

    /// @dev The agent key's consent to pay from `wallet`.
    function _consent(uint256 pk, address wallet) internal view returns (bytes memory) {
        (uint8 r, bytes32 a, bytes32 b) = vm.sign(pk, s.agentBindingDigest(vm.addr(pk), wallet));
        return abi.encodePacked(a, b, r);
    }

    function _voucher(address agent, address wallet, uint64 epoch, uint256 cumulative)
        internal
        pure
        returns (Settlement.Voucher memory)
    {
        return Settlement.Voucher(agent, wallet, epoch, cumulative, keccak256(abi.encode(agent, epoch, cumulative)));
    }

    function _sign(uint256 pk, Settlement.Voucher memory v) internal view returns (bytes memory) {
        bytes32 digest = s.voucherDigest(v);
        (uint8 r, bytes32 a, bytes32 b) = vm.sign(pk, digest);
        return abi.encodePacked(a, b, r);
    }

    function _one(Settlement.Voucher memory v, bytes memory sig)
        internal
        pure
        returns (Settlement.Voucher[] memory vs, bytes[] memory sigs)
    {
        vs = new Settlement.Voucher[](1);
        sigs = new bytes[](1);
        vs[0] = v;
        sigs[0] = sig;
    }

    // ── time

    function _warpToEpoch(uint64 epoch) internal {
        vm.warp(s.epochStart(epoch) + 1);
    }

    function _openClaims(uint64 epoch) internal {
        vm.prank(council);
        s.approveEpoch(epoch);
        vm.warp(block.timestamp + WINDOW);
    }

    // ── roots

    /// @dev Roots that pay `redeemed` with one contributor leaf, one domain leaf and one network leaf,
    ///      split 60 / 30 / 10 with dust to the contributor.
    function _simpleRoots(uint256 redeemed, address contributor, bytes32 domain, address owner, address operator)
        internal
        view
        returns (Settlement.Roots memory r)
    {
        uint256 web = redeemed * 3_000 / 10_000;
        uint256 net = redeemed * 1_000 / 10_000;
        uint256 con = redeemed - web - net;
        r.contributorRoot = s.contributorLeaf(contributor, con);
        r.contributorTotal = con;
        r.domainRoot = s.domainLeaf(domain, owner, web);
        r.domainTotal = web;
        r.networkRoot = s.networkLeaf(operator, "operator", net);
        r.networkTotal = net;
    }

    function _leaves1(bytes32 a) internal pure returns (bytes32[] memory l) {
        l = new bytes32[](1);
        l[0] = a;
    }

    function _empty() internal pure returns (bytes32[] memory) {
        return new bytes32[](0);
    }

    function _noSource() internal pure returns (Settlement.SourceClaim memory c) {}

    function _root(bytes32[] memory leaves) internal pure returns (bytes32) {
        return Merkle.root(leaves);
    }

    function _proof(bytes32[] memory leaves, uint256 i) internal pure returns (bytes32[] memory) {
        return Merkle.proof(leaves, i);
    }
}
