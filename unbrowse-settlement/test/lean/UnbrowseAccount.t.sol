// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {ERC721} from "@openzeppelin/contracts/token/ERC721/ERC721.sol";
import {ERC1155} from "@openzeppelin/contracts/token/ERC1155/ERC1155.sol";
import {UnbrowseAccount} from "../../src/lean/UnbrowseAccount.sol";

/// What a call reached: who called, with what value and data. Reverts with `No(tag)` when asked to.
contract Target {
    error No(uint256 tag);

    address public lastSender;
    uint256 public lastValue;
    uint256 public calls;
    uint256[] public tags;

    function hit(uint256 tag) external payable {
        lastSender = msg.sender;
        lastValue = msg.value;
        calls += 1;
        tags.push(tag);
    }

    function refuse(uint256 tag) external pure {
        revert No(tag);
    }
}

/// Calls back into the account it was reached from with the same signed batch, as a reentrant call would.
contract Reenter {
    UnbrowseAccount.Call[] internal _calls;
    uint256 internal _deadline;
    bytes internal _sig;
    bool public tried;
    bool public ran;

    function arm(UnbrowseAccount.Call[] memory calls, uint256 deadline, bytes memory sig) external {
        delete _calls;
        for (uint256 i; i < calls.length; ++i) {
            _calls.push(calls[i]);
        }
        (_deadline, _sig) = (deadline, sig);
    }

    function go() external {
        tried = true;
        try UnbrowseAccount(payable(msg.sender)).execute(_calls, _deadline, _sig) {
            ran = true;
        } catch {}
    }
}

/// An ERC-721 that mints the way the ERC-8004 identity registry does: `_safeMint`, which asks a recipient with code
/// whether it takes the token.
contract SafeMinting721 is ERC721("Identity", "ID") {
    function mint(address to, uint256 id) external {
        _safeMint(to, id);
    }
}

contract Minting1155 is ERC1155("") {
    function mint(address to, uint256 id, uint256 amount) external {
        _mint(to, id, amount, "");
    }

    function mintBatch(address to, uint256[] memory ids, uint256[] memory amounts) external {
        _mintBatch(to, ids, amounts, "");
    }
}

