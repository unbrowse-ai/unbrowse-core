# The route x-ray

Reads the routes a node keeps against the engine's source as it is now. It says what each route leaves unstrung, which
functions of the engine decide it, and how the rebuild's tree says the same hole. It asks no site.

Run it straight after a learn, from the checkout you are fixing:

```sh
UB_DIR=<scratch node folder> scripts/xray/xray.sh --text        # the node's routes and its log, as text
scripts/xray/xray.sh <route.json | folder>...                   # pages in ~/.unbrowse-xray (open index.html)
scripts/xray/xray.sh build                                      # builds route_tree once (see below)
scripts/xray/xray.sh walks [corpus]                             # kept walks, as the rebuild's learner reads them
```

The header of `xray.sh` lists what can be set (`XRAY_RUNNING`, `XRAY_REBUILD`, `XRAY_LOG`, `XRAY_OUT`, ...).

**Its pages name sites, so they never go into a repository.** `route-xray.py` refuses to write into one. No value of
a route is written anywhere: a value is described by its shape. The words a page was asked are written `‹word›`, and a
value shaped like a key or an id is written `‹token›`.

## What it reads

1. **The route as the node kept it** (`<node>/routes/*.json`). Every value a step sends is a *hole*. Its *string* is
   where the value comes from: the caller, the session, an earlier answer, the clock, or nothing (sent as walked).
   Unstrung holes, bad strings and open seams are its findings, at three levels: break, risk and note.
   `route-xray.py` holds the catalogue of findings.
2. **The engine's source as it stands** (`engine-map.py`). It reads a checkout (uncommitted edits included) and the
   rebuild branch by ref. For each kind a hole can have (`Class::`, `Held`, and the rebuild's `Kind::` and `Expr::`),
   it lists the functions that write it and that branch on it, with file, line and callers.

   `xray_why.py` names, for each finding, the kinds and functions that decide it. It names them only: where they are is
   read from the source on each run, and a name the source no longer has is shown as gone. So under each finding the
   x-ray lists:
   - who *wrote it this way*;
   - who *would have strung it*;
   - which pass *decides this seam*;
   - how the rebuild's tree says the same hole.
3. **The node's own log of the learn** (`xray_log.py`, from a node started with `SIGN_DEBUG=1`). It shows each call the
   walk made, every candidate scored and why each was held back, the pick and its reasons, and each value's kind at
   each build. After the pick it shows every line the node logged (`[trial]`, `[hears]`, `[verify]`, `[links]`,
   `[goal]`), and why the learn began where a called route's answer was set aside. A wrong pick shows here and nowhere
   among the route's holes.

The rebuild's own reading comes from `route_tree`, an example of the rebuild's learner crate. With `body` it says a
kept route as the tree and shows what `Route::refused` refuses. With `walks` it shows what `lab::compile::learn` writes
from two kept walks, or why it writes none. `xray.sh build` builds it from a checkout that has
`unbrowse-node/crates/learn/examples/route_tree.rs` (`XRAY_TREE_SRC`). Without it, the holes are not shown as trees,
and everything else is.

## How it is used

One site at a time:

1. Drive the site: only the ask typed, three words and then a word nobody searches for.
2. Run the x-ray, and read the functions it lists before naming a cause.
3. Fix one of them as a property of the walk, with a test named for it. Never fix the route.
4. Learn the site afresh: the new x-ray must not show the finding. Then try a second site.

Where the x-ray does not explain a failure, extend it until it does: a finding in the catalogue, the functions that
decide it in `WHY`, and the log lines that raise it in `xray_log.findings`. Never add a finding to hide one.

## The wiring view: how each route is wired, live

`wiring.py` draws every route of a home at once: each hole of each request sits on a bottom sheet, and a string runs
from it up to the layer its value comes from (the caller, earlier answers, the session, page storage, the clock, the
sending script, the page, a person). A dotted arc under the sheet joins two holes of one request where one reads the
other (`sent`). Everything is read from the files, never typed: a route's `body` (its ways, each an `Expr` and a rung)
where it has one, else its `graph` (each class mapped to a layer), and `made.jsonl` for the last call's verdict, rung
and whether a browser ran.

```sh
scripts/xray/wiring.py serve --home ~/.unbrowse --matrix          # prints http://127.0.0.1:7317/ ; redraws as files change
scripts/xray/wiring.py serve --home <scratch node folder>          # watch one learn wire itself
scripts/xray/wiring.py render --matrix --runs 3 --out /tmp/wiring.html   # a snapshot (never into a repository)
```

`--matrix` reads every `$TMPDIR/unbrowse-test-matrix-<row>-<pid>-<n>/` home, one group per run (pid), newest first, with
each row's ceiling from `unbrowse-node/app/src/primitives/matrix.json` (this checkout's, then other worktrees'). A home
may be a node folder or its `routes/` folder (`UNBROWSE_ROUTES`). Standard library only, no build step, no network.

- **Views.** All routes (one segment each, wrapped to the window); one route large, step by step in fill order; side by
  side, either a route's graph against its body, or two groups (a classifier run against a by-example run) matched by
  matrix row or by site and goal, with the holes that differ ringed.
- **Live.** The page polls `/version` (mtimes of every route file and `made.jsonl`) and refetches `/state` when it
  moves. A hole whose way or rung changed is lit for a few seconds.
- **Flags**, each a rule, counted at the top: *open* (no way); *fixed, but it moves* (fixed text whose sightings moved
  between walks, or that the route's own graph strings to a source); *above its ceiling*; *a browser ran*; *rung
  under-reported* (the last call's rung is below the highest, over the holes, of each hole's cheapest way); *unknown
  op* (an op not in `expr.rs`, drawn in its own colour, never dropped). The known ops are this file's list plus whatever
  the checkout's `crates/route/src/expr.rs` declares.
- **The browser's own headers are folded** into a chip per step: a fixed-text hole whose `tests` sightings all say
  `browser`, else a fixed-text header from the Fetch standard's browser-set list (stated in the legend).
- **No secret is shown.** Cookie and stored values by name, a secret slot by name, fixed text over 40 characters or
  shaped like a token by its shape. A program's source is not in `/state`: the live page fetches it from 127.0.0.1 when
  you open it, and `render` writes it only with `--source`.

What it cannot show: why a call was or was not picked as the answer. That is decided before any route exists and lives
in the node's log, not in a route file. The page keeps a labelled panel, *the pick*, for it: give `--log <node.log>`
(a node started with `SIGN_DEBUG=1`) and each learn's candidates, pick and reasons show there, read by `xray_log.py`.
No route field marks a person yet, so that layer stays empty.

## Its tests

```sh
python3 -I -m unittest discover -s scripts/xray -p 'test_*.py' -v
```

They use a made-up route and log on `shop.example` (`test_wiring.py` builds its own small routes the same way). They check that a route is read by shape and no value is written
out, that the log says why a learn began, and that no page is written into a repository. They also check that every
function of the running engine `WHY` names is in the source. If you rename a function the x-ray points at, that test
fails until `WHY` follows.
