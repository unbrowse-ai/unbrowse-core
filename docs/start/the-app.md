# The app

`unbrowse app` opens a window onto the node on this machine. The window talks to the node over `127.0.0.1` with the
owner's token (`/owner/*`, [CLI.md §6](../CLI.md#6-owner-commands)), starts the node when nothing answers, and leaves
it running when it closes: agents keep working without it.

There are two windows over the same owner commands. The **native** one (`unbrowse-node/window`, Zig on nanoui) is
what `unbrowse app` opens on every platform. The **web** one (`unbrowse-node/app/ui`, React on the TypeScript SDK's
owner client) shows inside the app on a Mac when it is started with `--web`, or in a browser from its dev server
([app/ui/README.md](../../unbrowse-node/app/ui/README.md)).

## The screens

The sidebar, in order (`window/src/app.zig` `screen_labels`; the web window's `app/ui/src/App.tsx`):

| Screen | What it holds | Code |
|---|---|---|
| **Node** | The node at a glance: its city (each site a building, each route a door, a light from the agent to the door on each call), what it earned, the agent's eye on the current walk, what it does and what it learned while you browsed. On a live chain, the USDC the node's key needs ("USDC for your node", [ONBOARDING.md §3](../ONBOARDING.md#3-paying-your-own-way)) | `screens/overview.zig`, `city.zig`, `eye.zig`; `Overview.tsx` |
| **Live** | A walk as it happens: the browser's pictures, the calls weighed against the goal and the one kept, with what picked it; a heal's re-walk too. Native window only | `screens/live.zig`, `kept.zig` |
| **Browser** | The node's browsers, one per site agents use. Click and type on the live picture to sign in, enter a code or pass a check | `screens/hands.zig`; `Browser.tsx` |
| **My routes** | Every route this node knows, with its inputs, last call and standing (`Not listed`, `Listed, held here`, …). Try one, list one, delete one | `screens/routes.zig`; `Routes.tsx` |
| **Wallet** | The node's address and linked owner, deposit, earnings and the UNB bond; deposit, withdraw, withdraw vested, post or unbond bond; your fee; the recovery phrase and restore; an encrypted backup of the node's key and restore from it; your wallet's nodes, the keys it granted and what its wallet sends to grant this node's; the **agent keys** (New agent key, Revoke). On a devnet, test tokens and Advance a day. The web window keeps the address, identity, agent keys, bond and recovery phrase under Advanced | `screens/wallet.zig`; `Wallet.tsx` |
| **Vault** | Logins (add, rotate, remove, a one-time code key, import passwords) and the live sessions on this node (import a site's session, forget one) | `screens/vault.zig`; `Vault.tsx` |
| **Agent access** | The agents that can reach this node, each key's cap per epoch and expiry, and how an agent connects, with example requests to copy | `screens/access.zig`; `Access.tsx` |
| **Activity** | Every call, walk and chain write, with its result and transaction. Export it as CSV | `screens/activity.zig`; `Activity.tsx` |
| **Leaderboard** | Contributors ranked by the paid fetches their routes served, computed from the chain's listing and claim logs | `screens/board.zig`; `Leaderboard.tsx` |
| **Settings** | Pause, map while browsing, the peer network, private networks, serving routes for others, updates, the API port, sharing, the per-fetch maximum, the browser, excluded sites. Each control saves itself ([node-settings.md](../reference/node-settings.md)) | `screens/settings.zig`; `Settings.tsx` |

The web window opens on **Welcome** for a new key or new terms (`Welcome.tsx`), and has no Live screen.

## What the node asks you

The node asks you for no confirmation (R1.31). Agents never wait for you over a fee: the node pays another
contributor's fee itself, up to the per-fetch maximum, and each agent key stays within its cap (`agents.rs`, `api.rs`
`call_entry`). A card goes into a checkout, or with a route that pays by card, with no prompt: what to ask you first is
the agent's call, and the activity log names the card and the page. The window brings itself forward only when an
agent asks for your hands (`api/browse.rs` `ask_owner`, `hands.rs`):

| What | When | How long it waits |
|---|---|---|
| A page only you can pass | an agent's `ask_owner` (a sign-in the vault has no login for, a two-step code, a check that wants a person): the page shows on Browser | 5 minutes (`hands::ASK_WAIT`), or the agent's `--timeout` up to 1800 seconds |

What you type on a page you take is never shown to the agent ([unbrowse-node/README.md](../../unbrowse-node/README.md#the-owners-hands-on-a-page)).

Next: [Connect your agent](../guides/connect-your-agent.md).
