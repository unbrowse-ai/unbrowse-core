// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ERC721} from "@openzeppelin/contracts/token/ERC721/ERC721.sol";
import {Clones} from "@openzeppelin/contracts/proxy/Clones.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {IERC1271} from "@openzeppelin/contracts/interfaces/IERC1271.sol";
import {SignatureChecker} from "@openzeppelin/contracts/utils/cryptography/SignatureChecker.sol";
import {LeanSettlement} from "./LeanSettlement.sol";
import {RouteStakes} from "./RouteStakes.sol";

/// @title Route positions: stake on one route as an NFT you can sell (docs/STAKE-ROUTES.md rule 10)
/// @notice A position holds stake of new UNB on one route and collects that route's pool. Each is an ERC-721 token with
///         its own wallet, a minimal proxy (`PositionWallet`) made when the token is minted, which is the staker of
///         record in `RouteStakes`. So every rule on stake applies to a position unchanged, because it is a wallet's
///         stake like any other: the warm-up, the check it needs before it counts (R6.27), cooling for `claims.unbond`
///         epochs when taken off, the early weight fixed when staked (R6.38), the juror's clock, and the backing forfeit
///         when a fraud proof about the route reaches it (R6.31), whoever holds the token then.
///
///         - **The holder acts, nobody else.** Only the token's owner now may add to it (`increase`), take stake off
///           (`decrease`), take the UNB that has cooled (`withdraw`), collect its fees (`collect`) or `burn` it once
///           it's empty. An address the owner approved may transfer the token but not act through it. A transfer moves
///           nothing in `RouteStakes`: the stake, its check, its weight, its fees not yet collected and its USDC still
///           vesting stay with the position's wallet, and so go to whoever holds the token, as fees do in Uniswap v3's
///           positions. That shape (mint, increase, decrease, collect, burn) is reused here; its code, which is GPL, is
///           not.
///         - **Checks.** A position counts once its wallet has checked the route (R6.27). The holder checks it through
///           the court's `check` from a payer wallet of its own, paying for a line at the listed price: the wallet
///           answers ERC-1271 for the court's link of that payer to it (`FraudCourt.payerDigest`) when the token's owner
///           signed it, and for nothing else. The check is the wallet's, so a buyer inherits it (§8, "A position's check
///           after a sale").
///         - **No withholding.** A position's wallet never lists, so Settlement never withholds its pay into a bond
///           (R6.9 reads only a wallet that lists, `LeanSettlement._lists`): its fees vest whole in USDC and `collect`
///           sends them to the holder once vested. Its wallet signs nothing else, so it can't list, post a bounty, or
///           be a bounty's builder.
///         - **Only new UNB.** `mint` and `increase` take UNB from the holder. Nothing moves stake a wallet already has
///           into a position, so earned stake (a bounty builder's part, withheld claim pay) and a lister's default
///           stake stay in that wallet's bond and can't be sold ahead of a fraud proof (§6).
///
/// @dev   There is no owner and no admin, no fee and no market (R10.3). Deployed after Settlement, naming it.
contract RoutePositions is ERC721 {
    using SafeERC20 for IERC20;

    /// @notice One position: its wallet, the staker of record, and the route it stakes on.
    struct Position {
        PositionWallet wallet;
        bytes32 route;
    }

    LeanSettlement public immutable settlement;
    RouteStakes public immutable stakes;
    IERC20 public immutable unb;
    /// @notice The wallet every position's minimal proxy runs.
    address public immutable implementation;
    /// @notice Positions minted so far; the last one's id.
    uint256 public minted;

    mapping(uint256 => Position) private _positions;

    /// @notice Position `id` was minted with wallet `wallet`, staking `amount` UNB on `route`.
    event Minted(uint256 indexed id, address indexed wallet, bytes32 indexed route, uint256 amount);
    /// @notice `amount` UNB more was staked on position `id`'s route.
    event Increased(uint256 indexed id, uint256 amount);
    /// @notice `amount` of position `id`'s stake was taken off its route, to cool (R6.24).
    event Decreased(uint256 indexed id, uint256 amount);
    /// @notice `amount` UNB that had cooled off position `id`'s route was sent to `to`.
    event Withdrawn(uint256 indexed id, address indexed to, uint256 amount);
    /// @notice Position `id` collected `collected` USDC of pool earnings, to vest, and sent `paid` USDC that had vested
    ///         to `to`.
    event Collected(uint256 indexed id, address indexed to, uint256 collected, uint256 paid);

    error NotHolder();
    error NotEmpty();
    error Nothing();

    constructor(LeanSettlement settlement_) ERC721("Unbrowse route position", "UNBPOS") {
        settlement = settlement_;
        stakes = settlement_.stakes();
        unb = settlement_.unb();
        implementation = address(new PositionWallet(settlement_));
    }

    modifier onlyHolder(uint256 id) {
        if (ownerOf(id) != msg.sender) revert NotHolder();
        _;
    }

    /// @notice Mints a position to the caller staking `amount` of its UNB on `route`, which the caller must have let
    ///         this contract take. It counts from the close of the epoch its wallet checks the route in.
    function mint(bytes32 route, uint256 amount) external returns (uint256 id, address wallet) {
        id = ++minted;
        wallet = Clones.cloneDeterministicWithImmutableArgs(implementation, abi.encode(id), bytes32(id));
        _positions[id] = Position(PositionWallet(wallet), route);
        _mint(msg.sender, id);
        _stake(id, amount);
        emit Minted(id, wallet, route, amount);
    }

    /// @notice Stakes `amount` more of the holder's UNB on position `id`'s route, at the route's early weight now.
    function increase(uint256 id, uint256 amount) external onlyHolder(id) {
        _stake(id, amount);
        emit Increased(id, amount);
    }

    /// @notice Takes `amount` of position `id`'s stake off its route: it stops counting now and cools for
    ///         `claims.unbond` epochs, still reachable by a fraud proof, before `withdraw` can take it (R6.24, R6.31).
    function decrease(uint256 id, uint256 amount) external onlyHolder(id) {
        Position storage p = _positions[id];
        p.wallet.unstake(p.route, amount);
        emit Decreased(id, amount);
    }

    /// @notice Sends the holder position `id`'s UNB that has finished cooling off its route.
    function withdraw(uint256 id) external onlyHolder(id) returns (uint256 amount) {
        Position storage p = _positions[id];
        amount = p.wallet.withdraw(p.route, msg.sender);
        if (amount == 0) revert Nothing();
        emit Withdrawn(id, msg.sender, amount);
    }

    /// @notice Collects position `id`'s pool earnings, to vest over Settlement's VEST_EPOCHS as every claim does, and
    ///         sends the holder its USDC that has vested. Earnings not yet collected, and USDC still vesting, stay with
    ///         the position for whoever holds it then.
    function collect(uint256 id) external onlyHolder(id) returns (uint256 collected, uint256 paid) {
        Position storage p = _positions[id];
        (collected, paid) = p.wallet.collect(p.route, msg.sender);
        if (collected == 0 && paid == 0) revert Nothing();
        emit Collected(id, msg.sender, collected, paid);
    }

    /// @notice Burns position `id` once nothing is left in it: no stake staked, cooling or frozen, no UNB to withdraw,
    ///         nothing earned to collect and no USDC vesting or vested.
    function burn(uint256 id) external onlyHolder(id) {
        Position storage p = _positions[id];
        address w = address(p.wallet);
        (,, uint256 earned) = stakes.stakeOf(p.route, w);
        if (
            earned != 0 || stakes.assigned(w) != 0 || settlement.filledOf(w) != 0 || settlement.vestingOf(w) != 0
                || settlement.vestedOf(w) != 0
        ) revert NotEmpty();
        delete _positions[id];
        _burn(id);
    }

    /// @notice Position `id`'s wallet, the staker of record in `RouteStakes`, and the route it stakes on. Its stake,
    ///         check, weight and earnings are read there (`stakeOf`, `checkOf`, `weightOf`), and its USDC vesting in
    ///         Settlement (`vestingOf`, `vestedOf`).
    function positionOf(uint256 id) external view returns (address wallet, bytes32 route) {
        Position storage p = _positions[id];
        return (address(p.wallet), p.route);
    }

    /// @notice The wallet position `id` has or will have: its address is fixed by its id.
    function walletOf(uint256 id) external view returns (address) {
        return Clones.predictDeterministicAddressWithImmutableArgs(implementation, abi.encode(id), bytes32(id));
    }

    /// @dev Moves `amount` of the caller's UNB to position `id`'s wallet, which stakes it on the route in its own name.
    function _stake(uint256 id, uint256 amount) private {
        Position storage p = _positions[id];
        unb.safeTransferFrom(msg.sender, address(p.wallet), amount);
        p.wallet.stake(p.route, amount, msg.sender);
    }
}

