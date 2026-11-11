// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanClaims} from "../utils/LeanClaims.sol";
import {DOMAIN_DEPOSIT, WITNESS_FEE, MINORITY_LOSS} from "../utils/LeanStack.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";

/// Stands in for EIP-2935's history of block hashes, which Arc has and the tests' EVM (cancun) doesn't: every block it
/// is asked for has the one hash the test chose, so a draw can be made as late as Domains allows.
contract BlockHistory {
    bytes32 public immutable hash;

    constructor(bytes32 hash_) {
        hash = hash_;
    }

    fallback(bytes calldata) external returns (bytes memory) {
        return abi.encode(hash);
    }
}

/// The whole set (`LeanClaims`), a builder's entry, a requester with USDC for request deposits, and witnesses: wallets
/// that lock UNB of their own in Domains and enlist with part of it (`open.witness-backing`, option (a)). Answer
/// deposits are taken from the lock, so a witness holds nothing else; what comes back of a deposit is paid to its wallet.
abstract contract WitnessBase is LeanClaims {
    string internal constant DOMAIN = "shop.example";
    string internal constant DOMAIN_B = "news.example";
    /// A witness's pledge: its weight in a draw while it keeps at least this much locked.
    uint256 internal constant PLEDGE = 10 ether;
    /// What a witness locks: its pledge and ten answer deposits more, so its weight stays `PLEDGE` while it answers.
    uint256 internal constant LOCK = 20 ether;
    /// The builder's fee, one USDC (Arc's 6 decimals).
    uint256 internal constant FEE = 1e6;
    address internal constant HISTORY = 0x0000F90827F1C53a10cb7A02335B175320002935;
    uint256 internal constant HISTORY_BLOCKS = 8191;

    address internal builder;
    address internal asker;
    address internal siteWallet = makeAddr("site-wallet");
    address internal liar = makeAddr("liar");
    address internal challenger = makeAddr("challenger");
    bytes32 internal ENTRY_A;
    address[] internal ws;
    uint256 internal _ix;

    function setUp() public virtual {
        _setUpLean(6, 1_000_000e6, 100_000_000 ether);
        builder = _wallet("builder");
        ENTRY_A = _list(builder, "entry-a", DOMAIN_B, FEE);
        asker = _wallet("asker");
        usdc.faucet(asker, 1_000e6);
        vm.prank(asker);
        usdc.approve(address(dm), type(uint256).max);
    }

    // ─────────────────────────────────────────── witnesses

    /// `n` new witnesses, each locking `locked` of its own UNB in Domains and enlisting with `pledge` of it. Each
    /// takes its approval back after locking: nothing else is ever pulled from its wallet.
    function _enlistLocking(uint256 n, uint256 pledge, uint256 locked) internal returns (address[] memory made) {
        made = new address[](n);
        for (uint256 i; i < n; ++i) {
            address w = _wallet(string.concat("w", vm.toString(ws.length)));
            unb.faucet(w, locked);
            vm.startPrank(w);
            unb.approve(address(dm), locked);
            dm.lock(locked);
            dm.enlist(pledge);
            vm.stopPrank();
            ws.push(w);
            made[i] = w;
        }
    }

    function _enlistWith(uint256 n, uint256 pledge) internal returns (address[] memory) {
        return _enlistLocking(n, pledge, pledge + LOCK - PLEDGE);
    }

    function _enlist(uint256 n) internal returns (address[] memory) {
        return _enlistLocking(n, PLEDGE, LOCK);
    }

    /// The answer deposit of a witness weighing `PLEDGE`.
    function _stake() internal view returns (uint256) {
        return dm.answerDeposit(PLEDGE);
    }

    /// The share of an answer deposit a minority reveal loses (`domain.minority_loss`).
    function _loss() internal view returns (uint256) {
        return _stake() * MINORITY_LOSS / 10_000;
    }

    /// All the UNB `w` has: in its wallet, locked here, and in answer deposits held here.
    function _worth(address w) internal view returns (uint256) {
        return unb.balanceOf(w) + dm.pledgedOf(w) + dm.locked(w);
    }

    function _warp(uint256 epochs) internal {
        vm.roll(vm.getBlockNumber() + epochs * EPOCH);
    }

    // ─────────────────────────────────────────── rounds

    function _request(string memory domain, address wallet) internal returns (uint256 id) {
        vm.prank(asker);
        id = dm.requestDomain(domain, wallet);
    }

    /// A challenger's re-check of `domain`: its UNB deposit, `domain.recheck` times the largest answer deposit still
    /// held, and its witnesses' fees in USDC.
    function _recheck(string memory domain) internal returns (uint256 rc) {
        unb.faucet(challenger, _stake());
        usdc.faucet(challenger, 5 * WITNESS_FEE);
        vm.startPrank(challenger);
        unb.approve(address(dm), type(uint256).max);
        usdc.approve(address(dm), type(uint256).max);
        rc = dm.recheck(domain);
        vm.stopPrank();
    }

    function _seedBlock(uint256 id) internal view returns (uint64 b) {
        (,,,,, b,,,,,,,,) = dm.roundOf(id);
    }

    function _commitEnd(uint256 id) internal view returns (uint64 e) {
        (,,,,,, e,,,,,,,) = dm.roundOf(id);
    }

    function _revealEnd(uint256 id) internal view returns (uint64 e) {
        (,,,,,,, e,,,,,,) = dm.roundOf(id);
    }

    function _state(uint256 id) internal view returns (Domains.State st) {
        (,,,, st,,,,,,,,,) = dm.roundOf(id);
    }

    function _witnessesOf(uint256 id) internal view returns (address[5] memory drawn) {
        (,,,,,,,, drawn,,,,,) = dm.roundOf(id);
    }

    function _pledgesOf(uint256 id) internal view returns (uint128[5] memory pledges) {
        (pledges,,,) = dm.depositsOf(id);
    }

    /// The hash the tests give block `i` of a seed window, for a draw seeded by `hash`.
    function _windowHash(bytes32 hash, uint256 i) internal pure returns (bytes32) {
        return keccak256(abi.encode(hash, i));
    }

    /// Mines the round's whole seed window, its hashes made from `hash`, and draws, calling `draw` until the round has
    /// its witnesses or ends.
    function _draw(uint256 id, bytes32 hash) internal {
        bytes32[16] memory hs;
        for (uint256 i; i < 16; ++i) {
            hs[i] = _windowHash(hash, i);
        }
        _drawWindow(id, hs);
    }

    /// Mines the round's seed window with the hashes `hs` and draws.
    function _drawWindow(uint256 id, bytes32[16] memory hs) internal {
        uint64 b = _seedBlock(id);
        if (vm.getBlockNumber() < b + dm.SEED_BLOCKS()) vm.roll(b + dm.SEED_BLOCKS());
        for (uint256 i; i < 16; ++i) {
            vm.setBlockhash(b + i, hs[i]);
        }
        _drawAll(id);
    }

    /// Calls `draw` until the round is drawn or ends: each call makes at most `MAX_PROBES` probes. Returns the calls.
    function _drawAll(uint256 id) internal returns (uint256 calls) {
        for (; calls <= dm.MAX_DRAW_PROBES() / dm.MAX_PROBES(); ++calls) {
            if (_state(id) != Domains.State.Waiting) return calls;
            dm.draw(id);
        }
        revert("the draw never ended");
    }

    function _salt(uint256 id, address w) internal pure returns (bytes32) {
        return keccak256(abi.encode("salt", id, w));
    }

    /// The drawn witnesses answer: witness i, if `answers` has bit i, commits to `found[i]` and reveals it; then the
    /// round settles. With every witness answering it settles at once; otherwise it waits out both epochs.
    function _answer(uint256 id, address[5] memory found, uint8 answers) internal {
        address[5] memory drawn = _witnessesOf(id);
        for (uint256 i; i < 5; ++i) {
            if (answers & (1 << i) == 0) continue;
            bytes32 c = dm.commitment(id, drawn[i], found[i], _salt(id, drawn[i]));
            vm.prank(drawn[i]);
            dm.commit(id, c);
        }
        if (answers != 31) _warp(1);
        for (uint256 i; i < 5; ++i) {
            if (answers & (1 << i) == 0) continue;
            vm.prank(drawn[i]);
            dm.reveal(id, found[i], _salt(id, drawn[i]));
        }
        if (answers != 31) _warp(1);
        dm.settle(id);
    }

    /// `k` of the drawn witnesses (the first k) name `w`; the rest find no wallet.
    function _naming(address w, uint256 k) internal pure returns (address[5] memory found) {
        for (uint256 i; i < k; ++i) {
            found[i] = w;
        }
    }

    /// Five witnesses enlisted if there are fewer tickets, and `domain` bound to `wallet` by all five drawn naming it.
    function _bind(string memory domain, address wallet) internal returns (uint256 id, address[5] memory drawn) {
        if (dm.ticketCount() < 5) _enlist(5);
        id = _request(domain, wallet);
        _draw(id, keccak256(abi.encode("seed", id)));
        drawn = _witnessesOf(id);
        _answer(id, _naming(wallet, 5), 31);
    }

    function _isIn(address w, address[5] memory xs) internal pure returns (bool) {
        for (uint256 i; i < 5; ++i) {
            if (xs[i] == w) return true;
        }
        return false;
    }

    // ─────────────────────────────────────────── payments and agent keys

    /// `payer` pays `FEE` for one passed line on `entry` through its agent key `pk`, in a voucher of its own running
    /// total, claimed at once.
    function _pay(address payer, uint256 pk, bytes32 entry) internal {
        LeanSettlement.Line memory l = _line(_ix++, entry, FEE, true, address(0));
        address key = vm.addr(pk);
        uint64 e = s.epoch();
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        vs[0] = LeanSettlement.Voucher(payer, key, e, s.claimedOf(payer, key, e) + FEE, 0, 0, s.lineLeaf(l));
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(pk, s.voucherDigest(vs[0]));
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = abi.encodePacked(r, ss, v);
        s.claimBatch(vs, sigs, _one(l), new bytes32[][](1));
    }

    /// `key` (a wallet with its own key) becomes `payer`'s agent key: `payer` grants it and it signs a voucher of
    /// `payer`'s that is claimed, so both sides signed for the join.
    function _keyOf(address payer, address key) internal {
        _deposit(payer, 100e6);
        _authorize(payer, key, 10e6);
        _pay(payer, ownerKey[key], ENTRY_A);
    }
}

