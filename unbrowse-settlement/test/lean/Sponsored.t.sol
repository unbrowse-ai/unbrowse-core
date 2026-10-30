// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {UnbrowseAccount} from "../../src/lean/UnbrowseAccount.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {LeanSettlementTest} from "./Settlement.t.sol";
import {Merkle} from "../utils/Merkle.sol";

/// Mints with `_safeMint`'s receiver check, as an ERC-721 registry may.
contract SafeMinter {
    mapping(uint256 => address) public ownerOf;
    uint256 public count;

    function register(string calldata) external returns (uint256 id) {
        id = ++count;
        ownerOf[id] = msg.sender;
        if (msg.sender.code.length != 0) {
            (bool ok, bytes memory ret) = msg.sender.call(
                abi.encodeWithSignature("onERC721Received(address,address,uint256,bytes)", msg.sender, address(0), id, "")
            );
            require(ok && ret.length == 32 && bytes4(ret) == bytes4(0x150b7a02), "not a receiver");
        }
    }
}

/// Remembers who called it, and refuses when told.
contract Target {
    address public lastSender;
    uint256 public calls;

    function hit(bool fail) external payable {
        require(!fail, "told to fail");
        lastSender = msg.sender;
        calls++;
    }
}

/// The EIP-7702 delegate as the node uses it: a key delegated to it runs batches it signed, submitted by anyone.
contract UnbrowseAccountTest is Test {
    UnbrowseAccount impl;
    Target target;
    uint256 nodePk = 0xA0DE;
    address node;
    address sponsor = makeAddr("sponsor");

    bytes32 constant CALL_TYPEHASH = keccak256("Call(address to,uint256 value,bytes data)");
    bytes32 constant EXECUTE_TYPEHASH =
        keccak256("Execute(Call[] calls,uint256 nonce,uint256 deadline)Call(address to,uint256 value,bytes data)");

    function setUp() public {
        impl = new UnbrowseAccount();
        target = new Target();
        node = vm.addr(nodePk);
        vm.signAndAttachDelegation(address(impl), nodePk);
        assertEq(node.code, abi.encodePacked(hex"ef0100", address(impl)));
    }

    function _calls(bool fail) internal view returns (UnbrowseAccount.Call[] memory c) {
        c = new UnbrowseAccount.Call[](1);
        c[0] = UnbrowseAccount.Call(address(target), 0, abi.encodeCall(Target.hit, (fail)));
    }

    function _digest(UnbrowseAccount.Call[] memory c, uint256 n, uint256 deadline, uint256 chainId, address at)
        internal
        pure
        returns (bytes32)
    {
        bytes32[] memory each = new bytes32[](c.length);
        for (uint256 i; i < c.length; ++i) {
            each[i] = keccak256(abi.encode(CALL_TYPEHASH, c[i].to, c[i].value, keccak256(c[i].data)));
        }
        bytes32 domain = keccak256(
            abi.encode(
                keccak256("EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"),
                keccak256("UnbrowseAccount"),
                keccak256("1"),
                chainId,
                at
            )
        );
        return keccak256(
            abi.encodePacked("\x19\x01", domain, keccak256(abi.encode(EXECUTE_TYPEHASH, keccak256(abi.encodePacked(each)), n, deadline)))
        );
    }

    function _sig(uint256 pk, bytes32 d) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(pk, d);
        return abi.encodePacked(r, s, v);
    }

    function test_aSignedBatchRunsAsTheNodeAndMovesTheNonce() public {
        UnbrowseAccount.Call[] memory c = _calls(false);
        uint256 deadline = block.timestamp + 600;
        bytes memory sig = _sig(nodePk, _digest(c, 0, deadline, block.chainid, node));
        vm.prank(sponsor);
        UnbrowseAccount(payable(node)).execute(c, deadline, sig);
        assertEq(target.lastSender(), node);
        assertEq(UnbrowseAccount(payable(node)).nonce(), 1);
    }

    function test_aReplayIsRefused() public {
        UnbrowseAccount.Call[] memory c = _calls(false);
        uint256 deadline = block.timestamp + 600;
        bytes memory sig = _sig(nodePk, _digest(c, 0, deadline, block.chainid, node));
        UnbrowseAccount(payable(node)).execute(c, deadline, sig);
        vm.expectRevert(UnbrowseAccount.BadSignature.selector);
        UnbrowseAccount(payable(node)).execute(c, deadline, sig);
    }

    function testFuzz_anotherKeysSignatureIsRefused(uint256 pk) public {
        pk = bound(pk, 1, 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364140);
        vm.assume(pk != nodePk);
        UnbrowseAccount.Call[] memory c = _calls(false);
        uint256 deadline = block.timestamp + 600;
        bytes memory sig = _sig(pk, _digest(c, 0, deadline, block.chainid, node));
        vm.expectRevert(UnbrowseAccount.BadSignature.selector);
        UnbrowseAccount(payable(node)).execute(c, deadline, sig);
    }

    function test_aDeadlineInThePastIsRefused() public {
        UnbrowseAccount.Call[] memory c = _calls(false);
        uint256 deadline = block.timestamp - 1;
        bytes memory sig = _sig(nodePk, _digest(c, 0, deadline, block.chainid, node));
        vm.expectRevert(UnbrowseAccount.Expired.selector);
        UnbrowseAccount(payable(node)).execute(c, deadline, sig);
    }

    function testFuzz_anotherChainsSignatureIsRefused(uint64 chainId) public {
        vm.assume(chainId != block.chainid);
        UnbrowseAccount.Call[] memory c = _calls(false);
        uint256 deadline = block.timestamp + 600;
        bytes memory sig = _sig(nodePk, _digest(c, 0, deadline, chainId, node));
        vm.expectRevert(UnbrowseAccount.BadSignature.selector);
        UnbrowseAccount(payable(node)).execute(c, deadline, sig);
    }

    function test_aHighSSignatureIsRefused() public {
        UnbrowseAccount.Call[] memory c = _calls(false);
        uint256 deadline = block.timestamp + 600;
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(nodePk, _digest(c, 0, deadline, block.chainid, node));
        uint256 n = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141;
        bytes memory flipped = abi.encodePacked(r, bytes32(n - uint256(s)), v == 27 ? uint8(28) : uint8(27));
        vm.expectRevert(UnbrowseAccount.BadSignature.selector);
        UnbrowseAccount(payable(node)).execute(c, deadline, flipped);
    }

    function test_theFirstRevertBubblesAndKeepsTheNonce() public {
        UnbrowseAccount.Call[] memory c = _calls(true);
        uint256 deadline = block.timestamp + 600;
        bytes memory sig = _sig(nodePk, _digest(c, 0, deadline, block.chainid, node));
        vm.expectRevert(bytes("told to fail"));
        UnbrowseAccount(payable(node)).execute(c, deadline, sig);
        assertEq(UnbrowseAccount(payable(node)).nonce(), 0);
    }

    function test_theSelfCallPathWorksOnlyForTheNode() public {
        UnbrowseAccount.Call[] memory c = _calls(false);
        vm.prank(node);
        UnbrowseAccount(payable(node)).execute(c);
        assertEq(target.lastSender(), node);
        vm.prank(sponsor);
        vm.expectRevert(UnbrowseAccount.OnlySelf.selector);
        UnbrowseAccount(payable(node)).execute(c);
    }

    function test_theReceiversWork() public {
        SafeMinter reg = new SafeMinter();
        UnbrowseAccount.Call[] memory c = new UnbrowseAccount.Call[](1);
        c[0] = UnbrowseAccount.Call(address(reg), 0, abi.encodeCall(SafeMinter.register, ("data:,")));
        uint256 deadline = block.timestamp + 600;
        UnbrowseAccount(payable(node)).execute(c, deadline, _sig(nodePk, _digest(c, 0, deadline, block.chainid, node)));
        assertEq(reg.ownerOf(1), node, "a safe mint to the delegated key lands");
        UnbrowseAccount a = UnbrowseAccount(payable(node));
        assertTrue(a.supportsInterface(0x150b7a02) && a.supportsInterface(0x4e2312e0) && a.supportsInterface(0x01ffc9a7));
        (bool ok,) = node.call{value: 1}("");
        assertTrue(ok, "takes the native coin");
        bytes32 h = keccak256("anything");
        assertEq(a.isValidSignature(h, _sig(nodePk, h)), bytes4(0x1626ba7e));
        assertEq(a.isValidSignature(h, _sig(0xBEEF, h)), bytes4(0xffffffff));
    }
}

