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
| **Node** | The node at a glance: its city (each site a building, each route a door, a light from the agent to the door on each call), what it earned, the agent's eye on the current walk, what it does and what it learned while you browsed. Until the node can pay its own way, how much to add to start it ([ONBOARDING.md §3](../ONBOARDING.md#3-paying-your-own-way)) | `screens/overview.zig`, `city.zig`, `eye.zig`; `Overview.tsx` |
| **Live** | A walk as it happens: the browser's pictures, the calls weighed against the goal and the one kept, with what picked it; a heal's re-walk too. Native window only | `screens/live.zig`, `kept.zig` |
| **Browser** | The node's browsers, one per site agents use. Click and type on the live picture to sign in, enter a code or pass a check | `screens/hands.zig`; `Browser.tsx` |
| **My routes** | Every route this node knows, with its inputs, last call and standing (`Not listed`, `Listed, held here`, …). Try one, list one, delete one | `screens/routes.zig`; `Routes.tsx` |
| **Money** | Your **Balance**, one number in dollars, with **Add funds**, or "Add $X to start" while it is too low to start; each agent's daily limit and what it spent today; earnings as **Available**, **On hold** (14 days) and the **Security hold** in UNB points, with **Cash out**, which sends what is available to your account; your fee; the **agent keys** (New agent key, Revoke). Network fees come out of the same balance. **Advanced**, in both windows: the node's address and your linked account, the deposit and withdrawing it, the security hold, stake and verifying, paying agents from your account, the backup key and restore, an encrypted backup of the node's key and restore from it; in test mode, test funds and Advance a day | `screens/wallet.zig`; `Money.tsx` |
| **Vault** | Logins (add, rotate, remove, a one-time code key, import passwords) and the live sessions on this node (import a site's session, forget one) | `screens/vault.zig`; `Vault.tsx` |
| **Agent access** | The agents that can reach this node, each key's daily limit and expiry, and how an agent connects, with example requests to copy | `screens/access.zig`; `Access.tsx` |
| **Activity** | Every call, walk and payment, with its result and its reference. Export it as CSV | `screens/activity.zig`; `Activity.tsx` |
| **Leaderboard** | Contributors ranked by the paid fetches their routes served, counted from the network's listings and the usage it collected | `screens/board.zig`; `Leaderboard.tsx` |
| **Settings** | Pause, map while browsing, the peer network, private networks, serving routes for others, updates, the API port, sharing, the per-fetch maximum, the linked wallet, the backup key, the browser, excluded sites. Each control saves itself ([node-settings.md](../reference/node-settings.md)) | `screens/settings.zig`; `Settings.tsx` |

Both windows ask first: the node holds off the network until its owner has seen the current terms and chosen whether to
keep it off (`screens/first_run.zig`; `Welcome.tsx`). The native window shows the terms themselves, as the node carries
them; looking at either screen records nothing.

The web window opens on **Welcome** for a new key or new terms (`Welcome.tsx`), in two steps: Connect your agent
(`unbrowse connect`, to copy); Add $X to start. There is no sign-in: the node uses its own wallet (spec §86). The web window has no Live screen.

## What the node asks you

Agents never wait for you over a fee: the node pays another contributor's fee itself, up to the per-fetch maximum,
and each agent key stays within its daily limit (`agents.rs`, `api.rs` `call_entry`). A card is the exception: the
first fill on a checkout waits for you to approve paying with that card on that site (one approval covers that
checkout for 10 minutes), and every route call that pays by card waits for you (`api/browse.rs` `approve_checkout`,
`api/call.rs` `approve_route_payment`). The window brings itself forward only when an
agent asks for your hands (`api/browse.rs` `ask_owner`, `hands.rs`):

A check the agent can see for itself — a checkbox, an image grid, a slider, a queued page — never brings your window
forward: `unbrowse_challenge` shows the agent a picture of the page, and the node takes its clicks one step at a time.

| What | When | How long it waits |
|---|---|---|
| A page only you can pass | an agent's `ask_owner` (a sign-in the vault has no login for, a two-step code, a check that wants a person): the page shows on Browser | 5 minutes (`hands::ASK_WAIT`), or the agent's `--timeout` up to 1800 seconds |
| A payment with a vault card | the first card fill on a checkout, and every route call that pays by card: the window shows the card, the site, and for a route what it does and sends | 5 minutes (`hands::ASK_WAIT`); no answer fills nothing |

What you type on a page you take is never shown to the agent ([unbrowse-node/README.md](../../unbrowse-node/README.md#the-owners-hands-on-a-page)).

Next: [Connect your agent](../guides/connect-your-agent.md).
