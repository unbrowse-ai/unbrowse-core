# Deploying the route-coin contracts (`DeployCoins.s.sol`)

`script/DeployCoins.s.sol` deploys `RouteCoins`, `CoinStakes`, `CoinFetch` and `CoinBounties` on an existing UNB, USDC,
Settlement and UNB/USDC pool. None of the four has an owner or a setter: they are wired by address at construction, so
the deployer must send nothing else between the four deployments.

## Devnet

```sh
forge script script/DeployLean.s.sol ...  # or any UNB, USDC, Settlement and UNB pool already on the devnet
COINS_UNB=0x… COINS_USDC=0x… COINS_SETTLEMENT=0x… COINS_UNB_POOL=0x… COINS_FEE_RECIPIENT=0x… \
  forge script script/DeployCoins.s.sol --rpc-url http://127.0.0.1:8545 --broadcast --private-key <anvil key>
```

## Any other chain

Refused unless `COINS_LIVE_CHAIN_ID` equals the chain's id. With that set it only prints the plan (the addresses each
contract will land on, from the deployer's nonce now); it deploys only with `COINS_LIVE_EXECUTE=true` as well. `deploy`
itself runs these checks, so calling it directly skips nothing. Use a key that sends nothing else
while the script runs, and `--slow`, so a transaction that fails on chain stops the run instead of leaving later ones to
land on addresses the earlier ones don't name.

## Environment

| Variable | What | Required |
|---|---|---|
| `COINS_UNB` | UNB (18 decimals: checked) | always |
| `COINS_USDC` | USDC's ERC-20 interface (6 decimals on Arc) | always |
| `COINS_SETTLEMENT` | Settlement; must answer `entry`, `controllerOf`, `epoch` | always |
| `COINS_UNB_POOL` | the UNB/USDC pool adapter (`V4UnbPool`; `UnbPool` on a devnet); must trade `COINS_USDC` for `COINS_UNB` and answer `meanQuoteUnbOut` (`IUnbPoolMean`) | always |
| `COINS_FEE_RECIPIENT` | `RouteCoins.FEE_RECIPIENT`, who pulls the curve's trade fee | always |
| `COINS_LIVE_CHAIN_ID` | the chain id, acknowledging a live deployment on it | off a devnet |
| `COINS_LIVE_EXECUTE` | `true` to send; otherwise a live run is a dry run | off a devnet, to deploy |

Every number is a named constant in the script: the `route_coin.*` values of `protocol/params.toml`, each with its key in
a comment, and the proposed ones (`FETCH_WINDOW`, `FETCH_MAX_DRIFT_BPS`, `FETCH_GAS`) marked "proposed, not in
params.toml". `route_coin.curve_share` is not read: the whole supply goes on the curve.

## What it checks

Before sending: each address has code, UNB counts in 18 decimals, the pool trades the named USDC for the named UNB and
answers its mean, and Settlement answers the views the coins read. Before each deployment: the deployer's nonce is the
planned one. After: every contract names the others and carries the numbers above, no contract
answers an owner, admin, role, pause or proxy view or dispatches a function that moves such a power or keeps an ERC-1967
slot, and every contract is within EIP-170.

## Output

The addresses, one per line, then one JSON object to put under the network file's `deployment` as `coins`
(`unbrowse-node/app/networks/<network>.json`): `route_coins`, `route_coin_implementation`, `coin_stakes`, `coin_fetch`,
`coin_bounties`, `chain_id` and `block` (the
chain head the script ran against, at or before the deployment). Tests: `test/coins/DeployCoins.t.sol`.
