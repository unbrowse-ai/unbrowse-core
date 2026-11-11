# The route-coin deploy module (`DeployCoins.s.sol`)

`script/DeployCoins.s.sol` is an abstract Foundry module: the route-coin set's part of the one deployment. It has no
entry point of its own. The coin contracts can't be deployed against a Settlement that already exists, because
Settlement names them in its constructor, so they are always deployed in the same run as the rest of the set:

| Nonce | Contract | Deployed by |
|---|---|---|
| n | `Domains` | `DeployLean` |
| n+1 | `RouteCoins` (makes the `RouteCoin` implementation) | `deployCoins` |
| n+2 | `CoinStakes` | `deployCoins` |
| n+3 | `CoinFetch` | `deployCoins` |
| n+4 | `CoinBounties` | `deployCoins` |
| n+5 | `LeanSettlement` (makes `Listings` and `FailureCap`) | `DeployLean` |

`script/DeployLean.s.sol` inherits the module and is the one script: it runs on a local devnet only (chain 31337 or
1337). A live network is deployed by `unbrowse-node chain deploy`, in the same order. None of the four coin contracts
has an owner or a setter: they are wired by address at construction, so the deployer must send nothing else between
the six creations.

## What the module has

| Member | Kind | What it does |
|---|---|---|
| `Inputs { unb, usdc, settlement, unbPool, feeRecipient }` | struct | what the coin set is built on: the addresses `DeployLean` deployed, or predicted for Settlement |
| `Plan { deployer, nonce, routeCoins, stakes, fetch, bounties }` | struct | where the four land |
| `Deployment { routeCoins, stakes, fetch, bounties, implementation }` | struct | where they went |
| `validate(inputs)` | public view | before anything is sent: UNB, USDC and the pool have code; UNB counts in 18 decimals; the pool trades this USDC for this UNB; the pool answers `meanQuoteUnbOut` (`IUnbPoolMean`, audit round 2 M-1). Settlement is checked after it is deployed (`DeployLean.checkLean`) |
| `plan(deployer)` | public view | `planFrom(deployer, the deployer's nonce now)` |
| `planFrom(deployer, first)` | public pure | the four addresses from nonce `first` on: `RouteCoins` at `first`, then `CoinStakes`, `CoinFetch` and `CoinBounties` |
| `deployCoins(inputs, plan)` | internal | deploys the four as planned, naming `inputs.settlement`, checking the key's nonce before each (`_expectNonce`). Internal, so `forge script --sig` can't reach it: the one way in is `DeployLean.runFrom`, which is held to a devnet and validates the inputs first |
| `check(deployment, inputs)` | public view | every contract names the others and the inputs, and carries the numbers below; no contract answers an owner, admin, role, pause or proxy view (`noAdmin`); each is within EIP-170 |
| `noAdmin(target, name)` | public view | `target` answers none of the usual owner, admin, role, pause or proxy views, dispatches none of the usual functions that move such a power, and keeps nothing in ERC-1967's slots |
| `print(deployment)` | public | logs each address, then the `coins` object below |
| `artifact(deployment)` | public | the `coins` object alone |

`DeployLean` adds `run`, `runFrom(deployer)`, `checkLean` (Settlement's links to `Domains`, the coins, `Listings` and
the DNSSEC verifier, whose owner must be zero; `noAdmin` and EIP-170 for Settlement, `Domains`, `Listings` and
`FailureCap`) and `printLean`. Its environment is optional: `IDENTITY_REGISTRY` (the chain's ERC-8004 registry; unset,
a listing names its contributor by wallet) and `COINS_FEE_RECIPIENT` (who the curves' trade fee accrues to; unset, the
deployer).

```sh
cd unbrowse-settlement
forge script script/DeployLean.s.sol --rpc-url http://127.0.0.1:8545 --broadcast --private-key <anvil key>
```

## Numbers

Every number is a named constant in the module, checked by `check` after the deployment:

| Constant | Value | Parameter |
|---|---|---|
| `ROUTE_COIN_SUPPLY` | 1,000,000,000 coins, all on the curve | `route_coin.supply` (`route_coin.curve_share` is not read) |
| `ROUTE_COIN_VIRTUAL_UNB` | 30,000,000 UNB | `route_coin.virtual_unb` |
| `ROUTE_COIN_TRADE_FEE_BPS` | 100 (1%) | `route_coin.trade_fee` |
| `ROUTE_COIN_SNIPE_START_BPS` | 5,000 (50%) | `route_coin.snipe_start` |
| `ROUTE_COIN_SNIPE_WINDOW` | 5 minutes | `route_coin.snipe_window` |
| `ROUTE_COIN_UNSTAKE_DELAY` | 24 hours | `route_coin.unstake_delay`: `CoinStakes.DEFAULT_DELAY` |
| `ROUTE_COIN_BOUNTY_LISTER_SHARE_BPS` | 5,000 (50%) | `route_coin.bounty_lister_share` |
| `ROUTE_COIN_BOUNTY_USE_CAP_BPS` | 500 (5%) | `route_coin.bounty_use_cap` |
| `FETCH_WINDOW` | 900 s | proposed, not in `params.toml`: `CoinFetch.WINDOW` |
| `FETCH_MAX_DRIFT_BPS` | 100 (1%) | proposed, not in `params.toml`: `CoinFetch.MAX_DRIFT_BPS` |
| `FETCH_GAS` | 1,500,000 | proposed, not in `params.toml`: `CoinFetch.FETCH_GAS` |

## Output

`print` logs the addresses, one per line, then one JSON object to put under the network file's `deployment` as `coins`
(`unbrowse-node/app/networks/<network>.json`): `route_coins`, `route_coin_implementation`, `coin_stakes`,
`coin_fetch`, `coin_bounties`, `chain_id` and `block` (the chain head the script ran against, at or before the
deployment).

Tests: `test/lean/DeployLean.t.sol`, which runs the whole deployment in-test, sends an unplanned transaction at each
step to show the nonce check (or, with it off, the next constructor) catches it, refuses inputs that can't carry the
set, and probes for an admin.