/// The fee credit: granted by anyone, spent on claims before the deposit, never withdrawn.
contract FeeCreditTest is LeanSettlementTest {
    address fresh = makeAddr("fresh");
    address granter = makeAddr("granter");

    function _claimFor(address p, uint256 amount) internal {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, amount, true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = LeanSettlement.Voucher(p, agent, s.epoch(), amount, Merkle.root(leaves));
        s.claim(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
    }

    function test_creditPaysAClaimBeforeTheDeposit() public {
        _fundUsdc(granter, usd(1 ether));
        vm.prank(granter);
        s.grantCredit(fresh, usd(0.5 ether));
        assertEq(s.creditOf(fresh), usd(0.5 ether));
        _authorize(fresh, agent, usd(10 ether), 0);
        _claimFor(fresh, usd(0.2 ether));
        assertEq(s.creditOf(fresh), usd(0.3 ether));
        (uint256 bal,,) = s.account(fresh);
        assertEq(bal, 0);
        // Past the credit, a payer with no deposit can't be drawn on.
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(1, ENTRY_A, usd(0.4 ether), true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = LeanSettlement.Voucher(fresh, agent, s.epoch(), usd(0.6 ether), Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        bytes32[] memory proof = Merkle.proof(leaves, 0);
        vm.expectRevert(LeanSettlement.InsufficientDeposit.selector);
        s.claim(v, sig, ls[0], proof);
        // With a deposit, the credit goes first and the deposit pays the rest.
        _deposit(fresh, usd(1 ether));
        s.claim(v, sig, ls[0], proof);
        assertEq(s.creditOf(fresh), 0);
        (bal,,) = s.account(fresh);
        assertEq(bal, usd(0.9 ether));
    }

    function test_creditIsNeverWithdrawn() public {
        _fundUsdc(granter, usd(1 ether));
        vm.prank(granter);
        s.grantCredit(fresh, usd(1 ether));
        vm.prank(fresh);
        vm.expectRevert(LeanSettlement.InsufficientSpendable.selector);
        s.requestWithdraw(1);
        assertEq(s.spendable(fresh), 0, "spendable is the deposit alone");
    }
}
