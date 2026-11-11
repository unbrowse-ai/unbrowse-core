// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test, Vm} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {LeanClaims} from "../utils/LeanClaims.sol";
import {Merkle} from "../utils/Merkle.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {CoinStakes} from "../../src/coins/CoinStakes.sol";
import {CoinFetch} from "../../src/coins/CoinFetch.sol";

/// @notice Merkle proofs behind an external call, so the handler's frames stay shallow.
contract ProofKit {
    function proofs(bytes32[] memory leaves) external pure returns (bytes32[][] memory ps) {
        ps = new bytes32[][](leaves.length);
        for (uint256 i; i < leaves.length; ++i) {
            ps[i] = Merkle.proof(leaves, i);
        }
    }

    function root(bytes32[] memory leaves) external pure returns (bytes32) {
        return Merkle.root(leaves);
    }
}

/// @notice Drives Settlement and the real coin contracts with random claims (passed and failed lines, several payers and
///         entries, coins launched or not), replays, deposits, withdrawals, burn batches, time, parked buys and payouts.
contract ClaimsHandler is Test {
    LeanSettlement internal s;
    USDC internal usdc;
    UNB internal unb;
    RouteCoins internal coins;
    CoinStakes internal stakes;
    CoinFetch internal fetch;
    uint64 internal immutable epochBlocks;
    ProofKit internal immutable kit = new ProofKit();

    address[3] public payers;
    uint256[3] internal keys;
    address[3] public listers;
    bytes32[3] public entries;
    address public server = makeAddr("server");

    // Ghosts.
    uint256 public charged; // USDC deposits paid for lines
    uint256 public routeOut; // USDC Settlement sent the fetch inside claims
    uint256 public linesCharged; // lines that cost their payer something
    uint256 public burnedOut; // burn buffer swapped or repaid by `burnBatch`
    uint256 public replaysPaid; // replays of a claimed batch that went through (must stay 0)
    uint256 public claims;
    uint256 public legFailures; // coin calls that failed inside a claim (must stay 0 with the real set)
    mapping(bytes32 => uint256) internal _total;
    mapping(bytes32 => uint64) internal _lines;
    mapping(bytes32 => uint64) internal _passed;
    mapping(address => uint256) internal _next;
    bytes internal _last; // the last claimed batch, for replays

    constructor(
        LeanSettlement s_,
        RouteCoins coins_,
        CoinStakes stakes_,
        CoinFetch fetch_,
        address[3] memory listers_,
        bytes32[3] memory entries_
    ) {
        s = s_;
        usdc = USDC(address(s_.usdc()));
        unb = UNB(address(s_.unb()));
        coins = coins_;
        stakes = stakes_;
        fetch = fetch_;
        epochBlocks = s_.epochBlocks();
        listers = listers_;
        entries = entries_;
        for (uint256 i; i < 3; ++i) {
            keys[i] = uint256(keccak256(abi.encode("invariant payer", i)));
            payers[i] = vm.addr(keys[i]);
        }
    }

    function payersList() external view returns (address[3] memory) {
        return payers;
    }

    // ─────────────────────────────────────────────────────────────── actions

    function claim(uint256 who, uint256 n, uint256 failMask, uint256 entryMask, uint256 amountSeed, uint256 serverSeed)
        external
    {
        who %= 3;
        n = bound(n, 1, 5);
        address payer = payers[who];
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](n);
        bytes32[] memory leaves = new bytes32[](n);
        for (uint256 i; i < n; ++i) {
            (ls[i], leaves[i]) = _lineAt(payer, i, failMask, entryMask, amountSeed, serverSeed);
        }
        _send(payer, _signed(who, ls, leaves), ls);
    }

    function _lineAt(
        address payer,
        uint256 i,
        uint256 failMask,
        uint256 entryMask,
        uint256 amountSeed,
        uint256 serverSeed
    ) internal returns (LeanSettlement.Line memory l, bytes32 leaf) {
        uint256 e = (entryMask >> (2 * i)) % 3;
        l.index = _next[payer]++;
        l.entryId = entries[e];
        l.amount = bound(uint256(keccak256(abi.encode(amountSeed, i))), 0, 20e6);
        l.passed = (failMask >> i) & 1 == 0;
        l.holders = _serverOf(payer, (serverSeed >> (2 * i)) % 3, e);
        leaf = _leafOf(l);
    }

    function _serverOf(address payer, uint256 sv, uint256 e) internal view returns (address[] memory h) {
        h = new address[](1);
        h[0] = sv == 0 ? server : sv == 1 ? payer : listers[e];
    }

    function _leafOf(LeanSettlement.Line memory l) internal pure returns (bytes32) {
        bytes32 inner = keccak256(
            abi.encode(l.index, l.entryId, l.amount, l.passed, keccak256(abi.encodePacked(l.holders)), l.bounty)
        );
        return keccak256(bytes.concat(inner));
    }

    function _send(address payer, bytes memory data, LeanSettlement.Line[] memory ls) internal {
        uint256 before = _balance(payer);
        uint256 held = usdc.balanceOf(address(s));
        vm.recordLogs();
        (bool ok,) = address(s).call(data);
        Vm.Log[] memory logs = vm.getRecordedLogs();
        if (!ok) return; // a deposit too small or a cap: the claim reverts whole
        for (uint256 i; i < logs.length; ++i) {
            if (logs[i].emitter == address(s) && logs[i].topics[0] == LeanSettlement.LegFailed.selector) ++legFailures;
        }
        uint256 paid = before - _balance(payer);
        charged += paid;
        routeOut += held - usdc.balanceOf(address(s));
        // At most every line cost something; the rounding bound below reads this as an upper count.
        if (paid != 0) linesCharged += ls.length;
        _last = data;
        ++claims;
    }

    function _balance(address payer) internal view returns (uint256 b) {
        (b,,) = s.account(payer);
    }

    function _signed(uint256 who, LeanSettlement.Line[] memory ls, bytes32[] memory leaves)
        internal
        returns (bytes memory)
    {
        (LeanSettlement.Voucher memory v, bytes memory sig) = _voucher(who, ls, kit.root(leaves));
        return _encode(_repeat(v, ls.length), _repeatSig(sig, ls.length), ls, _proofs(leaves));
    }

    function _repeat(LeanSettlement.Voucher memory v, uint256 n)
        internal
        pure
        returns (LeanSettlement.Voucher[] memory vs)
    {
        vs = new LeanSettlement.Voucher[](n);
        for (uint256 i; i < n; ++i) {
            vs[i] = v;
        }
    }

    function _repeatSig(bytes memory sig, uint256 n) internal pure returns (bytes[] memory sigs) {
        sigs = new bytes[](n);
        for (uint256 i; i < n; ++i) {
            sigs[i] = sig;
        }
    }

    function _encode(
        LeanSettlement.Voucher[] memory vs,
        bytes[] memory sigs,
        LeanSettlement.Line[] memory ls,
        bytes32[][] memory ps
    ) internal pure returns (bytes memory) {
        return abi.encodeCall(LeanSettlement.claimBatch, (vs, sigs, ls, ps));
    }

    function _proofs(bytes32[] memory leaves) internal view returns (bytes32[][] memory) {
        return kit.proofs(leaves);
    }

    /// @dev The payer's running voucher for this epoch, carried forward over `ls`, signed by its own key.
    function _voucher(uint256 who, LeanSettlement.Line[] memory ls, bytes32 root)
        internal
        returns (LeanSettlement.Voucher memory v, bytes memory sig)
    {
        address payer = payers[who];
        bytes32 k = keccak256(abi.encode(payer, s.epoch()));
        for (uint256 i; i < ls.length; ++i) {
            _total[k] += ls[i].amount;
            if (ls[i].passed) ++_passed[k];
        }
        _lines[k] += uint64(ls.length);
        v = LeanSettlement.Voucher(payer, payer, s.epoch(), _total[k], _lines[k], _passed[k], root);
        (uint8 sv, bytes32 r, bytes32 ss) = vm.sign(keys[who], s.voucherDigest(v));
        sig = abi.encodePacked(r, ss, sv);
    }

    function replay() external {
        if (_last.length == 0) return;
        (bool ok,) = address(s).call(_last);
        if (ok) ++replaysPaid;
    }

    function deposit(uint256 who, uint256 amount) external {
        address payer = payers[who % 3];
        amount = bound(amount, 1, 1_000e6);
        usdc.faucet(payer, amount);
        vm.startPrank(payer);
        usdc.approve(address(s), amount);
        s.deposit(amount);
        vm.stopPrank();
    }

    function requestWithdraw(uint256 who, uint256 amount) external {
        address payer = payers[who % 3];
        uint256 spendable = s.spendable(payer);
        if (spendable == 0) return;
        vm.prank(payer);
        s.requestWithdraw(bound(amount, 1, spendable));
    }

    function withdraw(uint256 who) external {
        vm.prank(payers[who % 3]);
        try s.withdraw() {} catch {}
    }

    function launch(uint256 which, uint256 unbIn) external {
        which %= 3;
        if (coins.coinOf(entries[which]) != address(0)) return;
        unbIn = bound(unbIn, 1 ether, 10_000 ether);
        address lister = listers[which];
        unb.faucet(lister, unbIn);
        vm.startPrank(lister);
        unb.approve(address(coins), unbIn);
        try coins.launch(entries[which], unbIn, 0, block.timestamp, lister) {} catch {}
        vm.stopPrank();
    }

    function stakeHeld(uint256 who, uint256 which) external {
        address w = payers[who % 3];
        address coin = coins.coinOf(entries[which % 3]);
        if (coin == address(0)) return;
        uint256 bal = IERC20(coin).balanceOf(w);
        if (bal == 0) return;
        vm.startPrank(w);
        IERC20(coin).approve(address(stakes), bal);
        try stakes.stake(coin, bal, 1 days) {} catch {}
        vm.stopPrank();
    }

    function wait(uint256 minutes_) external {
        minutes_ = bound(minutes_, 1, 2 days / 60);
        vm.warp(block.timestamp + minutes_ * 60);
        vm.roll(vm.getBlockNumber() + minutes_ * 60);
    }

    function burn() external {
        uint256 before = s.burnBuffer();
        try s.burnBatch() {
            burnedOut += before - s.burnBuffer();
        } catch {}
    }

    function completeBuy(uint256 who, uint256 which) external {
        address coin = coins.coinOf(entries[which % 3]);
        if (coin == address(0)) coin = coins.predict(entries[which % 3]);
        try fetch.completeBuy(coin, payers[who % 3]) {} catch {}
    }

    function pullOwed(uint256 which) external {
        vm.prank(listers[which % 3]);
        try fetch.withdraw() {} catch {}
    }

    function claimStake(uint256 who, uint256 which) external {
        address coin = coins.coinOf(entries[which % 3]);
        if (coin == address(0)) return;
        uint256 w = who % 4;
        vm.prank(w == 3 ? listers[which % 3] : payers[w]);
        try stakes.claim(coin) {} catch {}
    }
}

