# Deploying the route-coin contracts (`DeployCoins.s.sol`)

`script/DeployCoins.s.sol` deploys `RouteCoins`, `CoinStakes`, `CoinFetch`, `CoinBounties` and `CoinGraduation` (which
deploys the pools' `CoinInitGuardHook`) on an existing UNB, USDC, Settlement, UNB/USDC pool and Uniswap v4 PoolManager.
None of the five has an owner or a setter: they are wired by address at construction, so the deployer must send nothing
else between the five deployments.

## Devnet

```sh
FOUNDRY_PROFILE=v4 forge build          # v4-core's PoolManager (solc 0.8.26) into out/v4
forge script script/DeployLean.s.sol ...  # or any UNB, USDC, Settlement and UNB pool already on the devnet
COINS_UNB=0x… COINS_USDC=0x… COINS_SETTLEMENT=0x… COINS_UNB_POOL=0x… COINS_FEE_RECIPIENT=0x… \
  forge script script/DeployCoins.s.sol --rpc-url http://127.0.0.1:8545 --broadcast --private-key <anvil key>
```

On chain 31337 or 1337 an unset `COINS_POOL_MANAGER` deploys v4-core's PoolManager from `out/v4` first (its owner, v4's
protocol-fee controller, is the deployer: devnet only).

## Any other chain

Refused unless `COINS_LIVE_CHAIN_ID` equals the chain's id. With that set it only prints the plan (the addresses each
contract will land on, from the deployer's nonce now); it deploys only with `COINS_LIVE_EXECUTE=true` as well.
`COINS_POOL_MANAGER` must name the chain's own v4 PoolManager (`arc.v4-poolmanager`). Use a key that sends nothing else
while the script runs, and `--slow`, so a transaction that fails on chain stops the run instead of leaving later ones to
land on addresses the earlier ones don't name.

## Environment

| Variable | What | Required |
|---|---|---|
| `COINS_UNB` | UNB (18 decimals: checked) | always |
| `COINS_USDC` | USDC's ERC-20 interface (6 decimals on Arc) | always |
| `COINS_SETTLEMENT` | Settlement; must answer `entry`, `controllerOf`, `epoch` | always |
| `COINS_UNB_POOL` | the UNB/USDC pool adapter (`V4UnbPool`; `UnbPool` on a devnet); must trade `COINS_USDC` for `COINS_UNB` | always |
| `COINS_FEE_RECIPIENT` | `RouteCoins.FEE_RECIPIENT`, who pulls the curve's trade fee | always |
| `COINS_POOL_MANAGER` | the Uniswap v4 PoolManager | off a devnet |
| `COINS_LIVE_CHAIN_ID` | the chain id, acknowledging a live deployment on it | off a devnet |
| `COINS_LIVE_EXECUTE` | `true` to send; otherwise a live run is a dry run | off a devnet, to deploy |

Every number is a named constant in the script: the `route_coin.*` values of `protocol/params.toml`, each with its key in
a comment, and the proposed ones (`FETCH_WINDOW`, `FETCH_MAX_DRIFT_BPS`, `FETCH_GAS`, `GRADUATION_GAS`, `POOL_LP_FEE`,
`POOL_TICK_SPACING`, `POOL_OBSERVE_STEP_BPS`) marked "proposed, not in params.toml".

## What it checks

Before sending: each address has code, UNB counts in 18 decimals, the pool trades the named USDC for the named UNB, and
Settlement answers the views the coins read. Before each deployment: the deployer's nonce is the planned one. After:
every contract names the others and carries the numbers above, the hook's address carries `beforeInitialize` and no
other permission bit, a sample entry's coin could seed its pool at the reserves every curve sells out at, no contract
answers an owner, admin, role, pause or proxy view or dispatches a function that moves such a power or keeps an ERC-1967
slot, and every contract is within EIP-170.

## Output

The addresses, one per line, then one JSON object to put under the network file's `deployment` as `coins`
(`unbrowse-node/app/networks/<network>.json`): `route_coins`, `route_coin_implementation`, `coin_stakes`, `coin_fetch`,
`coin_bounties`, `coin_graduation`, `coin_init_guard_hook`, `pool_manager`, `hook_salt`, `chain_id` and `block` (the
chain head the script ran against, at or before the deployment). Tests: `test/coins/DeployCoins.t.sol`.
