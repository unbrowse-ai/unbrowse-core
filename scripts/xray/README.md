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

## Its tests

```sh
python3 -I -m unittest discover -s scripts/xray -p 'test_*.py' -v
```

They use a made-up route and log on `shop.example`. They check that a route is read by shape and no value is written
out, that the log says why a learn began, and that no page is written into a repository. They also check that every
function of the running engine `WHY` names is in the source. If you rename a function the x-ray points at, that test
fails until `WHY` follows.