/// @notice Settlement with the real coin set, under random use: Settlement holds exactly what it owes, USDC is
///         conserved across payers, Settlement, escrow, the burn buffer, the stakes, the fetch's parking and the pool,
///         nothing owed exceeds what is held, and no line is paid twice.
/// forge-config: default.invariant.runs = 64
/// forge-config: default.invariant.depth = 100
contract ClaimsInvariantsTest is LeanClaims {
    ClaimsHandler internal h;
    address[3] internal listers;
    bytes32[3] internal entries;
    bytes32[3] internal domains_;
    address[] internal known;

    function setUp() public {
        _setUpLean(6, 1_000_000e6, 100_000_000 ether);
        _listThree();
        h = new ClaimsHandler(s, coins, coinStakes, coinFetch, listers, entries);
        // The handler mints test USDC and UNB for its wallets: it takes the faucets' ownership.
        usdc.transferOwnership(address(h));
        unb.transferOwnership(address(h));
        _fundPayers();
        _launchA();
        _know();
        targetContract(address(h));
    }

    function _listThree() internal {
        _listOne(0, "lister-a", "a.example");
        _listOne(1, "lister-b", "b.example");
        _listOne(2, "lister-c", "c.example");
    }

    function _listOne(uint256 i, string memory name, string memory site) internal {
        listers[i] = _wallet(name);
        entries[i] = _list(listers[i], name, site, 1e6);
        domains_[i] = _domainOf(entries[i]);
    }

    function _domainOf(bytes32 entryId) internal view returns (bytes32 d) {
        (, d,,) = s.entry(entryId);
    }

    function _fundPayers() internal {
        address[3] memory ps = h.payersList();
        for (uint256 i; i < 3; ++i) {
            vm.prank(address(h));
            usdc.faucet(ps[i], 10_000e6);
            vm.startPrank(ps[i]);
            usdc.approve(address(s), 10_000e6);
            s.deposit(10_000e6);
            s.authorizeAgent(ps[i], type(uint128).max, 0);
            vm.stopPrank();
            known.push(ps[i]);
            known.push(listers[i]);
        }
    }

    /// @dev Coin A starts launched and old enough to buy.
    function _launchA() internal {
        vm.prank(address(h));
        unb.faucet(listers[0], 1_000 ether);
        vm.startPrank(listers[0]);
        unb.approve(address(coins), 1_000 ether);
        coins.launch(entries[0], 1_000 ether, 0, block.timestamp, listers[0]);
        vm.stopPrank();
        vm.warp(block.timestamp + 16 minutes);
    }

    function _know() internal {
        known.push(address(s));
        known.push(address(coinFetch));
        known.push(address(coinStakes));
        known.push(address(coinBounties));
        known.push(address(coins));
        known.push(address(coinGraduation));
        known.push(address(pool));
        known.push(lp);
        known.push(address(h));
        known.push(h.server());
        known.push(coinFeeRecipient);
    }

    function _escrow() internal view returns (uint256 e) {
        for (uint256 i; i < 3; ++i) {
            e += s.escrow(domains_[i]);
        }
    }

    function _deposits() internal view returns (uint256 d) {
        address[3] memory ps = h.payersList();
        for (uint256 i; i < 3; ++i) {
            d += _bal(ps[i]);
        }
    }

    function _bal(address w) internal view returns (uint256 b) {
        (b,,) = s.account(w);
    }

    /// Settlement holds exactly what it owes: deposits, escrow, the burn buffer and held route shares.
    function invariant_settlement_holds_exactly_what_it_owes() public view {
        assertEq(usdc.balanceOf(address(s)), _deposits() + _escrow() + s.burnBuffer() + s.heldRoute());
    }

    /// No USDC is made or lost: every unit is with a known party (payers, listers, Settlement, the coin contracts, the
    /// pool and its provider, the burn batch's caller).
    function invariant_usdc_is_conserved() public view {
        uint256 sum;
        for (uint256 i; i < known.length; ++i) {
            sum += usdc.balanceOf(known[i]);
        }
        assertEq(sum, usdc.totalSupply());
    }

    /// What payers paid for lines went to the site, the burn and the route, exactly: the route's part to the fetch
    /// (or held), each line's ⌊65%⌋.
    function invariant_every_charge_is_split_whole() public view {
        assertEq(h.charged(), _escrow() + s.burnBuffer() + h.burnedOut() + h.routeOut() + s.heldRoute());
        assertLe(h.routeOut() * 100, h.charged() * 65, "never more than 65% to the route");
        assertGe(h.routeOut() * 100 + 100 * h.linesCharged(), h.charged() * 65, "less only by rounding, a unit a line");
    }

    /// The fetch holds exactly what it parks and owes; the stakes at least what holders are owed.
    function invariant_nothing_owed_exceeds_what_is_held() public view {
        assertEq(usdc.balanceOf(address(coinFetch)), coinFetch.accounted());
        for (uint256 j; j < 3; ++j) {
            address coin = coins.coinOf(entries[j]);
            if (coin != address(0)) assertLe(_owedOn(coin), usdc.balanceOf(address(coinStakes)));
        }
    }

    function _owedOn(address coin) internal view returns (uint256 owed) {
        address[3] memory ps = h.payersList();
        for (uint256 i; i < 3; ++i) {
            owed += _owedTo(coin, ps[i]) + _owedTo(coin, listers[i]);
        }
    }

    function _owedTo(address coin, address w) internal view returns (uint256 u) {
        (u,,) = coinStakes.owedOf(coin, w);
    }

    /// The real coin contracts never fail inside a claim: every count, route share and note lands.
    function invariant_no_leg_of_the_real_set_fails() public view {
        assertEq(h.legFailures(), 0);
        assertEq(s.heldRoute(), 0);
    }

    function invariant_no_line_is_paid_twice() public view {
        assertEq(h.replaysPaid(), 0);
    }
}
