# Privacy Policy

Version 2026-10-29. Effective 29 October 2026.

This policy is from Unbrowse AI Pte. Ltd. (UEN 202425961N, Singapore) ("Unbrowse", "we") and covers the Unbrowse
node, its window, CLI and SDK (the "Software"). The unbrowse.ai website and hosted services have their own policy at
[unbrowse.ai/privacy](https://unbrowse.ai/privacy).

## The short version

The node runs on your machine. Unbrowse does not run a server the node reports to: this version of the Software sends
no telemetry, analytics, or usage data to us. What leaves your machine goes to the sites you call, to other nodes you
deal with, and to public blockchains, all because you or your agents asked.

## What stays on your machine

- Your root key and wallet, in your system keychain.
- Your vault: logins, passwords, and one-time-code keys.
- Cookies, tokens, and browser profiles for the sites you visit.
- The routes your node learns, its activity log, settings, and agents' keys.

We never receive any of these. You can delete them by deleting the node's data folder and keychain items.

## What leaves your machine, and to whom

- **Sites you call.** Your node calls sites the way your browser would, from your IP address and with your sessions.
  Those sites' own privacy policies apply.
- **Other nodes.** When your node joins the peer network it publishes its wallet address, peer ID, network
  addresses (which can include your IP address), and node name. When you list a route, its site, description, inputs,
  and price are visible to other nodes. When another node calls your route, your node runs it and sends back the
  answer. When your node calls another node's route, that node sees the call and its inputs. Other nodes are run by
  independent people; we don't control what they keep.
- **Public blockchains.** Registering your node, listing routes, and paying or being paid for calls are recorded on
  chain with your wallet address. Blockchain records are public and permanent; we can't change or delete them.

Routes are built to carry no credentials: inputs marked secret are filled from your vault on your machine and are not
shared. Check what you list before you list it.

## Your choices

You can run the node without joining the network, turn off learning, keep routes unlisted, delist a route, or stop
the node. Delisting removes a route from future searches but not from copies other nodes already hold or from the
chain.

## Children

The Software is not meant for anyone under 18.

## Changes

A new version of this policy is shown with the terms the node asks you to accept.

## Contact

hello@unbrowse.ai. Data protection requests about anything Unbrowse itself holds go to the same address.