/// R4.15: who sits in a witness round, and what each answer risks. A witness's weight is its pledge, up to the UNB it
/// keeps locked in Domains, as it stood at the request: a wallet taking all its UNB back is never drawn, and nothing done
/// after the request moves the draw. One controller holds one seat; a payout the token refuses burns rather than wedging
/// the round; silent, minority and "no file" answers lose as the contract says; and a re-check overturns, or stands and
/// pays, until the binding seasons. An answer deposit comes from the lock, and only it is ever at risk.
contract DomainWitnessesTest is WitnessBase {
    /// Witness `i` asks for all its locked UNB back: from this block on it weighs nothing in a draw.
    function _leave(uint256 i) internal {
        vm.prank(ws[i]);
        dm.requestUnlock(LOCK);
        assertEq(dm.weightAt(ws[i], vm.getBlockNumber()), 0, "nothing left to weigh");
    }

    /// Every witness asked for all its locked UNB back after enlisting. None is drawn, so nobody holds a seat it can't
    /// answer from: the round ends with too few witnesses and its deposit comes back, rather than burning when nobody
    /// can commit.
    function test_aWitnessTakingItsUnbBackIsNotDrawn() public {
        _enlist(5);
        for (uint256 i; i < 5; ++i) {
            _leave(i);
        }
        uint256 before = usdc.balanceOf(asker);
        uint256 burned = s.burnBuffer();
        uint256 rid = _request(DOMAIN, asker);
        _draw(rid, keccak256("seed"));
        assertEq(uint8(_state(rid)), uint8(Domains.State.Done), "too few witnesses");
        assertEq(usdc.balanceOf(asker), before, "the deposit comes back whole");
        assertEq(s.burnBuffer(), burned, "nothing burned");
    }

    /// A witness that asked for its UNB back is passed over and the seat goes to one that can answer: all five drawn
    /// commit, with no approval of Domains at all.
    function test_everyWitnessDrawnCanCommit() public {
        _enlist(6);
        _leave(0);
        uint256 rid = _request(DOMAIN, asker);
        _draw(rid, keccak256("seed"));
        assertEq(uint8(_state(rid)), uint8(Domains.State.Drawn));
        address[5] memory drawn = _witnessesOf(rid);
        for (uint256 i; i < 5; ++i) {
            assertTrue(drawn[i] != ws[0], "the wallet taking its UNB back holds no seat");
            assertEq(unb.allowance(drawn[i], address(dm)), 0);
            vm.prank(drawn[i]);
            dm.commit(rid, bytes32(uint256(1)));
        }
    }

    /// A request whose draw is seeded by `seed`, and as many calls of `draw` as it takes.
    function _requestSeeded(bytes32 seed) internal returns (uint256 rid) {
        rid = _request(DOMAIN, asker);
        _draw(rid, seed);
    }

    /// One controller cannot hold two witness seats in a draw. `ws[0]` and an agent key that has signed for it are one
    /// party (`LeanSettlement.controllerOf`); with them, four other witnesses of equal pledge are enlisted, six in all
    /// for five seats. Whatever the seed, the draw seats exactly one of the pair and the four others. Without the rule
    /// two seats in three draws would go to the pair.
    function test_one_controller_cannot_hold_two_witness_seats_in_a_draw() public {
        _enlist(5);
        uint256 key = 0xC0FFEE; // a key no other wallet has used
        address agentWallet = vm.addr(key);
        ownerKey[agentWallet] = key;
        unb.faucet(agentWallet, LOCK);
        vm.startPrank(agentWallet);
        unb.approve(address(dm), LOCK);
        dm.lock(LOCK);
        vm.stopPrank();
        // ws[0] grants the wallet as its agent key, and the key signs a voucher of ws[0]'s that is claimed: both sides
        // signed, so the chain links them.
        _keyOf(ws[0], agentWallet);
        assertEq(s.controllerOf(agentWallet), ws[0], "the key's controller is the payer it signed for");
        vm.prank(agentWallet);
        dm.enlist(PLEDGE);

        for (uint256 j; j < 6; ++j) {
            uint256 snap = vm.snapshotState();
            uint256 rid = _requestSeeded(keccak256(abi.encode("seed", j)));
            assertEq(uint8(_state(rid)), uint8(Domains.State.Drawn), "five parties fill five seats");
            address[5] memory drawn = _witnessesOf(rid);
            uint256 pair;
            for (uint256 i; i < 5; ++i) {
                if (drawn[i] == ws[0] || drawn[i] == agentWallet) ++pair;
            }
            assertEq(pair, 1, "one controller, one seat");
            vm.revertToState(snap);
        }
    }

    /// Two agent keys that have signed for one payer are that payer's: as witnesses they take one seat between them,
    /// though neither is a key of the other.
    function test_two_keys_of_one_payer_hold_one_witness_seat() public {
        _enlist(6);
        address payer = _wallet("one-controller");
        _keyOf(payer, ws[0]);
        _keyOf(payer, ws[1]);
        assertEq(s.controllerOf(ws[0]), payer);
        assertEq(s.controllerOf(ws[1]), payer);
        for (uint256 j; j < 6; ++j) {
            uint256 snap = vm.snapshotState();
            uint256 rid = _requestSeeded(keccak256(abi.encode("keys", j)));
            assertEq(uint8(_state(rid)), uint8(Domains.State.Drawn));
            address[5] memory drawn = _witnessesOf(rid);
            uint256 pair;
            for (uint256 i; i < 5; ++i) {
                if (drawn[i] == ws[0] || drawn[i] == ws[1]) ++pair;
            }
            assertEq(pair, 1, "one payer's keys, one seat");
            vm.revertToState(snap);
        }
    }

    /// Whatever the seed, the wallets in `group` hold at most one seat between them, and over the seeds they hold one.
    function _oneSeat(address[] memory group, string memory tag) internal {
        uint256 held;
        for (uint256 j; j < 8; ++j) {
            uint256 snap = vm.snapshotState();
            uint256 rid = _requestSeeded(keccak256(abi.encode(tag, j)));
            assertEq(uint8(_state(rid)), uint8(Domains.State.Drawn), "enough parties fill five seats");
            address[5] memory drawn = _witnessesOf(rid);
            uint256 seats;
            for (uint256 i; i < 5; ++i) {
                for (uint256 g; g < group.length; ++g) {
                    if (drawn[i] == group[g]) ++seats;
                }
            }
            assertLe(seats, 1, "one controller, one seat");
            held += seats;
            vm.revertToState(snap);
        }
        assertGt(held, 0, "the set is drawn at all");
    }

    /// The controller is the canonical root of the set the agent keys join, not a pointer one hop away. Two wallets that
    /// grant each other and each sign for the other, and a chain A <- B <- C (B a key of A, C a key of B, joined in
    /// the order that once left B and C apart from A), are one controller each: one witness seat per set, with five
    /// other witnesses enlisted.
    function test_witness_draw_rejects_reciprocal_and_transitive_agent_controllers() public {
        _enlist(9);
        // ws[0] and ws[1], each the other's key.
        _keyOf(ws[0], ws[1]);
        _keyOf(ws[1], ws[0]);
        assertEq(s.controllerOf(ws[0]), s.controllerOf(ws[1]), "reciprocal keys: one controller");
        // ws[2] <- ws[3] <- ws[4]: the key of a key, joined from the far end first.
        _keyOf(ws[3], ws[4]);
        _keyOf(ws[2], ws[3]);
        assertEq(s.controllerOf(ws[4]), s.controllerOf(ws[2]), "a chain: one controller");
        assertEq(s.controllerOf(ws[3]), s.controllerOf(ws[2]));
        address[] memory pair = new address[](2);
        (pair[0], pair[1]) = (ws[0], ws[1]);
        _oneSeat(pair, "reciprocal");
        address[] memory chain = new address[](3);
        (chain[0], chain[1], chain[2]) = (ws[2], ws[3], ws[4]);
        _oneSeat(chain, "chain");
        // And joining the two sets by one more key leaves one controller for all five.
        _keyOf(ws[1], ws[2]);
        for (uint256 i; i < 5; ++i) {
            assertEq(s.controllerOf(ws[i]), s.controllerOf(ws[0]), "one set, one root");
        }
    }

    /// Links are read at the draw, not the request. A link made after the request between a witness and the wallet
    /// asked for takes that witness out of the round, but making it needs the witness's own grant or signature, so it
    /// can only take out a witness that consents, as one staying silent could.
    function test_aLinkMadeAfterTheRequestTakesOutOnlyAWitnessThatSignedForIt() public {
        _enlist(6);
        uint256 snap = vm.snapshotState();
        uint256 rid = _request(DOMAIN, siteWallet);
        _draw(rid, keccak256("links"));
        address target = _witnessesOf(rid)[0];
        vm.revertToState(snap);
        // A grant alone, by the wallet asked for, links nobody: the witness is drawn as before.
        rid = _request(DOMAIN, siteWallet);
        _deposit(siteWallet, 100e6);
        _authorize(siteWallet, target, 10e6);
        _draw(rid, keccak256("links"));
        assertEq(_witnessesOf(rid)[0], target, "a grant the witness never acted on links nothing");
        vm.revertToState(snap);
        // The witness signs for the wallet as its key: now it is the wallet's party, by its own act, and is passed over.
        rid = _request(DOMAIN, siteWallet);
        _keyOf(siteWallet, target);
        _draw(rid, keccak256("links"));
        assertFalse(_isIn(target, _witnessesOf(rid)), "its own signature took it out");
    }

    /// FailureCap counts only paid use the chain can't link to the payer, by the canonical controller: a payer's line to
    /// the entry of a wallet at the far end of a key chain is its own use, and counts nothing.
    function test_failure_cap_links_transitive_agent_controllers() public {
        _enlist(3);
        bytes32 far = _list(ws[2], "wit2", DOMAIN_B, FEE); // ws[2]'s own entry
        _keyOf(ws[1], ws[2]); // ws[2] a key of ws[1]
        _keyOf(ws[0], ws[1]); // ws[1] a key of ws[0]
        uint64 e = s.epoch();
        _authorize(ws[0], vm.addr(0xFA11), 10e6);
        _pay(ws[0], 0xFA11, far);
        _warp(2);
        (uint256 lines,,) = s.failures().countsOf(ws[0], e + 2);
        assertEq(lines, 1, "only the line to the builder's entry (`_keyOf`) counts: one to its own set's entry is no paid use");
    }

    /// A witness the token won't pay (its issuer blocks the wallet) can't keep the round from ending: its fee burns and
    /// the round settles. A transfer that reverted used to revert `settle` for good, holding the binding, the deposit
    /// and every answer deposit with it.
    function test_a_recipient_that_cannot_be_paid_never_wedges_a_round() public {
        _enlist(5);
        uint256 rid = _request(DOMAIN, asker);
        _draw(rid, keccak256("seed"));
        assertEq(uint8(_state(rid)), uint8(Domains.State.Drawn));
        address[5] memory drawn = _witnessesOf(rid);
        for (uint256 i; i < 5; ++i) {
            bytes32 c = dm.commitment(rid, drawn[i], asker, bytes32(i));
            vm.prank(drawn[i]);
            dm.commit(rid, c);
        }
        for (uint256 i; i < 5; ++i) {
            vm.prank(drawn[i]);
            dm.reveal(rid, asker, bytes32(i));
        }
        uint256 fee = dm.witnessFee();
        assertGt(fee, 0);
        vm.mockCallRevert(address(usdc), abi.encodeWithSelector(IERC20.transfer.selector, drawn[0], fee), "blocked");
        uint256 buffer = s.burnBuffer();
        dm.settle(rid);
        assertEq(uint8(_state(rid)), uint8(Domains.State.Done), "the round ends");
        assertEq(s.burnBuffer() - buffer, fee, "the fee it couldn't pay burns");
    }

    // ─────────────────────────────────────────── the draw reads the list as it stood at the request

    /// Wallets enlisted after a request are never drawn for it, though they locked and pledged as much as any.
    function test_witnessesEnlistedAfterTheRequestAreNeverDrawnForIt() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet);
        vm.roll(vm.getBlockNumber() + 1);
        address[] memory later = _enlist(20);
        _draw(id, keccak256("late enlisters"));
        assertEq(uint8(_state(id)), uint8(Domains.State.Drawn));
        address[5] memory drawn = _witnessesOf(id);
        for (uint256 i; i < 5; ++i) {
            for (uint256 j; j < later.length; ++j) {
                assertTrue(drawn[i] != later[j], "enlisted after the request");
            }
        }
    }

    /// A wallet that changes its pledge after the request is drawn as it stood at the request, and answers with the
    /// deposit of its weight then; lowering a pledge reuses its ticket, adding no weight to the list.
    function test_aWitnessThatChangesItsPledgeAfterTheRequestIsDrawnAsAtTheRequest() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet);
        vm.roll(vm.getBlockNumber() + 1);
        vm.prank(ws[0]);
        dm.enlist(PLEDGE / 2);
        _draw(id, keccak256("repledged"));
        assertTrue(_isIn(ws[0], _witnessesOf(id)), "five pledges at the request, five seats");
        uint128[5] memory pledges = _pledgesOf(id);
        for (uint256 i; i < 5; ++i) {
            assertEq(pledges[i], PLEDGE, "weighed as at the request");
        }
        (uint256 pledge, uint256 capacity,,) = dm.witnessOf(ws[0]);
        assertEq(pledge, PLEDGE / 2);
        assertEq(capacity, PLEDGE);
        assertEq(dm.weight(), 5 * PLEDGE);
        assertEq(dm.weightAt(ws[0], vm.getBlockNumber()), PLEDGE / 2, "a request now would weigh the new pledge");
    }

    // ─────────────────────────────────────────── what an answer risks (spec §87)

    /// A re-check's witnesses answer under the minority rule: the one naming another wallet than the settled one loses
    /// its share; and one that committed and never revealed loses as much: a witness that sees it is losing can't keep
    /// its deposit by keeping quiet. Each loses that share of its answer deposit and nothing else.
    function test_a_committed_witness_that_never_reveals_loses_as_a_minority_does() public {
        _bind(DOMAIN, siteWallet);
        _enlist(5);
        uint256 rc = _recheck(DOMAIN);
        _draw(rc, keccak256("recheck minority"));
        address[5] memory drawn = _witnessesOf(rc);
        address[5] memory found = _naming(siteWallet, 3);
        found[3] = liar;
        for (uint256 i; i < 5; ++i) {
            bytes32 c = dm.commitment(rc, drawn[i], found[i], _salt(rc, drawn[i]));
            vm.prank(drawn[i]);
            dm.commit(rc, c);
        }
        // Witness 4 committed, holding its deposit, but never reveals.
        for (uint256 i; i < 4; ++i) {
            vm.prank(drawn[i]);
            dm.reveal(rc, found[i], _salt(rc, drawn[i]));
        }
        _warp(2);
        uint256 supply = unb.totalSupply();
        dm.settle(rc);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, siteWallet, "the binding stands");
        assertEq(_worth(drawn[3]), LOCK - _loss(), "named another wallet: loses its share");
        assertEq(unb.balanceOf(drawn[3]), _stake() - _loss(), "and has the rest of its deposit back, in its wallet");
        assertEq(_worth(drawn[4]), LOCK - _loss(), "committed and didn't reveal: loses as much");
        assertEq(usdc.balanceOf(drawn[4]), 0, "and isn't paid");
        for (uint256 i; i < 3; ++i) {
            assertEq(_worth(drawn[i]), LOCK);
        }
        for (uint256 i; i < 5; ++i) {
            assertEq(dm.pledgedOf(drawn[i]), LOCK - _stake(), "the lock gave the deposit and nothing more");
            assertEq(dm.locked(drawn[i]), 0);
        }
        assertEq(supply - unb.totalSupply(), 2 * _loss() + (_stake() - _stake() / 5 * 5), "the two losses burn");
    }

    /// In a re-check an answer of no file found carries the same risk as a naming one: when three name the bound
    /// wallet and the binding stands, the two that found no file lose their share; when three find no file and it is
    /// overturned, the two that named it lose theirs.
    function test_an_overturning_no_file_answer_carries_the_same_risk() public {
        _bind(DOMAIN, siteWallet);
        _enlist(5);
        uint256 snap = vm.snapshotState();
        uint256 rc = _recheck(DOMAIN);
        _draw(rc, keccak256("no file"));
        address[5] memory drawn = _witnessesOf(rc);
        _answer(rc, _naming(siteWallet, 3), 31);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, siteWallet, "three named it: it stands");
        for (uint256 i = 3; i < 5; ++i) {
            assertEq(_worth(drawn[i]), LOCK - _loss(), "no file, against the settled side: loses its share");
        }
        vm.revertToState(snap);
        rc = _recheck(DOMAIN);
        _draw(rc, keccak256("no file"));
        drawn = _witnessesOf(rc);
        _answer(rc, _naming(siteWallet, 2), 31);
        (w,,) = dm.siteOf(DOMAIN);
        assertEq(w, address(0), "three found no file: overturned");
        for (uint256 i; i < 2; ++i) {
            assertEq(_worth(drawn[i]), LOCK - _loss(), "named the overturned wallet: loses its share");
        }
        for (uint256 i = 2; i < 5; ++i) {
            assertEq(_worth(drawn[i]), LOCK);
        }
    }

    /// A round whose witnesses stay silent doesn't burn its requester's deposit: two name the wallet, three never
    /// answer, so no majority answered against it. The requester has its deposit back less the two fees; the three
    /// drawn that never committed are taken off the list, and weigh nothing in any draw requested after.
    function test_a_round_its_witnesses_leave_silent_refunds_the_requester() public {
        _enlist(5);
        uint256 before = usdc.balanceOf(asker);
        uint256 buffer = s.burnBuffer();
        uint256 id = _request(DOMAIN, siteWallet);
        _draw(id, keccak256("silence"));
        address[5] memory drawn = _witnessesOf(id);
        _answer(id, _naming(siteWallet, 5), 3);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, address(0), "two reveals bind nothing");
        assertEq(usdc.balanceOf(asker), before - 2 * WITNESS_FEE, "the requester has the rest back");
        assertEq(s.burnBuffer(), buffer, "nothing burns");
        for (uint256 i = 2; i < 5; ++i) {
            (,,, bool on) = dm.witnessOf(drawn[i]);
            assertFalse(on, "a drawn witness that never committed is off the list");
            assertEq(dm.weightAt(drawn[i], vm.getBlockNumber()), 0, "and weighs nothing from now on");
            assertEq(_worth(drawn[i]), LOCK, "it posted nothing and loses nothing");
        }
        (,,, bool still) = dm.witnessOf(drawn[0]);
        assertTrue(still);
    }

    /// A round answered against its wallet is the requester's loss: three of five find no file, the deposit less the
    /// fees burns, and the two that named the wallet are the minority.
    function test_a_round_answered_against_its_wallet_burns_the_deposit() public {
        _enlist(5);
        uint256 before = usdc.balanceOf(asker);
        uint256 buffer = s.burnBuffer();
        uint256 id = _request(DOMAIN, siteWallet);
        _draw(id, keccak256("against"));
        address[5] memory drawn = _witnessesOf(id);
        _answer(id, _naming(siteWallet, 2), 31);
        assertEq(usdc.balanceOf(asker), before - DOMAIN_DEPOSIT, "three answered against it: the deposit is lost");
        assertEq(s.burnBuffer() - buffer, DOMAIN_DEPOSIT - 5 * WITNESS_FEE, "the rest of the deposit burns");
        for (uint256 i; i < 5; ++i) {
            assertEq(_worth(drawn[i]), i < 2 ? LOCK - _loss() : LOCK);
        }
    }

    // ─────────────────────────────────────────── re-check, overturn, seasoning, release (R4.15 step 5)

    /// The first five name a wallet the site never served and bind it; five fresh witnesses re-check and find no file:
    /// the binding is overturned and the first five lose their answer deposits, a quarter to the challenger and the
    /// rest burned. The rest of their locked UNB is untouched.
    function test_aRecheckThatOverturnsTakesTheAnswerDepositsAndNothingMore() public {
        (uint256 id, address[5] memory first) = _bind(DOMAIN, liar);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, liar);
        _enlist(5);
        uint256 rc = _recheck(DOMAIN);
        (,,, uint256 unbIn) = dm.depositsOf(rc);
        assertEq(unbIn, _stake(), "the re-check deposits domain.recheck times the largest answer deposit held");
        (,,, bool checking,) = dm.bindingOf(DOMAIN);
        assertTrue(checking);
        assertEq(dm.payee(keccak256(bytes(DOMAIN))), address(0), "nothing is paid while it is re-checked");
        _draw(rc, keccak256("recheck"));
        address[5] memory second = _witnessesOf(rc);
        for (uint256 i; i < 5; ++i) {
            for (uint256 j; j < 5; ++j) {
                assertTrue(second[i] != first[j], "a re-check draws fresh witnesses");
            }
        }
        uint256 supply = unb.totalSupply();
        _answer(rc, _naming(liar, 1), 31);
        (w,,) = dm.siteOf(DOMAIN);
        assertEq(w, address(0), "the binding is gone");
        uint256 taken = 5 * _stake();
        for (uint256 i; i < 5; ++i) {
            assertEq(_worth(first[i]), LOCK - _stake(), "each first witness lost its answer deposit");
            assertEq(dm.locked(first[i]), 0);
            assertEq(dm.pledgedOf(first[i]), LOCK - _stake(), "and nothing more of its lock");
        }
        assertEq(unb.balanceOf(challenger), _stake() + taken / 4, "the challenger's deposit back and a quarter");
        assertEq(usdc.balanceOf(challenger), 0, "its USDC paid the re-check's five fees");
        assertEq(supply - unb.totalSupply(), taken - taken / 4 + _loss(), "the rest burns, and the minority's loss");
        assertEq(unb.balanceOf(address(dm)), 10 * (LOCK - _stake()), "Domains holds the ten locks and nothing else");
        vm.expectRevert(Domains.Closed.selector);
        dm.release(id);
    }

    function test_aRecheckThatAgreesPaysTheChallengersDepositToTheWitnesses() public {
        (, address[5] memory first) = _bind(DOMAIN, siteWallet);
        _enlist(5);
        uint256 deposit = _stake();
        uint256 rc = _recheck(DOMAIN);
        _draw(rc, keccak256("agrees"));
        address[5] memory second = _witnessesOf(rc);
        uint256[5] memory had;
        for (uint256 i; i < 5; ++i) {
            had[i] = unb.balanceOf(first[i]);
        }
        _answer(rc, _naming(siteWallet, 4), 31);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, siteWallet, "the binding stands");
        assertEq(unb.balanceOf(challenger), 0);
        assertEq(usdc.balanceOf(challenger), 0, "its USDC paid the re-check's witnesses");
        uint256 each = deposit / 5;
        for (uint256 i; i < 5; ++i) {
            // The fifth found no file against four that named the wallet: it loses its minority share (spec §87).
            assertEq(_worth(second[i]), i < 4 ? LOCK : LOCK - _loss());
            assertEq(unb.balanceOf(first[i]) - had[i], each, "the challenger's deposit to the first witnesses");
            assertEq(dm.locked(first[i]), _stake(), "still at stake until the binding seasons");
        }
    }

    /// A binding stands `SEASONING` epochs: until then a re-check may come and the first witnesses' answer deposits stay;
    /// after it no re-check is taken, `release` returns them to the witnesses' wallets, and a new request may bind
    /// another wallet.
    function test_aBindingThatSeasonsFreesItsDepositsAndMayChangeHandsAfter() public {
        (uint256 id, address[5] memory first) = _bind(DOMAIN, siteWallet);
        vm.prank(asker);
        vm.expectRevert(Domains.InWindow.selector);
        dm.requestDomain(DOMAIN, liar);
        _warp(dm.SEASONING() - 1);
        vm.expectRevert(Domains.TooEarly.selector);
        dm.release(id);
        _warp(1);
        unb.faucet(challenger, _stake());
        usdc.faucet(challenger, 5 * WITNESS_FEE);
        vm.startPrank(challenger);
        unb.approve(address(dm), type(uint256).max);
        usdc.approve(address(dm), type(uint256).max);
        vm.expectRevert(Domains.Closed.selector);
        dm.recheck(DOMAIN);
        vm.stopPrank();
        dm.release(id);
        for (uint256 i; i < 5; ++i) {
            assertEq(dm.locked(first[i]), 0);
            assertEq(unb.balanceOf(first[i]), _stake(), "every deposit back, to the wallet, once it seasons");
            assertEq(_worth(first[i]), LOCK);
        }
        vm.prank(asker);
        vm.expectRevert(Domains.AlreadyBound.selector);
        dm.requestDomain(DOMAIN, siteWallet);
        _enlist(5);
        uint256 again = _request(DOMAIN, liar);
        _draw(again, keccak256("moved"));
        _answer(again, _naming(liar, 5), 31);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, liar);
    }
}
