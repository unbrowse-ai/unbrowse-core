// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {UnbrowseAccount} from "../../src/lean/UnbrowseAccount.sol";
import {IUnbPool} from "../../src/lean/IUnbPool.sol";
import {IIdentityRegistry} from "../../src/lean/Listings.sol";
import {stakesFor} from "../utils/Stakes.sol";
import {TestZone} from "./fixtures/TestZone.sol";

/// A deposit drawn by an EIP-3009 authorisation (spec §75.4): one call, no approval, and the account it credits is
/// part of what the payer signed.
contract DepositWithAuthorizationTest is Test {
    USDC usdc;
    LeanSettlement s;

    uint256 constant PAYER_PK = 0xA11CE;
    address payer;
    address node = makeAddr("node");
    address relayer = makeAddr("relayer");

    function setUp() public {
        vm.warp(TestZone.T);
        usdc = new USDC(6);
        UNB unb = new UNB();
        s = new LeanSettlement(
            usdc, unb, 1 days, 2 ether, 10 ether, 30, makeAddr("platform"), IUnbPool(address(0)), TestZone.anchors(), 14,
            IIdentityRegistry(address(0)), stakesFor(address(this), 1 days)
        );
        payer = vm.addr(PAYER_PK);
        usdc.faucet(payer, 100e6);
    }

    function _sign(uint256 pk, address from, uint256 value, uint256 validBefore, bytes32 nonce) internal view returns (bytes memory) {
        bytes32 structHash = keccak256(
            abi.encode(usdc.RECEIVE_WITH_AUTHORIZATION_TYPEHASH(), from, address(s), value, uint256(0), validBefore, nonce)
        );
        (uint8 v, bytes32 r, bytes32 sg) = vm.sign(pk, keccak256(abi.encodePacked(hex"1901", usdc.DOMAIN_SEPARATOR(), structHash)));
        return abi.encodePacked(r, sg, v);
    }

    function _nonce(address to, bytes32 salt) internal pure returns (bytes32) {
        return keccak256(abi.encode(to, salt));
    }

    function test_aDepositNeedsNoApproval_andAnyoneMaySubmitIt() public {
        bytes32 salt = keccak256("one");
        bytes memory sig = _sign(PAYER_PK, payer, 5e6, block.timestamp + 600, _nonce(payer, salt));
        assertEq(usdc.allowance(payer, address(s)), 0);
        vm.prank(relayer);
        s.depositWithAuthorization(payer, payer, 5e6, block.timestamp + 600, salt, sig);
        (uint256 balance,,) = s.account(payer);
        assertEq(balance, 5e6);
        assertEq(usdc.balanceOf(address(s)), 5e6);
        assertEq(usdc.allowance(payer, address(s)), 0, "no approval was made");
    }

    /// The owner's wallet funds its node's deposit: the node is named in what the owner signed.
    function test_aWalletFundsAnotherAccountsDeposit() public {
        bytes32 salt = keccak256("node");
        bytes memory sig = _sign(PAYER_PK, payer, 3e6, block.timestamp + 600, _nonce(node, salt));
        s.depositWithAuthorization(payer, node, 3e6, block.timestamp + 600, salt, sig);
        (uint256 toNode,,) = s.account(node);
        (uint256 toPayer,,) = s.account(payer);
        assertEq(toNode, 3e6);
        assertEq(toPayer, 0);
    }

    /// Whoever submits it can't move the deposit to an account the payer didn't name.
    function test_aSubmitterCantCreditAnotherAccount() public {
        bytes32 salt = keccak256("node");
        bytes memory sig = _sign(PAYER_PK, payer, 3e6, block.timestamp + 600, _nonce(node, salt));
        vm.prank(relayer);
        vm.expectRevert(bytes("FiatTokenV2: invalid signature"));
        s.depositWithAuthorization(payer, relayer, 3e6, block.timestamp + 600, salt, sig);
    }

    function test_anAuthorisationDepositsOnce() public {
        bytes32 salt = keccak256("once");
        bytes memory sig = _sign(PAYER_PK, payer, 1e6, block.timestamp + 600, _nonce(payer, salt));
        s.depositWithAuthorization(payer, payer, 1e6, block.timestamp + 600, salt, sig);
        vm.expectRevert(bytes("FiatTokenV2: authorization is used or canceled"));
        s.depositWithAuthorization(payer, payer, 1e6, block.timestamp + 600, salt, sig);
    }

    function test_anExpiredAuthorisationIsRefused() public {
        bytes32 salt = keccak256("late");
        uint256 before = block.timestamp + 60;
        bytes memory sig = _sign(PAYER_PK, payer, 1e6, before, _nonce(payer, salt));
        vm.warp(before);
        vm.expectRevert(bytes("FiatTokenV2: authorization is expired"));
        s.depositWithAuthorization(payer, payer, 1e6, before, salt, sig);
    }

    function test_aZeroDepositIsRefused() public {
        vm.expectRevert(LeanSettlement.ZeroAmount.selector);
        s.depositWithAuthorization(payer, payer, 0, block.timestamp + 60, bytes32(0), "");
    }

    /// A node's key delegated by EIP-7702 to UnbrowseAccount has code, so USDC asks it by ERC-1271, and the account
    /// answers for what its own key signed: the delegated key deposits the same way.
    function test_aDelegatedKeyDepositsByItsOwnSignature() public {
        UnbrowseAccount impl = new UnbrowseAccount();
        vm.signAndAttachDelegation(address(impl), PAYER_PK);
        assertGt(payer.code.length, 0);
        bytes32 salt = keccak256("7702");
        bytes memory sig = _sign(PAYER_PK, payer, 2e6, block.timestamp + 600, _nonce(payer, salt));
        s.depositWithAuthorization(payer, payer, 2e6, block.timestamp + 600, salt, sig);
        (uint256 balance,,) = s.account(payer);
        assertEq(balance, 2e6);
    }

    /// The stand-in signs under the domain Arc's USDC uses ("USDC", version "2"), so the node's signing is the same.
    function test_theStandInSignsUnderArcsDomain() public view {
        bytes32 expected = keccak256(
            abi.encode(
                keccak256("EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"),
                keccak256("USDC"),
                keccak256("2"),
                block.chainid,
                address(usdc)
            )
        );
        assertEq(usdc.DOMAIN_SEPARATOR(), expected);
        assertEq(
            usdc.RECEIVE_WITH_AUTHORIZATION_TYPEHASH(),
            0xd099cc98ef71107a616c4f0f941f04c322d8e254fe26b3c6668db87aae413de8,
            "Arc's USDC's typehash, read from the chain"
        );
    }
}
