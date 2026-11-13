// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import {LeanClaims} from "../utils/LeanClaims.sol";
import {Permit2Code} from "../utils/Permit2Code.sol";
import {Permit2Pull} from "../../src/lean/Permit2Pull.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {CoinStakes} from "../../src/coins/CoinStakes.sol";
import {CoinBounties} from "../../src/coins/CoinBounties.sol";
import {ICoinStakes, IRouteCoins} from "../../src/coins/ICoins.sol";

/// @dev What the tests read of Permit2 beside the transfer: its allowances and its nonces.
interface IPermit2Views {
    function allowance(address user, address token, address spender)
        external
        view
        returns (uint160 amount, uint48 expiration, uint48 nonce);
    function nonceBitmap(address owner, uint256 word) external view returns (uint256);
    function DOMAIN_SEPARATOR() external view returns (bytes32);
}

/// @dev A smart account that signs as ERC-1271 says: valid when its owner's key signed the digest, unless it refuses.
contract Wallet1271 {
    address public immutable owner;
    bool public refusing;

    constructor(address owner_) {
        owner = owner_;
    }

    function refuse() external {
        refusing = true;
    }

    function approve(IERC20 token, address spender) external {
        token.approve(spender, type(uint256).max);
    }

    function isValidSignature(bytes32 digest, bytes calldata sig) external view returns (bytes4) {
        if (refusing) return 0xffffffff;
        (address signer, ECDSA.RecoverError err,) = ECDSA.tryRecover(digest, sig);
        return err == ECDSA.RecoverError.NoError && signer == owner ? bytes4(0x1626ba7e) : bytes4(0xffffffff);
    }
}

/// @dev Same selector as ISignatureTransfer.permitWitnessTransferFrom, accepting and ignoring it.
contract FakePermit2Exact {
    struct TokenPermissions {
        address token;
        uint256 amount;
    }

    struct PermitTransferFrom {
        TokenPermissions permitted;
        uint256 nonce;
        uint256 deadline;
    }

    struct SignatureTransferDetails {
        address to;
        uint256 requestedAmount;
    }

    function permitWitnessTransferFrom(
        PermitTransferFrom calldata,
        SignatureTransferDetails calldata,
        address,
        bytes32,
        string calldata,
        bytes calldata
    ) external {}
}

/// @dev An ERC-1271 wallet that tries to trade inside its own signature check, and accepts only if that worked.
contract Reentering1271 {
    RouteCoins internal immutable coins;
    address internal immutable coin;

    constructor(RouteCoins coins_, address coin_) {
        (coins, coin) = (coins_, coin_);
    }

    function approve(IERC20 token, address spender) external {
        token.approve(spender, type(uint256).max);
    }

    function isValidSignature(bytes32, bytes calldata) external returns (bytes4) {
        try coins.buy(coin, 1 ether, 0, block.timestamp, address(this)) returns (uint256) {
            return 0x1626ba7e;
        } catch {
            return 0xffffffff;
        }
    }
}