/// @title A position's wallet, the staker of record for one `RoutePositions` token
/// @notice Run by a minimal proxy per position, whose immutable argument is the token's id. It does only what
///         `RoutePositions` asks for the token's owner, and signs only the court's link of a payer wallet to it for a
///         check (ERC-1271), when the token's owner signed that link.
contract PositionWallet is IERC1271 {
    using SafeERC20 for IERC20;

    RoutePositions public immutable positions;
    LeanSettlement public immutable settlement;
    RouteStakes public immutable stakes;
    IERC20 private immutable _unb;
    IERC20 private immutable _usdc;

    error NotPositions();

    constructor(LeanSettlement settlement_) {
        positions = RoutePositions(msg.sender);
        settlement = settlement_;
        stakes = settlement_.stakes();
        _unb = settlement_.unb();
        _usdc = settlement_.usdc();
    }

    modifier onlyPositions() {
        if (msg.sender != address(positions)) revert NotPositions();
        _;
    }

    /// @notice The position this wallet holds stake for.
    function tokenId() public view returns (uint256) {
        return abi.decode(Clones.fetchCloneArgs(address(this)), (uint256));
    }

    /// @notice Stakes `amount` UNB, just sent here, on `route` in this wallet's name (`RouteStakes.stakeOn`). Settlement
    ///         takes only what this wallet's free UNB there doesn't cover; whatever UNB is left here goes back to `rest`.
    function stake(bytes32 route, uint256 amount, address rest) external onlyPositions {
        _unb.forceApprove(address(settlement), amount);
        stakes.stakeOn(route, amount);
        _unb.forceApprove(address(settlement), 0);
        uint256 left = _unb.balanceOf(address(this));
        if (left != 0) _unb.safeTransfer(rest, left);
    }

    /// @notice Takes `amount` of this wallet's stake off `route`, to cool (`RouteStakes.unstakeFrom`).
    function unstake(bytes32 route, uint256 amount) external onlyPositions {
        stakes.unstakeFrom(route, amount);
    }

    /// @notice Frees what has cooled off `route` (`RouteStakes.release`), takes all of this wallet's UNB out of its
    ///         bond from Settlement (`unbond`) and sends it to `to`. Returns what was sent.
    function withdraw(bytes32 route, address to) external onlyPositions returns (uint256 amount) {
        stakes.release(route);
        (uint256 bond, uint256 filled,,,) = settlement.bondOf(address(this));
        if (filled <= bond) return 0;
        amount = filled - bond;
        settlement.unbond(amount);
        _unb.safeTransfer(to, amount);
    }

    /// @notice Collects this wallet's earnings on `route` into vesting (`collectPool`), when there are any, and sends
    ///         `to` its USDC that has vested (`withdrawVested`). Returns both amounts.
    function collect(bytes32 route, address to) external onlyPositions returns (uint256 collected, uint256 paid) {
        (,, uint256 earned) = stakes.stakeOf(route, address(this));
        if (earned != 0) collected = settlement.collectPool(route);
        if (settlement.vestedOf(address(this)) != 0) {
            paid = settlement.withdrawVested();
            _usdc.safeTransfer(to, paid);
        }
    }

    /// @notice ERC-1271, for one thing only: the court's link of a payer wallet to this wallet for a check
    ///         (`FraudCourt.payerDigest(this, payer)`, §73.5 item 5). `signature` is `abi.encode(payer, sig)`, where
    ///         `sig` is the token's owner's own signature over that digest. Any other digest, such as a listing's, is
    ///         refused, so a position can't list or be named a builder.
    function isValidSignature(bytes32 hash, bytes calldata signature) external view returns (bytes4) {
        (address payer, bytes memory sig) = abi.decode(signature, (address, bytes));
        if (hash != stakes.court().payerDigest(address(this), payer)) return bytes4(0xffffffff);
        if (!SignatureChecker.isValidSignatureNow(positions.ownerOf(tokenId()), hash, sig)) return bytes4(0xffffffff);
        return IERC1271.isValidSignature.selector;
    }
}