contract UnbrowseAccountTest is Test {
    uint256 constant PK = 0xA11CE;
    uint256 constant OTHER_PK = 0xB0B;
    /// secp256k1's group order: a signature's `s` above half of it is the high form of another signature.
    uint256 constant N = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141;
    bytes32 constant LAYOUT = 0x90dede6095ba29800cf6055730de9d0882e59dfc3b2050f9bf13607e2e46fa00;

    UnbrowseAccount impl;
    address eoa;
    UnbrowseAccount account;
    Target target;
    address sponsor = makeAddr("sponsor");

    function setUp() public {
        vm.warp(1_790_000_000);
        impl = new UnbrowseAccount();
        eoa = vm.addr(PK);
        // A real EIP-7702 delegation: the key's address now runs the delegate's code, on its own storage.
        vm.signAndAttachDelegation(address(impl), PK);
        account = UnbrowseAccount(payable(eoa));
        target = new Target();
    }

    // ─────────────────────────────────────────── helpers

    function _one(uint256 tag) internal view returns (UnbrowseAccount.Call[] memory calls) {
        calls = new UnbrowseAccount.Call[](1);
        calls[0] = UnbrowseAccount.Call(address(target), 0, abi.encodeCall(Target.hit, (tag)));
    }

    /// The EIP-712 digest, written out here apart from the contract's own.
    function _digest(UnbrowseAccount.Call[] memory calls, uint256 n, uint256 deadline, uint256 chainId, address at)
        internal
        pure
        returns (bytes32)
    {
        bytes32[] memory hashes = new bytes32[](calls.length);
        for (uint256 i; i < calls.length; ++i) {
            hashes[i] = keccak256(
                abi.encode(
                    keccak256("Call(address to,uint256 value,bytes data)"), calls[i].to, calls[i].value, keccak256(calls[i].data)
                )
            );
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
        bytes32 structHash = keccak256(
            abi.encode(
                keccak256("Execute(Call[] calls,uint256 nonce,uint256 deadline)Call(address to,uint256 value,bytes data)"),
                keccak256(abi.encodePacked(hashes)),
                n,
                deadline
            )
        );
        return keccak256(abi.encodePacked(hex"1901", domain, structHash));
    }

    function _sign(uint256 pk, bytes32 digest) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(pk, digest);
        return abi.encodePacked(r, s, v);
    }

    /// The account's own key's signature over `calls` at its current nonce, on this chain.
    function _signed(UnbrowseAccount.Call[] memory calls, uint256 deadline) internal view returns (bytes memory) {
        return _sign(PK, _digest(calls, account.nonce(), deadline, block.chainid, eoa));
    }

    // ─────────────────────────────────────────── the signed path

    function test_signedCallsRunAsTheAccountAndSpendTheNonce() public {
        UnbrowseAccount.Call[] memory calls = _one(7);
        uint256 deadline = block.timestamp + 60;
        bytes memory sig = _signed(calls, deadline);
        vm.expectEmit(true, false, false, false, eoa);
        emit UnbrowseAccount.Executed(0);
        vm.prank(sponsor);
        account.execute(calls, deadline, sig);
        assertEq(target.lastSender(), eoa, "the call is the account's, not the sponsor's");
        assertEq(target.calls(), 1);
        assertEq(account.nonce(), 1);
    }

    function test_theDigestIsTheEip712OfTheInterface() public view {
        UnbrowseAccount.Call[] memory calls = new UnbrowseAccount.Call[](2);
        calls[0] = UnbrowseAccount.Call(address(target), 3, hex"deadbeef");
        calls[1] = UnbrowseAccount.Call(address(0x1234), 0, "");
        assertEq(account.executeDigest(calls, 5, 99), _digest(calls, 5, 99, block.chainid, eoa));
        assertEq(
            account.domainSeparator(),
            keccak256(
                abi.encode(
                    keccak256("EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"),
                    keccak256("UnbrowseAccount"),
                    keccak256("1"),
                    block.chainid,
                    eoa
                )
            ),
            "the domain names the account, not the delegate's own address"
        );
    }

    function test_aSignatureReplayIsRefused() public {
        UnbrowseAccount.Call[] memory calls = _one(1);
        uint256 deadline = block.timestamp + 60;
        bytes memory sig = _signed(calls, deadline);
        account.execute(calls, deadline, sig);
        vm.expectRevert(UnbrowseAccount.BadSignature.selector);
        account.execute(calls, deadline, sig);
        assertEq(target.calls(), 1);
    }

    function test_aCallReenteringWithTheSameSignatureIsRefused() public {
        Reenter r = new Reenter();
        UnbrowseAccount.Call[] memory calls = new UnbrowseAccount.Call[](1);
        calls[0] = UnbrowseAccount.Call(address(r), 0, abi.encodeCall(Reenter.go, ()));
        uint256 deadline = block.timestamp + 60;
        bytes memory sig = _signed(calls, deadline);
        r.arm(calls, deadline, sig);
        account.execute(calls, deadline, sig);
        assertTrue(r.tried());
        assertFalse(r.ran(), "the nonce was spent before the calls ran");
        assertEq(account.nonce(), 1);
    }

    function testFuzz_anotherKeysSignatureIsRefused(uint256 pk) public {
        pk = bound(pk, 1, N - 1);
        vm.assume(pk != PK);
        UnbrowseAccount.Call[] memory calls = _one(1);
        uint256 deadline = block.timestamp + 60;
        bytes memory sig = _sign(pk, _digest(calls, 0, deadline, block.chainid, eoa));
        vm.expectRevert(UnbrowseAccount.BadSignature.selector);
        account.execute(calls, deadline, sig);
    }

    function testFuzz_aDeadlineInThePastIsRefused(uint256 ago) public {
        ago = bound(ago, 1, block.timestamp);
        UnbrowseAccount.Call[] memory calls = _one(1);
        uint256 deadline = block.timestamp - ago;
        bytes memory sig = _signed(calls, deadline);
        vm.expectRevert(UnbrowseAccount.Expired.selector);
        account.execute(calls, deadline, sig);
        // Up to the deadline's own second it still runs.
        vm.warp(deadline);
        account.execute(calls, deadline, sig);
        assertEq(target.calls(), 1);
    }

    function testFuzz_anotherChainsSignatureIsRefused(uint64 other) public {
        vm.assume(other != block.chainid && other != 0);
        UnbrowseAccount.Call[] memory calls = _one(1);
        uint256 deadline = block.timestamp + 60;
        bytes memory sig = _sign(PK, _digest(calls, 0, deadline, other, eoa));
        vm.expectRevert(UnbrowseAccount.BadSignature.selector);
        account.execute(calls, deadline, sig);
        // The same signature is good on the chain it names.
        vm.chainId(other);
        account.execute(calls, deadline, sig);
        assertEq(target.calls(), 1);
    }

    function test_aSignatureForAnotherAccountIsRefused() public {
        uint256 pk2 = 0xC0FFEE;
        address eoa2 = vm.addr(pk2);
        vm.signAndAttachDelegation(address(impl), pk2);
        UnbrowseAccount.Call[] memory calls = _one(1);
        uint256 deadline = block.timestamp + 60;
        // The first account's own signature, sent to the second.
        bytes memory sig = _signed(calls, deadline);
        vm.expectRevert(UnbrowseAccount.BadSignature.selector);
        UnbrowseAccount(payable(eoa2)).execute(calls, deadline, sig);
        // The second key signing the first account's domain is no good on either.
        bytes memory crossed = _sign(pk2, _digest(calls, 0, deadline, block.chainid, eoa));
        vm.expectRevert(UnbrowseAccount.BadSignature.selector);
        account.execute(calls, deadline, crossed);
        vm.expectRevert(UnbrowseAccount.BadSignature.selector);
        UnbrowseAccount(payable(eoa2)).execute(calls, deadline, crossed);
    }

    function test_theDelegateItselfRunsNothing() public {
        UnbrowseAccount.Call[] memory calls = _one(1);
        uint256 deadline = block.timestamp + 60;
        // No key is the delegate's own address, so no signature recovers to it.
        bytes memory sig = _sign(PK, _digest(calls, 0, deadline, block.chainid, address(impl)));
        vm.expectRevert(UnbrowseAccount.BadSignature.selector);
        impl.execute(calls, deadline, sig);
        vm.expectRevert(UnbrowseAccount.NotSelf.selector);
        impl.execute(calls);
    }

    function test_onlyTheLowSFormIsAccepted() public {
        UnbrowseAccount.Call[] memory calls = _one(1);
        uint256 deadline = block.timestamp + 60;
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(PK, _digest(calls, 0, deadline, block.chainid, eoa));
        // The same signature in its high-s form recovers the same key, and is refused.
        bytes memory high = abi.encodePacked(r, bytes32(N - uint256(s)), v == 27 ? uint8(28) : uint8(27));
        assertEq(ecrecover(_digest(calls, 0, deadline, block.chainid, eoa), v == 27 ? 28 : 27, r, bytes32(N - uint256(s))), eoa);
        vm.expectRevert(UnbrowseAccount.BadSignature.selector);
        account.execute(calls, deadline, high);
        account.execute(calls, deadline, abi.encodePacked(r, s, v));
    }

    function testFuzz_aBadlyShapedSignatureIsRefused(bytes calldata sig) public {
        UnbrowseAccount.Call[] memory calls = _one(1);
        vm.expectRevert(UnbrowseAccount.BadSignature.selector);
        account.execute(calls, block.timestamp, sig);
    }

    function testFuzz_aSignatureOverOtherCallsIsRefused(uint256 tag, uint256 forged) public {
        vm.assume(tag != forged);
        uint256 deadline = block.timestamp + 60;
        bytes memory sig = _signed(_one(tag), deadline);
        vm.expectRevert(UnbrowseAccount.BadSignature.selector);
        account.execute(_one(forged), deadline, sig);
        // Nor a later deadline than the one signed.
        vm.expectRevert(UnbrowseAccount.BadSignature.selector);
        account.execute(_one(tag), deadline + 1, sig);
    }

    // ─────────────────────────────────────────── running the batch

    function testFuzz_aBatchRunsInOrderWithItsValues(uint8 n, uint96 value) public {
        n = uint8(bound(n, 1, 8));
        vm.deal(eoa, uint256(value) * n);
        UnbrowseAccount.Call[] memory calls = new UnbrowseAccount.Call[](n);
        for (uint256 i; i < n; ++i) {
            calls[i] = UnbrowseAccount.Call(address(target), value, abi.encodeCall(Target.hit, (i)));
        }
        uint256 deadline = block.timestamp + 60;
        bytes memory sig = _signed(calls, deadline);
        vm.prank(sponsor);
        account.execute(calls, deadline, sig);
        assertEq(target.calls(), n);
        for (uint256 i; i < n; ++i) {
            assertEq(target.tags(i), i);
        }
        assertEq(address(target).balance, uint256(value) * n, "the value is the account's own");
        assertEq(eoa.balance, 0);
    }

    function test_theFirstRevertRevertsTheBatchWithItsReason() public {
        UnbrowseAccount.Call[] memory calls = new UnbrowseAccount.Call[](3);
        calls[0] = UnbrowseAccount.Call(address(target), 0, abi.encodeCall(Target.hit, (1)));
        calls[1] = UnbrowseAccount.Call(address(target), 0, abi.encodeCall(Target.refuse, (42)));
        calls[2] = UnbrowseAccount.Call(address(target), 0, abi.encodeCall(Target.refuse, (43)));
        uint256 deadline = block.timestamp + 60;
        bytes memory sig = _signed(calls, deadline);
        vm.expectRevert(abi.encodeWithSelector(Target.No.selector, 42));
        account.execute(calls, deadline, sig);
        assertEq(target.calls(), 0, "the first call is undone with the rest");
        assertEq(account.nonce(), 0, "and the nonce with it, so the batch can be fixed and signed again");
    }

    function test_theSelfCallPathWorksForTheAccountOnly() public {
        UnbrowseAccount.Call[] memory calls = _one(9);
        vm.prank(eoa);
        account.execute(calls);
        assertEq(target.lastSender(), eoa);
        assertEq(account.nonce(), 0, "the key's own transaction spends no signed nonce");
        vm.prank(sponsor);
        vm.expectRevert(UnbrowseAccount.NotSelf.selector);
        account.execute(calls);
    }

    function test_theNonceLivesInItsNamespacedSlot() public {
        // Something an earlier delegate left in the account's first slots is never read as the nonce.
        vm.store(eoa, bytes32(0), bytes32(uint256(77)));
        assertEq(account.nonce(), 0);
        UnbrowseAccount.Call[] memory calls = _one(1);
        account.execute(calls, block.timestamp, _signed(calls, block.timestamp));
        assertEq(uint256(vm.load(eoa, LAYOUT)), 1);
        assertEq(uint256(vm.load(eoa, bytes32(0))), 77);
        assertEq(
            LAYOUT,
            keccak256(abi.encode(uint256(keccak256("unbrowse.account.v1")) - 1)) & ~bytes32(uint256(0xff)),
            "the ERC-7201 formula"
        );
    }

    // ─────────────────────────────────────────── signatures and receiving

    function test_isValidSignatureIsTheKeysOwn() public view {
        bytes32 h = keccak256("anything");
        assertEq(account.isValidSignature(h, _sign(PK, h)), bytes4(0x1626ba7e));
        assertEq(account.isValidSignature(h, _sign(OTHER_PK, h)), bytes4(0xffffffff));
        assertEq(account.isValidSignature(h, hex"00"), bytes4(0xffffffff));
    }

    function test_theAccountTakesTokensAndTheNativeCoin() public {
        SafeMinting721 nft = new SafeMinting721();
        nft.mint(eoa, 1);
        assertEq(nft.ownerOf(1), eoa, "a safe mint, as the identity registry's register makes");
        Minting1155 multi = new Minting1155();
        multi.mint(eoa, 1, 5);
        uint256[] memory ids = new uint256[](2);
        uint256[] memory amounts = new uint256[](2);
        (ids[0], ids[1], amounts[0], amounts[1]) = (2, 3, 1, 2);
        multi.mintBatch(eoa, ids, amounts);
        assertEq(multi.balanceOf(eoa, 3), 2);
        vm.deal(sponsor, 1 ether);
        vm.prank(sponsor);
        (bool ok,) = eoa.call{value: 1 ether}("");
        assertTrue(ok, "gas sent to the account arrives");
        assertEq(eoa.balance, 1 ether);
        assertTrue(account.supportsInterface(0x01ffc9a7));
        assertTrue(account.supportsInterface(0x150b7a02));
        assertTrue(account.supportsInterface(0x4e2312e0));
        assertFalse(account.supportsInterface(0xffffffff));
    }
}