/// @notice `arc.permit2`: each payment the contracts take by allowance can be taken by a Permit2 signature instead
///         (`LeanSettlement.depositWithPermit`, `RouteCoins.buyWithPermit` and `launchWithPermit`,
///         `CoinStakes.stakeWithPermit`, `CoinBounties.postWithPermit`), through Arc's own Permit2, its deployed code
///         run here at its canonical address. The security review's seven requirements, each tested:
///         1. the signature is bound by a witness to what it pays for, and one for another id is refused;
///         2. exactly the signed token and amount are pulled: another token, or more or less, is refused;
///         3. the chain and Permit2 are the real ones: a signature for another chain or verifying contract is refused,
///            and every contract names the canonical Permit2, set at deployment, never by a caller;
///         4. a front-runner who submits the signature first carries out the signer's intent exactly, for the signer;
///            the signer's own call then reverts on the spent nonce, and nothing happens twice;
///         5. no allowance to the contracts stands, and nothing of the signer's is left in Permit2 or the contract;
///         6. Permit2 verifies the signature itself: an ERC-1271 wallet's works, and a wallet that refuses is refused;
///         7. a zero or past deadline is refused, and a nonce is spent only when the transfer happens.
///         Tokens only ever go to the contract, for the signer: a signature for another spender or by another owner is
///         refused.
contract Permit2PaymentsTest is LeanClaims {
    uint256 internal constant ALICE_PK = 0xA11CE5;
    uint256 internal constant FEE = 1e6;
    address internal alice;
    address internal lister;
    address internal relayer = makeAddr("relayer");
    address internal mallory = makeAddr("mallory");
    bytes32 internal entryA;
    bytes32 internal entryB;
    address internal coinA;
    IPermit2Views internal p2 = IPermit2Views(Permit2Code.ADDRESS);

    bytes4 internal constant INVALID_SIGNER = bytes4(keccak256("InvalidSigner()"));
    bytes4 internal constant INVALID_NONCE = bytes4(keccak256("InvalidNonce()"));
    bytes4 internal constant SIGNATURE_EXPIRED = bytes4(keccak256("SignatureExpired(uint256)"));
    bytes4 internal constant INVALID_CONTRACT_SIGNATURE = bytes4(keccak256("InvalidContractSignature()"));

    string internal constant DEPOSIT_WITNESS =
        "Deposit witness)Deposit(address account,uint256 amount)TokenPermissions(address token,uint256 amount)";
    string internal constant BUY_WITNESS = "CoinBuy witness)CoinBuy(address coin,uint256 unbIn,uint256 minCoins)"
        "TokenPermissions(address token,uint256 amount)";
    string internal constant LAUNCH_WITNESS = "CoinLaunch witness)CoinLaunch(bytes32 entryId,uint256 unbIn,uint256 minCoins)"
        "TokenPermissions(address token,uint256 amount)";
    string internal constant STAKE_WITNESS =
        "CoinStake witness)CoinStake(address coin,uint256 amount,uint64 delay)TokenPermissions(address token,uint256 amount)";
    string internal constant POST_WITNESS = "BountyPost witness)BountyPost(bytes32 site,uint256 amount,uint256 limitPrice,"
        "uint64 deadline)TokenPermissions(address token,uint256 amount)";

    function setUp() public {
        _setUpLean(6, 1_000_000e6, 100_000_000 ether);
        alice = vm.addr(ALICE_PK);
        lister = _wallet("lister");
        entryA = _list(lister, "entry-a", "shop.example", FEE);
        entryB = _list(lister, "entry-b", "shop.example", FEE);
        coinA = _launch(entryA, lister, 1_000 ether);
        usdc.faucet(alice, 1_000e6);
        unb.faucet(alice, 1_000_000 ether);
        // The one approval Permit2 asks of a wallet, per token: to Permit2, never to these contracts.
        vm.startPrank(alice);
        usdc.approve(address(p2), type(uint256).max);
        unb.approve(address(p2), type(uint256).max);
        vm.stopPrank();
        vm.prank(lister);
        unb.approve(address(p2), type(uint256).max);
    }

    // ─────────────────────────────────────────── signing

    function _domain() internal view returns (bytes32) {
        return Permit2Code.domain(block.chainid, address(p2));
    }

    function _sign(
        uint256 pk,
        bytes32 separator,
        address token,
        uint256 amount,
        address spender,
        uint256 nonce,
        uint256 deadline,
        bytes32 witness,
        string memory witnessType
    ) internal pure returns (bytes memory) {
        bytes32 d = Permit2Code.digest(separator, token, amount, spender, nonce, deadline, witness, witnessType);
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(pk, d);
        return abi.encodePacked(r, ss, v);
    }

    function _depositWitness(address account, uint256 amount) internal view returns (bytes32) {
        return keccak256(abi.encode(s.DEPOSIT_TYPEHASH(), account, amount));
    }

    /// Alice's signature for a deposit of `amount` to her own account.
    function _depositSig(uint256 amount, uint256 nonce, uint256 deadline) internal view returns (bytes memory) {
        return _sign(
            ALICE_PK,
            _domain(),
            address(usdc),
            amount,
            address(s),
            nonce,
            deadline,
            _depositWitness(alice, amount),
            DEPOSIT_WITNESS
        );
    }

    function _buySig(uint256 pk, address coin, uint256 unbIn, uint256 minCoins, uint256 nonce, uint256 deadline)
        internal
        view
        returns (bytes memory)
    {
        bytes32 w = keccak256(abi.encode(coins.BUY_TYPEHASH(), coin, unbIn, minCoins));
        return _sign(pk, _domain(), address(unb), unbIn, address(coins), nonce, deadline, w, BUY_WITNESS);
    }

    function _spent(address owner, uint256 nonce) internal view returns (bool) {
        return p2.nonceBitmap(owner, nonce >> 8) & (1 << (nonce & 0xff)) != 0;
    }

    /// Requirement 5: nothing stands after the call: no allowance from `owner` to `spender`, by the token or by
    /// Permit2, and Permit2 holds none of `token`.
    function _nothingStands(address owner, IERC20 token, address spender) internal view {
        assertEq(token.allowance(owner, spender), 0, "no allowance to the contract");
        (uint160 amount, uint48 expiration, uint48 nonce) = p2.allowance(owner, address(token), spender);
        assertEq(uint256(amount) + expiration + nonce, 0, "no Permit2 allowance to the contract");
        assertEq(token.balanceOf(address(p2)), 0, "Permit2 holds nothing");
    }

    // ─────────────────────────────────────────── deposits

    function test_a_deposit_by_signature_credits_the_signer_and_leaves_nothing_standing() public {
        uint256 deadline = block.timestamp + 1 hours;
        bytes memory sig = _depositSig(50e6, 7, deadline);
        uint256 held = usdc.balanceOf(address(s));
        vm.prank(relayer);
        s.depositWithPermit(alice, 50e6, 7, deadline, sig);
        (uint256 balance,,) = s.account(alice);
        assertEq(balance, 50e6, "the signer's account");
        (uint256 relayed,,) = s.account(relayer);
        assertEq(relayed, 0, "never the submitter's");
        assertEq(usdc.balanceOf(alice), 950e6, "exactly the amount signed, from the signer");
        assertEq(usdc.balanceOf(address(s)) - held, 50e6, "to the contract");
        assertTrue(_spent(alice, 7));
        _nothingStands(alice, usdc, address(s));
    }

    /// Requirement 1 and the owner rule: the witness names the account and the amount, so a signature can't be spent on
    /// another account, and a signature of Alice's names no other owner.
    function test_a_deposit_signature_is_for_its_own_account_alone() public {
        uint256 deadline = block.timestamp + 1 hours;
        address bob = makeAddr("bob");
        usdc.faucet(bob, 100e6);
        vm.prank(bob);
        usdc.approve(address(p2), type(uint256).max);
        bytes memory sig = _depositSig(50e6, 1, deadline);
        vm.expectRevert(INVALID_SIGNER);
        s.depositWithPermit(bob, 50e6, 1, deadline, sig);
        // A signature over another account's witness, Alice's key, her tokens: refused as well.
        bytes memory forBob =
            _sign(ALICE_PK, _domain(), address(usdc), 50e6, address(s), 1, deadline, _depositWitness(bob, 50e6), DEPOSIT_WITNESS);
        vm.expectRevert(INVALID_SIGNER);
        s.depositWithPermit(alice, 50e6, 1, deadline, forBob);
        assertFalse(_spent(alice, 1));
    }

    /// Requirement 2: exactly the signed token and amount. A signature over UNB pays no USDC; one over 50 pays neither
    /// 51 nor 49.
    function test_a_deposit_takes_exactly_the_signed_token_and_amount() public {
        uint256 deadline = block.timestamp + 1 hours;
        bytes memory otherToken = _sign(
            ALICE_PK, _domain(), address(unb), 50e6, address(s), 2, deadline, _depositWitness(alice, 50e6), DEPOSIT_WITNESS
        );
        vm.expectRevert(INVALID_SIGNER);
        s.depositWithPermit(alice, 50e6, 2, deadline, otherToken);
        bytes memory sig = _depositSig(50e6, 2, deadline);
        vm.expectRevert(INVALID_SIGNER);
        s.depositWithPermit(alice, 51e6, 2, deadline, sig);
        vm.expectRevert(INVALID_SIGNER);
        s.depositWithPermit(alice, 49e6, 2, deadline, sig);
        s.depositWithPermit(alice, 50e6, 2, deadline, sig);
        assertEq(usdc.balanceOf(alice), 950e6);
    }

    /// Requirement 3: the domain is Permit2's own on this chain. A signature under another chain's ID or another
    /// verifying contract is refused, and each contract names the canonical Permit2, fixed at deployment.
    function test_a_signature_for_another_chain_or_permit2_is_refused() public {
        uint256 deadline = block.timestamp + 1 hours;
        bytes32 w = _depositWitness(alice, 50e6);
        bytes memory otherChain = _sign(
            ALICE_PK,
            Permit2Code.domain(block.chainid + 1, address(p2)),
            address(usdc),
            50e6,
            address(s),
            3,
            deadline,
            w,
            DEPOSIT_WITNESS
        );
        vm.expectRevert(INVALID_SIGNER);
        s.depositWithPermit(alice, 50e6, 3, deadline, otherChain);
        bytes memory otherVerifier = _sign(
            ALICE_PK,
            Permit2Code.domain(block.chainid, makeAddr("another permit2")),
            address(usdc),
            50e6,
            address(s),
            3,
            deadline,
            w,
            DEPOSIT_WITNESS
        );
        vm.expectRevert(INVALID_SIGNER);
        s.depositWithPermit(alice, 50e6, 3, deadline, otherVerifier);
        assertEq(p2.DOMAIN_SEPARATOR(), _domain(), "Permit2's domain is its own on this chain");
        assertEq(s.PERMIT2(), Permit2Code.ADDRESS);
        assertEq(coins.PERMIT2(), Permit2Code.ADDRESS);
        assertEq(coinStakes.PERMIT2(), Permit2Code.ADDRESS);
        assertEq(coinBounties.PERMIT2(), Permit2Code.ADDRESS);
    }

    /// The spender rule: a signature naming another contract as spender is spent by none but it.
    function test_a_signature_for_another_spender_is_refused() public {
        uint256 deadline = block.timestamp + 1 hours;
        bytes memory forCoins = _sign(
            ALICE_PK,
            _domain(),
            address(usdc),
            50e6,
            address(coins),
            4,
            deadline,
            _depositWitness(alice, 50e6),
            DEPOSIT_WITNESS
        );
        vm.expectRevert(INVALID_SIGNER);
        s.depositWithPermit(alice, 50e6, 4, deadline, forCoins);
    }

    /// Requirement 7: a zero or past deadline is refused, and a signature is spent once.
    function test_a_zero_or_past_deadline_is_refused_and_a_signature_spends_once() public {
        bytes memory zero = _depositSig(50e6, 5, 0);
        vm.expectRevert(abi.encodeWithSelector(SIGNATURE_EXPIRED, 0));
        s.depositWithPermit(alice, 50e6, 5, 0, zero);
        uint256 past = block.timestamp - 1;
        bytes memory late = _depositSig(50e6, 5, past);
        vm.expectRevert(abi.encodeWithSelector(SIGNATURE_EXPIRED, past));
        s.depositWithPermit(alice, 50e6, 5, past, late);
        assertFalse(_spent(alice, 5), "a refused signature spends no nonce");
        bytes memory sig = _depositSig(50e6, 5, block.timestamp);
        s.depositWithPermit(alice, 50e6, 5, block.timestamp, sig);
        vm.expectRevert(INVALID_NONCE);
        s.depositWithPermit(alice, 50e6, 5, block.timestamp, sig);
        (uint256 balance,,) = s.account(alice);
        assertEq(balance, 50e6, "once");
    }

    /// Requirement 4: Mallory submits Alice's signature before her. Alice's intent is carried out as she signed it, to
    /// her account; her own submission then reverts on the spent nonce, and nothing is paid twice.
    function test_a_front_run_deposit_carries_out_the_signers_intent_once() public {
        uint256 deadline = block.timestamp + 1 hours;
        bytes memory sig = _depositSig(50e6, 6, deadline);
        vm.prank(mallory);
        s.depositWithPermit(alice, 50e6, 6, deadline, sig);
        vm.prank(alice);
        vm.expectRevert(INVALID_NONCE);
        s.depositWithPermit(alice, 50e6, 6, deadline, sig);
        (uint256 balance,,) = s.account(alice);
        (uint256 hers,,) = s.account(mallory);
        assertEq(balance, 50e6, "the deposit is the signer's");
        assertEq(hers, 0, "never the front-runner's");
        assertEq(usdc.balanceOf(alice), 950e6, "paid once");
    }

    /// Requirement 6: Permit2 verifies a smart account by ERC-1271, so its deposit works; one whose account refuses
    /// the signature is refused.
    function test_an_erc1271_wallet_deposits_by_signature_and_one_that_refuses_is_refused() public {
        Wallet1271 w = new Wallet1271(alice);
        usdc.faucet(address(w), 100e6);
        w.approve(usdc, address(p2));
        uint256 deadline = block.timestamp + 1 hours;
        bytes32 witness = keccak256(abi.encode(s.DEPOSIT_TYPEHASH(), address(w), uint256(40e6)));
        bytes memory sig = _sign(ALICE_PK, _domain(), address(usdc), 40e6, address(s), 1, deadline, witness, DEPOSIT_WITNESS);
        vm.prank(relayer);
        s.depositWithPermit(address(w), 40e6, 1, deadline, sig);
        (uint256 balance,,) = s.account(address(w));
        assertEq(balance, 40e6, "the wallet's own account");
        _nothingStands(address(w), usdc, address(s));
        w.refuse();
        sig = _sign(ALICE_PK, _domain(), address(usdc), 40e6, address(s), 2, deadline, witness, DEPOSIT_WITNESS);
        vm.expectRevert(INVALID_CONTRACT_SIGNATURE);
        s.depositWithPermit(address(w), 40e6, 2, deadline, sig);
    }

    /// A payment by signature with no signature is refused at every entry point: it never falls back to the caller's
    /// own allowance.
    function test_a_payment_by_signature_needs_a_signature() public {
        unb.faucet(relayer, 1_000 ether);
        vm.prank(relayer);
        unb.approve(address(coins), type(uint256).max);
        vm.startPrank(relayer);
        vm.expectRevert(Permit2Pull.NoSignature.selector);
        s.depositWithPermit(alice, 50e6, 1, block.timestamp, "");
        vm.expectRevert(Permit2Pull.NoSignature.selector);
        coins.buyWithPermit(alice, coinA, 100 ether, 1, block.timestamp, 1, "");
        vm.expectRevert(Permit2Pull.NoSignature.selector);
        coins.launchWithPermit(lister, entryB, 100 ether, 1, block.timestamp, 1, "");
        vm.stopPrank();
        assertEq(unb.balanceOf(relayer), 1_000 ether, "nothing taken from the caller");
    }

    // ─────────────────────────────────────────── buys and launches

    function test_a_buy_by_signature_pays_the_signer_exactly_what_it_signed() public {
        uint256 deadline = block.timestamp + 1 hours;
        bytes memory sig = _buySig(ALICE_PK, coinA, 100 ether, 1, 1, deadline);
        uint256 coinsBefore = IERC20(coinA).balanceOf(alice);
        vm.expectEmit(true, true, true, false, address(coins));
        emit IRouteCoins.Bought(coinA, alice, alice, 100 ether, 0, 0, 0, 0, 0);
        vm.prank(relayer);
        uint256 out = coins.buyWithPermit(alice, coinA, 100 ether, 1, deadline, 1, sig);
        assertGt(out, 0);
        assertEq(IERC20(coinA).balanceOf(alice) - coinsBefore, out, "the coins are the signer's");
        assertEq(IERC20(coinA).balanceOf(relayer), 0);
        assertEq(unb.balanceOf(alice), 1_000_000 ether - 100 ether, "exactly the UNB signed");
        _nothingStands(alice, unb, address(coins));
    }

    /// Requirement 1 for a buy: the witness names the coin and the fewest coins out, so the signature buys no other
    /// coin and takes no worse price.
    function test_a_buy_signature_buys_only_its_coin_at_its_price() public {
        address coinB = _launch(entryB, lister, 1_000 ether);
        uint256 deadline = block.timestamp + 1 hours;
        bytes memory sig = _buySig(ALICE_PK, coinA, 100 ether, 5, 2, deadline);
        vm.expectRevert(INVALID_SIGNER);
        coins.buyWithPermit(alice, coinB, 100 ether, 5, deadline, 2, sig);
        vm.expectRevert(INVALID_SIGNER);
        coins.buyWithPermit(alice, coinA, 100 ether, 4, deadline, 2, sig);
        vm.expectRevert(INVALID_SIGNER);
        coins.buyWithPermit(alice, coinA, 101 ether, 5, deadline, 2, sig);
        coins.buyWithPermit(alice, coinA, 100 ether, 5, deadline, 2, sig);
    }

    /// Requirement 7: a buy that reverts after its signature was checked, here on its slippage bound, spends no nonce;
    /// a later signature under the same nonce goes through.
    function test_a_buy_that_reverts_spends_no_nonce() public {
        uint256 deadline = block.timestamp + 1 hours;
        uint256 tooMany = coins.SUPPLY();
        bytes memory sig = _buySig(ALICE_PK, coinA, 100 ether, tooMany, 3, deadline);
        vm.expectRevert();
        coins.buyWithPermit(alice, coinA, 100 ether, tooMany, deadline, 3, sig);
        assertFalse(_spent(alice, 3), "the nonce is spent only as the transfer happens");
        coins.buyWithPermit(alice, coinA, 100 ether, 1, deadline, 3, _buySig(ALICE_PK, coinA, 100 ether, 1, 3, deadline));
        assertTrue(_spent(alice, 3));
    }

    /// Requirement 4 for a buy: a front-runner's submission buys for Alice at her bound; her own then reverts.
    function test_a_front_run_buy_buys_for_the_signer_once() public {
        uint256 deadline = block.timestamp + 1 hours;
        bytes memory sig = _buySig(ALICE_PK, coinA, 100 ether, 1, 4, deadline);
        vm.prank(makeAddr("mallory"));
        uint256 out = coins.buyWithPermit(alice, coinA, 100 ether, 1, deadline, 4, sig);
        vm.prank(alice);
        vm.expectRevert(INVALID_NONCE);
        coins.buyWithPermit(alice, coinA, 100 ether, 1, deadline, 4, sig);
        assertEq(IERC20(coinA).balanceOf(alice), out);
        assertEq(unb.balanceOf(alice), 1_000_000 ether - 100 ether, "paid once");
    }

    /// A launch by signature is the contributor's: its signature launches the coin to it, and nobody else's launches.
    function test_a_launch_by_signature_is_the_contributors_alone() public {
        uint256 deadline = block.timestamp + 1 hours;
        unb.faucet(lister, 500 ether);
        bytes32 w = keccak256(abi.encode(coins.LAUNCH_TYPEHASH(), entryB, uint256(500 ether), uint256(1)));
        bytes memory theirs =
            _sign(ownerKey[lister], _domain(), address(unb), 500 ether, address(coins), 1, deadline, w, LAUNCH_WITNESS);
        bytes memory hers = _sign(ALICE_PK, _domain(), address(unb), 500 ether, address(coins), 1, deadline, w, LAUNCH_WITNESS);
        vm.expectRevert(RouteCoins.NotLauncher.selector);
        coins.launchWithPermit(alice, entryB, 500 ether, 1, deadline, 1, hers);
        // Its signature launches no other entry of the contributor's.
        bytes32 entryC = _list(lister, "entry-c", "shop.example", FEE);
        vm.expectRevert(INVALID_SIGNER);
        coins.launchWithPermit(lister, entryC, 500 ether, 1, deadline, 1, theirs);
        vm.prank(relayer);
        (address coin, uint256 out) = coins.launchWithPermit(lister, entryB, 500 ether, 1, deadline, 1, theirs);
        assertEq(coins.coinOf(entryB), coin);
        assertEq(IERC20(coin).balanceOf(lister), out, "the coins are the contributor's");
        assertEq(IERC20(coin).balanceOf(relayer), 0);
        _nothingStands(lister, unb, address(coins));
    }

    // ─────────────────────────────────────────── stakes and bounties

    function _stakeSig(address coin, uint256 amount, uint64 delay, uint256 nonce, uint256 deadline)
        internal
        view
        returns (bytes memory)
    {
        bytes32 w = keccak256(abi.encode(coinStakes.STAKE_TYPEHASH(), coin, amount, delay));
        return _sign(ALICE_PK, _domain(), coin, amount, address(coinStakes), nonce, deadline, w, STAKE_WITNESS);
    }

    /// Alice's coins of A, bought by signature: what she stakes.
    function _aliceHoldsCoins() internal returns (uint256 held) {
        uint256 deadline = block.timestamp + 1 hours;
        held = coins.buyWithPermit(alice, coinA, 100 ether, 1, deadline, 90, _buySig(ALICE_PK, coinA, 100 ether, 1, 90, deadline));
        vm.prank(alice);
        IERC20(coinA).approve(address(p2), type(uint256).max);
    }

    function test_a_stake_by_signature_is_the_signers_in_the_lot_it_signed() public {
        uint256 held = _aliceHoldsCoins();
        uint256 amount = held / 2;
        uint256 deadline = block.timestamp + 1 hours;
        bytes memory sig = _stakeSig(coinA, amount, 1 days, 1, deadline);
        vm.prank(relayer);
        coinStakes.stakeWithPermit(alice, coinA, amount, 1 days, 1, deadline, sig);
        ICoinStakes.Lot[] memory lots = coinStakes.lotsOf(coinA, alice);
        assertEq(lots.length, 1);
        assertEq(lots[0].delay, 1 days, "the signer's lot of the delay it signed");
        assertEq(lots[0].pending, amount);
        assertEq(coinStakes.lotsOf(coinA, relayer).length, 0, "never the submitter's");
        assertEq(IERC20(coinA).balanceOf(alice), held - amount, "exactly the coins signed");
        _nothingStands(alice, IERC20(coinA), address(coinStakes));
    }

    /// Requirement 1 for a stake: the witness names the coin, the amount and the exit delay.
    function test_a_stake_signature_stakes_only_its_coin_amount_and_delay() public {
        uint256 held = _aliceHoldsCoins();
        uint256 deadline = block.timestamp + 1 hours;
        bytes memory sig = _stakeSig(coinA, held, 1 days, 2, deadline);
        vm.expectRevert(INVALID_SIGNER);
        coinStakes.stakeWithPermit(alice, coinA, held, 7 days, 2, deadline, sig);
        vm.expectRevert(INVALID_SIGNER);
        coinStakes.stakeWithPermit(alice, coinA, held - 1, 1 days, 2, deadline, sig);
        address coinB = _launch(entryB, lister, 1_000 ether);
        vm.expectRevert(INVALID_SIGNER);
        coinStakes.stakeWithPermit(alice, coinB, held, 1 days, 2, deadline, sig);
        vm.expectRevert(Permit2Pull.NoSignature.selector);
        coinStakes.stakeWithPermit(alice, coinA, held, 1 days, 2, deadline, "");
        coinStakes.stakeWithPermit(alice, coinA, held, 1 days, 2, deadline, sig);
        assertEq(IERC20(coinA).balanceOf(alice), 0);
    }

    function _postSig(bytes32 site, uint256 amount, uint256 limit, uint64 until, uint256 nonce, uint256 deadline)
        internal
        view
        returns (bytes memory)
    {
        bytes32 w = keccak256(abi.encode(coinBounties.POST_TYPEHASH(), site, amount, limit, until));
        return _sign(ALICE_PK, _domain(), address(unb), amount, address(coinBounties), nonce, deadline, w, POST_WITNESS);
    }

    function test_a_bounty_posted_by_signature_is_the_signers() public {
        bytes32 site = keccak256("shop.example");
        uint64 until = uint64(block.timestamp + 2 days);
        uint256 deadline = block.timestamp + 1 hours;
        bytes memory sig = _postSig(site, 500 ether, 0, until, 1, deadline);
        vm.prank(relayer);
        uint256 id = coinBounties.postWithPermit(alice, site, 500 ether, 0, until, 1, deadline, sig);
        assertEq(coinBounties.bountyOf(id).poster, alice, "the signer's bounty");
        assertEq(coinBounties.bountyOf(id).amount, 500 ether);
        assertEq(unb.balanceOf(alice), 1_000_000 ether - 500 ether, "exactly the UNB signed");
        _nothingStands(alice, unb, address(coinBounties));
    }

    /// Requirement 1 for a bounty: the witness names its site, amount, limit price and deadline; the permit's own
    /// deadline is refused once passed (requirement 7).
    function test_a_bounty_signature_posts_only_its_own_terms() public {
        bytes32 site = keccak256("shop.example");
        uint64 until = uint64(block.timestamp + 2 days);
        uint256 deadline = block.timestamp + 1 hours;
        bytes memory sig = _postSig(site, 500 ether, 0, until, 2, deadline);
        vm.expectRevert(INVALID_SIGNER);
        coinBounties.postWithPermit(alice, keccak256("news.example"), 500 ether, 0, until, 2, deadline, sig);
        vm.expectRevert(INVALID_SIGNER);
        coinBounties.postWithPermit(alice, site, 500 ether, 1, until, 2, deadline, sig);
        vm.expectRevert(INVALID_SIGNER);
        coinBounties.postWithPermit(alice, site, 500 ether, 0, until + 1, 2, deadline, sig);
        vm.expectRevert(Permit2Pull.NoSignature.selector);
        coinBounties.postWithPermit(alice, site, 500 ether, 0, until, 2, deadline, "");
        vm.warp(deadline + 1);
        vm.expectRevert(abi.encodeWithSelector(SIGNATURE_EXPIRED, deadline));
        coinBounties.postWithPermit(alice, site, 500 ether, 0, until, 2, deadline, sig);
        assertFalse(_spent(alice, 2));
    }

    // ─────────────────────────────────────────── audit K2 (route-coin-build-notes/AUDIT-K2.md, poc-k2/K2Audit.t.sol)
    // The auditor's independent checks, with K2-1 inverted: a Permit2 that moves nothing credits nothing anywhere.


    // ─────────────────────────────────────────── an independent EIP-712 encoder

    /// The digest a wallet's `eth_signTypedData_v4` signs for Permit2's `PermitWitnessTransferFrom` with a witness of
    /// type `wName` (fields `wFields`, values `wMsg`), from Foundry's EIP-712 encoder, not from the contracts' strings.
    function _typed(
        string memory wName,
        string memory wFields,
        address token,
        uint256 amount,
        address spender,
        uint256 nonce,
        uint256 deadline,
        string memory wMsg
    ) internal view returns (bytes32) {
        string memory types = string.concat(
            '{"EIP712Domain":[{"name":"name","type":"string"},{"name":"chainId","type":"uint256"},',
            '{"name":"verifyingContract","type":"address"}],',
            '"PermitWitnessTransferFrom":[{"name":"permitted","type":"TokenPermissions"},{"name":"spender","type":"address"},',
            '{"name":"nonce","type":"uint256"},{"name":"deadline","type":"uint256"},{"name":"witness","type":"',
            wName,
            '"}],"TokenPermissions":[{"name":"token","type":"address"},{"name":"amount","type":"uint256"}],"',
            wName,
            '":',
            wFields,
            "}"
        );
        string memory domain = string.concat(
            '{"name":"Permit2","chainId":',
            vm.toString(block.chainid),
            ',"verifyingContract":"',
            vm.toString(address(p2)),
            '"}'
        );
        string memory message = string.concat(
            '{"permitted":{"token":"',
            vm.toString(token),
            '","amount":"',
            vm.toString(amount),
            '"},"spender":"',
            vm.toString(spender),
            '","nonce":"',
            vm.toString(nonce),
            '","deadline":"',
            vm.toString(deadline),
            '","witness":',
            wMsg,
            "}"
        );
        return vm.eip712HashTypedData(
            string.concat(
                '{"types":', types, ',"primaryType":"PermitWitnessTransferFrom","domain":', domain, ',"message":', message, "}"
            )
        );
    }

    function _sig(uint256 pk, bytes32 d) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(pk, d);
        return abi.encodePacked(r, ss, v);
    }

    /// Point 1: every witness type is formed as EIP-712 and Permit2 require (struct fields in order, referenced types
    /// after the primary in alphabetical order, the witness hashed as its struct): a signature over a digest an
    /// independent encoder builds is accepted by each of the five entry points.
    function test_K2_each_witness_matches_an_independent_eip712_encoder() public {
        uint256 deadline = block.timestamp + 1 hours;
        // Deposit.
        bytes32 d = _typed(
            "Deposit",
            '[{"name":"account","type":"address"},{"name":"amount","type":"uint256"}]',
            address(usdc),
            50e6,
            address(s),
            101,
            deadline,
            string.concat('{"account":"', vm.toString(alice), '","amount":"', vm.toString(uint256(50e6)), '"}')
        );
        s.depositWithPermit(alice, 50e6, 101, deadline, _sig(ALICE_PK, d));
        (uint256 bal,,) = s.account(alice);
        assertEq(bal, 50e6, "Deposit");
        // CoinBuy.
        d = _typed(
            "CoinBuy",
            '[{"name":"coin","type":"address"},{"name":"unbIn","type":"uint256"},{"name":"minCoins","type":"uint256"}]',
            address(unb),
            100 ether,
            address(coins),
            102,
            deadline,
            string.concat('{"coin":"', vm.toString(coinA), '","unbIn":"', vm.toString(uint256(100 ether)), '","minCoins":"1"}')
        );
        uint256 got = coins.buyWithPermit(alice, coinA, 100 ether, 1, deadline, 102, _sig(ALICE_PK, d));
        assertGt(got, 0, "CoinBuy");
        // CoinLaunch, by the contributor.
        unb.faucet(lister, 500 ether);
        d = _typed(
            "CoinLaunch",
            '[{"name":"entryId","type":"bytes32"},{"name":"unbIn","type":"uint256"},{"name":"minCoins","type":"uint256"}]',
            address(unb),
            500 ether,
            address(coins),
            103,
            deadline,
            string.concat('{"entryId":"', vm.toString(entryB), '","unbIn":"', vm.toString(uint256(500 ether)), '","minCoins":"1"}')
        );
        coins.launchWithPermit(lister, entryB, 500 ether, 1, deadline, 103, _sig(ownerKey[lister], d));
        assertTrue(coins.coinOf(entryB) != address(0), "CoinLaunch");
        // CoinStake.
        vm.prank(alice);
        IERC20(coinA).approve(address(p2), type(uint256).max);
        d = _typed(
            "CoinStake",
            '[{"name":"coin","type":"address"},{"name":"amount","type":"uint256"},{"name":"delay","type":"uint64"}]',
            coinA,
            got,
            address(coinStakes),
            104,
            deadline,
            string.concat('{"coin":"', vm.toString(coinA), '","amount":"', vm.toString(got), '","delay":"86400"}')
        );
        coinStakes.stakeWithPermit(alice, coinA, got, 1 days, 104, deadline, _sig(ALICE_PK, d));
        assertEq(coinStakes.lotsOf(coinA, alice)[0].pending, got, "CoinStake");
        // BountyPost.
        bytes32 site = keccak256("shop.example");
        uint64 until = uint64(block.timestamp + 2 days);
        d = _typed(
            "BountyPost",
            '[{"name":"site","type":"bytes32"},{"name":"amount","type":"uint256"},{"name":"limitPrice","type":"uint256"},{"name":"deadline","type":"uint64"}]',
            address(unb),
            500 ether,
            address(coinBounties),
            105,
            deadline,
            string.concat(
                '{"site":"',
                vm.toString(site),
                '","amount":"',
                vm.toString(uint256(500 ether)),
                '","limitPrice":"7","deadline":"',
                vm.toString(uint256(until)),
                '"}'
            )
        );
        uint256 id = coinBounties.postWithPermit(alice, site, 500 ether, 7, until, 105, deadline, _sig(ALICE_PK, d));
        assertEq(coinBounties.bountyOf(id).poster, alice, "BountyPost");
        // The five type hashes are distinct.
        bytes32[5] memory th = [
            s.DEPOSIT_TYPEHASH(),
            coins.BUY_TYPEHASH(),
            coins.LAUNCH_TYPEHASH(),
            coinStakes.STAKE_TYPEHASH(),
            coinBounties.POST_TYPEHASH()
        ];
        for (uint256 i; i < 5; ++i) {
            for (uint256 j = i + 1; j < 5; ++j) {
                assertTrue(th[i] != th[j]);
            }
        }
    }

    /// Point 1: a signature for one action never serves another: a launch signature isn't a buy, a buy signature isn't
    /// a stake or a bounty, in the same contract or another, however the numbers line up. All five share one nonce
    /// space per owner, so a nonce used by one is spent for all.
    function test_K2_no_cross_type_or_cross_contract_replay() public {
        uint256 deadline = block.timestamp + 1 hours;
        unb.faucet(lister, 500 ether);
        bytes32 w = keccak256(abi.encode(coins.LAUNCH_TYPEHASH(), entryB, uint256(500 ether), uint256(1)));
        bytes memory launchSig =
            _sign(ownerKey[lister], _domain(), address(unb), 500 ether, address(coins), 7, deadline, w, LAUNCH_WITNESS);
        vm.expectRevert(INVALID_SIGNER);
        coins.buyWithPermit(lister, coinA, 500 ether, 1, deadline, 7, launchSig);

        bytes memory buySig = _buySig(ALICE_PK, coinA, 100 ether, 1, 8, deadline);
        vm.expectRevert(INVALID_SIGNER);
        coinStakes.stakeWithPermit(alice, coinA, 100 ether, 1, 8, deadline, buySig);
        vm.expectRevert(INVALID_SIGNER);
        coinBounties.postWithPermit(alice, bytes32(uint256(uint160(coinA))), 100 ether, 1, uint64(block.timestamp + 2 days), 8, deadline, buySig);
        assertFalse(_spent(alice, 8), "refused replays spend nothing");

        // One nonce space for all five: a deposit on nonce 8 spends it for the buy signed on 8.
        s.depositWithPermit(alice, 10e6, 8, deadline, _depositSig(10e6, 8, deadline));
        vm.expectRevert(INVALID_NONCE);
        coins.buyWithPermit(alice, coinA, 100 ether, 1, deadline, 8, buySig);
    }

    /// Point 2: a smaller (or larger) amount than signed is refused outright, and the nonce stays unspent: no partial
    /// pull is possible, because the contracts request exactly the amount they name as permitted.
    function test_K2_less_or_more_than_signed_is_refused_and_spends_nothing() public {
        uint256 deadline = block.timestamp + 1 hours;
        bytes memory sig = _depositSig(100e6, 9, deadline);
        vm.expectRevert(INVALID_SIGNER);
        s.depositWithPermit(alice, 60e6, 9, deadline, sig);
        vm.expectRevert(INVALID_SIGNER);
        s.depositWithPermit(alice, 101e6, 9, deadline, sig);
        assertFalse(_spent(alice, 9));
        s.depositWithPermit(alice, 100e6, 9, deadline, sig);
        (uint256 bal,,) = s.account(alice);
        assertEq(bal, 100e6);
    }

    /// Point 8: no fallback. Alice has also approved every contract directly, without limit; a malformed signature on
    /// each of the five takes nothing, from her or from the caller.
    function test_K2_a_malformed_signature_never_falls_back_to_an_allowance() public {
        vm.startPrank(alice);
        usdc.approve(address(s), type(uint256).max);
        unb.approve(address(coins), type(uint256).max);
        unb.approve(address(coinBounties), type(uint256).max);
        vm.stopPrank();
        uint256 deadline = block.timestamp + 1 hours;
        bytes memory junk = abi.encodePacked(bytes32(uint256(1)), bytes32(uint256(2)), uint8(27));
        uint256 u0 = usdc.balanceOf(alice);
        uint256 n0 = unb.balanceOf(alice);
        vm.startPrank(relayer);
        vm.expectRevert();
        s.depositWithPermit(alice, 50e6, 11, deadline, junk);
        vm.expectRevert();
        coins.buyWithPermit(alice, coinA, 100 ether, 1, deadline, 11, junk);
        vm.expectRevert();
        coinBounties.postWithPermit(alice, keccak256("shop.example"), 100 ether, 0, uint64(deadline + 1 days), 11, deadline, junk);
        vm.expectRevert();
        coinStakes.stakeWithPermit(alice, coinA, 1, 1 days, 11, deadline, junk);
        vm.expectRevert();
        coins.launchWithPermit(lister, entryB, 100 ether, 1, deadline, 11, junk);
        vm.stopPrank();
        assertEq(usdc.balanceOf(alice), u0);
        assertEq(unb.balanceOf(alice), n0);
    }

    /// Point 6: Permit2 asks an ERC-1271 wallet by STATICCALL, so a wallet that tries to trade inside its signature
    /// check can't: its own payment fails, and nothing else moves.
    function test_K2_an_erc1271_wallet_cannot_reenter_inside_its_signature_check() public {
        Reentering1271 w = new Reentering1271(coins, coinA);
        usdc.faucet(address(w), 100e6);
        unb.faucet(address(w), 10 ether);
        w.approve(usdc, address(p2));
        w.approve(unb, address(coins));
        vm.expectRevert(INVALID_CONTRACT_SIGNATURE);
        s.depositWithPermit(address(w), 10e6, 1, block.timestamp + 1, hex"aa");
        assertEq(usdc.balanceOf(address(w)), 100e6);
        assertEq(IERC20(coinA).balanceOf(address(w)), 0, "no trade happened inside the check");
    }

    /// Point 3, inverted (audit K2-1): a Permit2 that accepts a payment and moves nothing credits nothing. Settlement
    /// and the stakes check the tokens arrived, as RouteCoins and the bounties do, and refuse; the other wallets' USDC
    /// and coins stay where they are.
    function test_K2_a_do_nothing_permit2_credits_nothing_and_stakes_nothing() public {
        address victim = makeAddr("victim");
        _deposit(victim, 500e6);
        uint256 held = _aliceHoldsCoins();
        vm.prank(alice);
        IERC20(coinA).approve(address(coinStakes), held);
        vm.prank(alice);
        coinStakes.stake(coinA, held, 0);
        // The deployment's Permit2 is a fake (as if the deployer had named it).
        vm.etch(Permit2Code.ADDRESS, address(new FakePermit2Exact()).code);
        uint256 usdcBefore = usdc.balanceOf(address(s));
        vm.prank(mallory);
        vm.expectRevert(abi.encodeWithSelector(LeanSettlement.NotReceived.selector, 500e6, 0));
        s.depositWithPermit(mallory, 500e6, 1, block.timestamp + 1, hex"01");
        (uint256 bal,,) = s.account(mallory);
        assertEq(bal, 0, "nothing credited");
        assertEq(usdc.balanceOf(address(s)), usdcBefore);

        vm.prank(mallory);
        vm.expectRevert(abi.encodeWithSelector(CoinStakes.AmountNotReceived.selector, held, 0));
        coinStakes.stakeWithPermit(mallory, coinA, held, 0, 2, block.timestamp + 1, hex"01");
        assertEq(coinStakes.lotsOf(coinA, mallory).length, 0, "nothing staked");
        assertEq(IERC20(coinA).balanceOf(address(coinStakes)), held, "alice's stake is still there");

        // RouteCoins and the bounties refuse as before.
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.UnbNotReceived.selector, 100 ether, 0));
        coins.buyWithPermit(mallory, coinA, 100 ether, 1, block.timestamp + 1, 3, hex"01");
        vm.expectRevert(abi.encodeWithSelector(CoinBounties.UnbNotReceived.selector, 100 ether, 0));
        coinBounties.postWithPermit(mallory, keccak256("shop.example"), 100 ether, 0, uint64(block.timestamp + 1 days), 4, block.timestamp + 1, hex"01");
    }
}
