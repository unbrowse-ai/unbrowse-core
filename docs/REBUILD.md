# The engine rebuild

Written 13 November 2026, on `feat/engine-rebuild-2026-11-13`. It rebuilds the path from a walk to a call
(learn, route, call) around the design the last two days arrived at, as one new core beside the old one, and retires
the old one when the new one is measured to be at least as good.

It adds no design of its own where one is already chosen. The design is in `unbrowse-ai/unbrowse-graph`
(`decide.site-harness`, `decide.coverage-kpi`, `learn.record`, `learn.lab`, `learn.derivation`, `learn.rung`,
`learn.reference`, `learn.isolate`, `learn.proposer`, `learn.lifetime`, `learn.matrix`, on its
`proposal/site-harness-2026-11-12` branch) and in the canvas note `plan-a-harness-that-generates-harnesses.md`,
steps 10 and 11. This page says how the engine is rebuilt to be that design, in what order, and how each part is
proved. Read the nodes for the rules; they are not restated here.

## 1. Why rebuild, and not keep adding

Measured on the base (`c89ba7cd`, the tip of `feat/doors-sharing-2026-11-08` when this branch was cut):

| Fact | Number |
|---|---|
| `app/src/learn.rs` | 9,138 lines, with 2,034 more in `app/src/learn/` |
| `crates/learn/src` | about 31,000 lines; `client.rs` 3,642, `graph.rs` 2,933, `sandbox.rs` 2,714, `replay.rs` 2,228 |
| Commits on the line since 8 November | about 290, most of them one property found on one site |
| Ways a request value can be made (`graph::Class`) | 12 variants, plus `Held`, `Written`, `Piece`, `page_signed`, and `Wrap` on PR 550 |

The design changed under that code. On 8 November a route was one walk, classified field by field. By 13 November
it is two walks measured against each other, a proposer for what they leave open, the site as judge, and a ladder
of makers per value. Each of those arrived as a pass run after the one-walk classifier: `experiment.rs`, `trial.rs`,
`links.rs`, and PR 554's `measured`. The classifier still writes the first draft, so its ties are made and then
undone (Pinterest: eight steps cut to one; Marriott: a chain where one plain call answers).

The note's revised step 10 says why the form itself has to change: a fixed list of classes cannot say what a site
does when a value is picked from a list, changed on the way, or worked out from two sources, and every case outside
the list needs a new rule. `Class` is that list. The rebuild replaces it with expressions, makes learning by example
the first pass and not the fourth, and gives the caller one evaluator.

## 2. Corrections to the write-up this plan came from

The redesign I gave Lewis on 13 November was written from the local checkout, which was 148 commits behind the
remote branch, and before I had read the design graph or the canvas plan. Three of its points do not stand.

| It said | What is true | In this plan |
|---|---|---|
| Stop counting `browser: false`; count a warm tab as a pooled resource | `decide.coverage-kpi` (Lewis, 12 November) judges the learner by calls answered right with no browser process | The number stands. A page kept open is rung 4 of `learn.rung`, below the line, and `made.jsonl` already says each call's rung |
| Freeze the page-boot sandbox | It is rung 3 of the chosen ladder | Nothing is removed. The rebuild does no new rung-3 work; see section 10 |
| Calls served by peers that hold a credential and an address the site accepts | No node says a peer may run a call for another, and it is what Unbrowse sells | Not built. Section 10 |

Most of the rest was already decided or under way: expressions per hole, learning by example, a recording read
offline, the function cut by its call stack, the pointer. This plan builds those, and adds four things the note
and the nodes do not have: one route body that is the and-or graph, a recorded oracle for the learner's own asks,
shrinking a request by leaving parts out, and the order of a rebuild.

## 3. What stands

- The pipeline's nouns: mint, walk, trace, route, call. The engine linked as a library. The Chrome-shaped transport.
- The readers of `AGENTS.md` ("One question, one reader"). The new code asks them and adds no second copy.
- `Recording`, `Blobs`, `Rung` and the primitive matrix from PR 550, merged into this branch (`954b7c14`).
- `slice.rs`, `generated.rs` and the bare sandbox (`sandbox::run_program`): they become how a function fills a hole.
- Doors, challenges, the jar, egress, the ledger of writes, paging, uploads, sharing, the network and the money.
- Every rule of `CLAUDE.md`: no site names in the engine, generation at learn time only, the site as judge.

## 4. The shape

Three parts, each with one job and one test of its own.

```
walks (recordings)                       the body                        a call
┌───────────────┐   learn by example   ┌──────────────┐   fill holes   ┌──────────────┐
│ every sighting│ ───────────────────▶ │ steps, holes,│ ─────────────▶ │ requests over│
│ of each call  │   crates/learn/lab   │ ways, tests  │  crates/route  │ the transport│
└───────────────┘                      └──────────────┘                └──────────────┘
        ▲                                     ▲                               │
        └── the Site oracle: live, or         └── from_graph: every route     └── rung per hole,
            answered from the recording           the node holds today            lifetimes, no repair
```

| Part | Where | Depends on | Replaces |
|---|---|---|---|
| The body and its evaluator | `unbrowse-node/crates/route` (new crate `unbrowse-route`) | `serde`, `url`, hashes. No browser, no TLS, no model | `graph::Class` and the per-class branches of `replay.rs` |
| The learner by example | `unbrowse-node/crates/learn/src/lab/` | `Trace`, `Recording`, the readers, `Fetch` | `graph::build`'s classifier, `learn.rs`'s pick and keep, `links.rs`, `trial.rs` |
| The caller | `unbrowse-node/crates/learn/src/fill.rs` | the evaluator, `Fetch`, `Rung` | `replay::run`'s field loop, the heal paths of `client.rs` |

The body is a crate of its own so that it builds and tests in seconds on a loaded machine, and so that what a
shared route may hold is decided in one small place.

## 5. The body

A route body is data, never code (`R2.7`), and a graph (`R2.9`). The graph is and-or, as step 10 names it: a
**hole** is a place in a request; a **way** is one expression that fills it, needing all its sources; a hole may
have several ways and any one will do. The caller takes the cheapest way that is ready (`learn.rung`).

| Thing | Holds |
|---|---|
| Route | version, site, slots, steps, the answer, its tests, its plan |
| Slot | a name, a kind, the walked value as an example, the choices the page offers, optional or not, secret or not |
| Step | method, address and body as templates of holes, the statuses expected, read or write, a lifetime (`learn.lifetime`) |
| Hole | where it sits, and its ways in rung order |
| Way | a rung and an expression |
| Answer | which step, and which fields are the result, as expressions over the reply |
| Test | a sighting as shapes: these sources gave a value of this shape. No value of a session travels |
| Plan | the page, the goal, what was done on the page, which slot each asked value fills: enough to learn the route again |

Expressions are a closed list. Sources: a fixed text, a slot, a cookie by name, a stored value by key, a place in
an earlier step's reply, the clock, randomness of a shape, a fact about a file. Operations: join, slice, change
case, encode and decode (percent, plus, base64, hex, JSON), hash and keyed hash, pick the item of a list that fits,
format a number or a time. Functions: a pointer to a function of the site's own script (`learn.reference`), and a
generated program, which is the route's private data and is never shared. An operation the evaluator does not know
refuses the whole body.

Every way a value is made today is one of these, so every route the node holds keeps running:

| Today | In the body |
|---|---|
| `Constant` | a fixed text |
| `Input` | a slot |
| `Held` with `Written` (the word inside a longer value) | a join of fixed pieces around the slot, encoded as written |
| `Piece` | a slice of a slot |
| `Derived` | a place in an earlier reply |
| `Minted` | a cookie, or a stored value |
| `Fresh` | a join of fixed text and the clock or randomness |
| `Recipe` | a hash over a join |
| `Generated` | a generated program (rung 2) |
| `Script`, `Computed`, `page_signed` | a way at rung 3 for the step, then rungs 4 and 5 |
| `File` | a fact about a file |
| `Unconfirmed` | a fixed text, and the hole marked open |
| `Wrap` (PR 550) | an encoding around JSON that holds the slot |

`from_graph` makes the body from a `Graph`. It is the bridge for the whole rebuild: the caller can be replaced
before the learner is, and proved by sending the same bytes the old replay sends.

## 6. The learner

`compile(recording) -> body`, deterministic, so anyone can compile a recording again and check the result (`R2.11`).

1. **Sightings.** Every sighting of one operation, across all the walks of a learn and the learner's own asks, is
   lined up (same site, method, path shape and, at a shared address, the same operation). Each is labelled with
   what differed when it was made: the asked value, the time, the session, a control. The axis is recorded by
   whatever made the sighting and never assumed; two walks of one learn differ in the word and the time, not the
   session (the mistake step 2 made and reverted).
2. **Holes.** Each request is flattened into holes by the readers the engine already has. The reply is flattened
   the same way.
3. **Expressions by example.** For each hole, candidate expressions are enumerated over the sources and kept only
   if they rebuild the value on every sighting. The parts that do not move are sources too. A hole whose length
   says it is a hash is searched over the call's own values, the cookies' pieces, the clock and fixed keys. What
   survives is the hole's ways. A hole with none is open and says on which axes it was seen.
4. **The answer.** The call both walks make whose reply changes with the value and says it back; the page counts.
   The same comparison over the reply says which fields are the result.
5. **The proposer** (`learn.proposer`) is shown only what is still open, in the same form: an expression for a
   hole, a name for a slot, which call a person came for. A proposal is checked offline against every sighting
   before any site is asked. A node with no proposer keeps what enumeration found.
6. **Shrinking.** A read is tried with one part left out at a time: a header, a cookie, a step. A part stays out
   while the site still answers each word as itself. What is left is the least request the site accepts. A write
   is never tried (the note's rule for writes stands).
7. **The site's test.** A second value answers as itself, a nonsense value finds nothing where the site has a
   nothing, the first value answers as the walk did, and no write is sent twice.
8. **The route's own tests** are made from the sightings and kept with the body (`learn.derivation`).

**The Site oracle.** Every ask the learner makes of a site goes through one trait with two answers: `Live` (the
transport, inside the budget of `budget.rs` and the door's rest) and `Recorded` (the asks a learn made, kept beside
its walks). Offline, an ask the recording does not hold is named as a miss and never guessed. That makes the whole
learner run over the corpus in seconds, trials included, where `corpus.rs` today covers the reading of a walk only,
and it is what makes `compile` deterministic.

## 7. The caller

- Holes are filled in dependency order, backwards from the answer. Where a hole has several ways, the cheapest
  that is ready is taken; a refusal drops that hole one rung for that call (`learn.rung`).
- Every hole reports its rung. A call's rung is its highest, written to `made.jsonl` as today.
- A step's reply is kept for its lifetime, keyed by the step and the values it was sent; a step that writes is
  never skipped (`learn.lifetime`).
- Nothing in the call path decides anything. No model, no rule about which call is the answer.
- There is no repairing (`route.replace`). A route that stops passing is not edited: the caller falls to the next
  entry (`R3.19`), and the node learns the plan again as a new route. The heal paths leave the call path.
- Rung 4, a page kept open, is built once as a pool: one page a site, a cap on how many, a time to live, the
  step's request made by the page's own `fetch` or by going to the address. Today's two pieces in `mint.rs`
  (`70dbcee5`, `4a6acd50`) become that.

## 8. The work, in order

Each phase ends on a gate that is a test in this repository, named for the property. Live sites are driven one at
a time, by hand, and their answers read (`AGENTS.md`); no phase waits on a bank run.

| Phase | What is built | The gate |
|---|---|---|
| 0. Base | The branch, PR 550 merged, the base's tests run | The learn crate's tests pass on the merged base |
| 1. The body | `unbrowse-route`: the types, their file form, the evaluator, the fill order, `from_graph` | Every `Class` has an expression. A body read back is the body written. An unknown operation refuses the body. For each replay fixture, the request the new filler builds is the request `replay` builds, byte for byte |
| 2. Sightings and holes | `lab/sighting.rs`, `lab/holes.rs`, read over kept walks | Over the corpus, each kept call has a table of its holes and the axes each moved on. A value the same on two walks of different words is fixed, whatever it is tied to on one |
| 3. Expressions by example | `lab/synth.rs`, the hash search, the reply's fields | Offline, the four cases the note tested by hand come out as it found them (a hotel search of 57 holes; a picture search of 22; a list call of 7; a signed call of 28 with its hash). Every hole has a way or is listed open |
| 4. The oracle and the compiler | `lab/site.rs`, `compile.rs`, `shrink.rs`, `verify.rs` | A recording compiled twice gives the same bytes. No ask of a site is made outside the oracle (a source test, as `one_reader.rs`). A missing ask is named |
| 5. The caller | `fill.rs` over `Fetch`, rungs, lifetimes; a route file of version 2 in `unbrowse-files` | The matrix's rows answer at or below their ceilings through the new caller, the two signed rows included. A step that writes is sent once |
| 6. Functions | The function cut at the call stack, replayed with the clock and randomness answering from the recording (`learn.lab`); the pointer | Step 11's exit: a second node with no walk of the page answers a second value with no browser. A pointer to a script the page does not load is refused |
| 7. Rung 4 | The pool of open pages | A second call to a page-made step opens no new page. A page past its time is closed |
| 8. Replace | The plan kept on the route; a failed route learned again as a new one | A route that stops passing is not edited, and the next call is answered by the route learned in its place |
| 9. The switch | The new learner and caller are the default; the old paths are deleted | Corpus, matrix and each bank site driven by hand are no worse than the base on the same day, by `decide.coverage-kpi`'s count |

Phases 1 and 2 share nothing and can run side by side. Phase 3 needs both. Phase 5 needs only phase 1, because
`from_graph` feeds it. Phases 6 and 7 touch the browser and are proved live.

**What is deleted at phase 9**, and not before: the classifier in `graph::build`, the scoring in `rule_pick`,
`links.rs`, `trial.rs`'s chain surgery, the field branches of `replay.rs`, the heal paths. Their tests move with
the property they hold: a test named for a property is kept and pointed at the new code.

## 9. Working on this branch

- **The line this branched from is live.** Other sessions push to `feat/doors-sharing-2026-11-08` and to PR 554
  every few minutes, in `learn.rs`, `links.rs` and `trial.rs`. The rebuild adds files and touches existing ones
  only at named seams (`lib.rs`, `client.rs` where the caller is chosen, `store.rs` for the route file). The line
  is merged in at the end of each phase. A property it finds is a test the new learner must pass too.
- **One build folder**, `CARGO_INCREMENTAL=0`, suites under `agentgrid heavy`. The new crate is tested by itself
  (`cargo test -p unbrowse-route`), which needs none of the node.
- **The corpus is outside the repository** (`~/.unbrowse-corpus`, 126 kept walks of 61 sites): a capture holds the
  session that walked. Tests that read it pass with nothing to read when it is not named, as `corpus.rs` does.
- **Fixtures come from captures**, cut down to the property, with the site's name only in the fixture.

## 10. For Lewis

Not blocking; the work goes on with the default named.

1. **Two sessions are building step 10 in two places.** PR 554 builds it into `links.rs` and `trial.rs`; this
   branch builds it as the learner's first pass. Default: PR 554 goes on and lands on its line; what it measures
   becomes gates here; its code is among what phase 9 deletes.
2. **Rung 3.** `decide.coverage-kpi` counts a call the page-boot sandbox answered, and not one a kept page
   answered. Etsy's shell reaches 4 of its 271 calls in the sandbox, and Trip's sandbox calls took 9 to 32 seconds.
   Default: no new rung-3 work here; rungs 1 and 2 first, since they are what moves the count for least work.
3. **Calls served by peers.** Ten of the bank's failures are this machine's address being refused. A peer whose
   address the site accepts could make the call and hand back the answer. It needs a node in the graph first, and
   it lends an owner's address to strangers. Not built, not designed further here.

4. **The first ask.** The learner by example writes nothing from one walk. Default, and what the switch does
   today: the first ask is answered by one walk's reading, as now, and the route written by example takes over
   where a second walk of the page is in hand.
5. **A door that refuses the second walk.** Then there is one sighting and no route by example. Default: the
   classifier's route stands for that site until a recording keeps the learner's own asks as sightings (phase 4).
6. **Two readers of "the same call on another walk".** `lab::sighting::same_operation` tells two calls apart by a
   value that reads as a name; PR 554's `graph::align` pairs each call with its best match on the other walk, and
   has a test the name rule fails (`a_value_the_second_walk_sent_otherwise_is_never_a_constant`). Default: the lab
   takes PR 554's reader once that line is merged here, with that test as its gate, so there is one.

## 11. What would prove this wrong

- `from_graph` cannot say what a kept route does without a case per site. Then the body is missing an operation,
  and it is added as an operation or the plan is wrong about a closed list.
- Enumeration over two walks leaves most holes open on the corpus. Then the proposer carries the learner, not the
  examples, and phase 3 is a smaller gain than PR 554 already has.
- The new caller is slower than `replay` on a plain route. A warm call has no room for it.
- The line this branched from moves faster than the rebuild can follow. Then the rebuild lands in pieces behind
  the old learner (the body and the caller first) and the learner last.

## 12. Progress

| Date | Phase | State |
|---|---|---|
| 13 November | 0 | Done. Branch cut from `c89ba7cd`; PR 550's branch merged (`954b7c14`). The learn crate's tests pass on the merged base: 513, with 6 ignored. One test of the base fails and is left as found: `one_reader`'s `a_chrome_shaped_transport_is_built_in_known_places` (`app/src/learn/trial.rs:112`) |
| 13 November | 1 | Done (`02e79979`, `34b929df`). `unbrowse-route` holds the body, the expressions and the filler: 19 tests, and it builds and tests by itself in under ten seconds. `crates/learn/src/body.rs` says a graph as a body, and every replay in the learn crate's tests fills that body beside itself and must build the same request. Over the 275 routes this machine's node holds (`UNBROWSE_ROUTES`), 1,162 requests and 202 refusals were compared and none differ. Those routes were replayed against a transport that answers nothing, so a read of a reply is held by the crate's own nine fixtures only, and no multipart body was compared at all |
| 13 November | 2, 3 | First part done (`e2bea678`): `lab/sighting.rs` and `lab/synth.rs`, 15 tests. Over the corpus of 11 November, 45 sites' kept calls were read (5 from one walk: the second never made the call). Of 1,598 places: 924 fixed, 501 the session's, 68 the caller's, 58 a header the browser wrote, 22 read from a reply on both walks, 2 the clock, 23 open. 25 fixed places are ones a single walk ties to a reply. Of the note's four hand-tested calls, three were kept in this corpus and read close to what the note found, counted over more places (cookies and the browser's headers are places here). The hotel search: 3 the caller's and 3 open, all tracing headers, where the note counted 2 and 5. The picture search: 3 the caller's, 1 the clock, 2 read, 1 open (a tracing header), where the note counted 4, 1, none and 3. The signed call: 1 the caller's, 1 the clock, 1 open (`sign`), as the note found. The list call was not the call kept. Not built yet: the search for a digest's parts, which call is the answer, the reply's fields |
| 13 November | 4 | Begun (`6069be86`, `5385a561`): `lab/compile.rs`, `lab/site.rs`, `lab/call.rs`, `lab/kept.rs`, the `lab_probe` example; 21 lab tests. A body is written from the walks and called against a walk answering as the site answered it. Over the corpus, of the 45 sites with a kept call, the body reaches both walks' answers on 38, the one walk that made the call on 5 more, and one walk of two on 2 (the other walk's call carries hint headers the first walk's browser never sent). 53 steps in all: 40 of the 45 bodies are one plain step. Both walks were what each body was learned from, so this is the learner checking its own work. The live site refuses a step that may write and an ask past its number, each with a test. Not built: shrinking, the site's four tests, a recording that keeps the learner's own asks, a compile that is the same bytes twice |
| 13 November | live | One site, by hand: mastodon.social's body (one GET, one slot) called for a word neither walk asked answered 200 in 1.2 s with 23 KB naming that word's communities; a nonsense word, 200 with every list empty. Plain HTTP, no session, two asks |
| 13 November | 3 | The search for a digest's parts. A place that moves on every sighting, that nothing else makes, in the address or a header, is put to the engine's own search (`signing::fit_by_search`), and what it finds is said with `body::recipe_expr` and kept only if the body's evaluator, given each sighting's own request less that place, makes the very digest that sighting sent. A clock hashed into a digest is read from the request it sent, and the digest is never compared loosely. Over the corpus the one open signature (`query sign`, lazada.sg) is now an MD5 over the first `_` piece of the `_m_h5_tk` cookie, `t`, `appKey` and `data`, joined by `&`: of 1,598 places, 22 are open and 1 is a digest; nothing else moved. 38 of 45 bodies still reach both walks' answers (a recording now leaves loose a value made over a clock or a cookie, as it leaves those loose). The search does not say how many candidates it tried, so that was not measured; and no live site checked the digest |
| 13 November | 4 | Whether a step writes is asked of the ledger's one rule. `ledger::Call` is what the rule reads of a step (method, address, status, whether it is another node's, whether the page sent it on load, whether it set a cookie, and the route's own text in its body and address); `ledger::writes` reads a graph's step through it, and `lab/compile.rs` gives one for the step it writes, so the rule has one copy. Over the corpus, 9 kept calls are POSTs; the rule now says 5 of them only ask (booking.com, dailymotion.com, hilton.com, ieee.org, marriott.com: a `search` or GraphQL address, or a GraphQL query document the route holds) and leaves 4 as writes (canva.com, carousell.sg, trip.com, vanguard.com: their addresses end `details`, `certified-search`, `FlightListSearchSSE` and `v2`, and their bodies hold no query document). The lab does not yet read whether the page sent a call by itself as it loaded, so the rule's exception for such a call is never taken for a lab step. No live site was asked |
| 13 November | 3 | Which call is the answer, from the two walks (`lab/answer.rs`): the call both walks make, of the same operation at the same place, whose reply changed with the value and says its own walk's value back on the most lines, the main frame's page among the candidates; a data call that says it at least half as often is taken before the page, and one that reads before one that posts. The properties are the node's experiment's (`told`, `says_back`, `speaks_against`, `answer_of_two`), over `Exchange::own_json` and `page::read`; 8 tests. Over the corpus, of 60 sites walked twice: of the 45 with a kept call, the lab's pick and the kept call agree on 30 and differ on 9, and on 6 the walks settle nothing (3 kept pages answered the same for both values, 2 kept calls the second walk never made, 1 page that says the value on no line); on the 15 with none kept, the walks settle nothing too. Read the other way (the second walk's pick), it is the same call on 37. Where they differ: on 7 the walks' own evidence favours the lab's pick (booking.com, carousell.sg, hilton.com and trip.com: the second walk never made the kept call or its reply says too little; lazada.sg: the kept call says the value on no line, the lab's is the site's own JSON results; target.com: the kept call answered the same for both; pexels.com: both heard, and the page says the value on 73 lines to the kept data call's 22, under half). On 2 it favours the lab's pick only by the rule's letter (bestbuy.com, mi.com): the kept page answered the same for both values, and the pick is a redirect map or a site menu whose lines that say the value are all in the other walk's reply too. It judges nothing and no live site was asked |
| 13 November | live | A second site, by hand, after the write rule: marriott.com's body, learned from walks for two other cities, is one POST with one slot, which the ledger's rule says only asks. Called for a third city it answered 200 in 1.8 s with that city's six hotels by name. Plain HTTP, no session, no page; two asks (the first was sent again to keep the whole reply). The canvas note records this call as a two-step chain through the node's browser, 14 to 59 s, before two walks were measured |
| 13 November | 3 | The pick reads only lines that are a reply's own: of the lines that say the value, those the other walk's reply to the same call does not hold (`own_lines_back`); `speaks_against` reads them too. A menu or a redirect map that changed between the walks for another reason, and lists the asked word among its entries, no longer wins (a test of that property). Over the corpus, of the 45 sites with a kept call: before, 30 agree, 9 differ and 6 settle nothing; after, 30 agree, 7 differ and 8 settle nothing. The two that were wrong by the rule's letter, bestbuy.com and mi.com, now pick nothing: no call of theirs says the value on two lines of its own, and the kept call of each is a page that answered the same for both values. No other pick moved. Read the other way, the pick is the same call on 35 sites (37 before: those two). The node's experiment in `app/` is unchanged |
| 13 November | 4 | The learner picks its own answer and writes the route: `compile::learn`, from the walks of a learn to a body with no `learned.json`: the answer `lab::answer` settles, then the route `compile::route` writes; a route whose answer is the page says so. Where the walks settle nothing it writes nothing and says why (`Unsettled`: one walk, asked alike, no reply that changed, or none that says the value on two lines of its own), and guesses nothing. Written again from the same walks a body is the same bytes, as a test, and over the corpus for every site (asserted): no map was iterated on the way. Over the corpus, of 60 sites walked twice the learner wrote a route for 37, and 30 of those answer with the call a learner kept. 35 reach both walks' answers; 2 reach one walk of two (amazon.co.jp and amazon.com: the second walk's page request carries network hints the first walk's browser never sent, as before). 23 have no route: on 18 no reply changed with the value, on 5 replies changed and none says the value on two lines of its own. 38 steps in all. Of the 37 answers, 5 are POSTs and the rule lets 3 through. Both walks are what each body was learned from, so this is the learner checking its own work; the 38 of 45 from the kept calls is not the same count and is not compared |
| 13 November | 4 | A learned body as a graph the node's caller runs: `body::to_graph`. Each hole's way is said as the class of a graph's field that means the same (a fixed text or an unconfirmed one, an input, a jar's cookie, a read with its wrap, a piece, a fresh reading of the clock, a recipe, a program, a fact about a file, and a word held in a longer value, encoded or not, as `Held`); the step's template and address as `graph::build` writes them. It is held to the graph's own reading of itself: the body `step_of` says of each graph step must be the body's step, way for way, but where a way fills by what it comes to (a held word, checked by putting a mark in its place; a reading of the clock). Where a graph cannot say the body it refuses, naming the step, the place and why: a way no class means, a word a graph would also put where the body keeps the walk's text, a read a graph falls back from where the body stops, a page asked one way and a graph asking it the other, a step the ledger's rule reads otherwise, scripts' calls from two pages, an answer that is not the last step. A graph says a script's call by the shape of its reply, so the body now keeps each step's reply shape (`Step::shape`; the answer's own `shape` is gone), read by `graph::answer_shape` and `graph::reads_page`, made `pub(crate)`; nothing else of `graph.rs` changed. Over the corpus, of the 37 bodies the learner writes, 29 are said as a graph and 8 refused, all for one reason: the page is answered by the state it embeds, which a graph asks for as a script's call (`script_shape`) where the body asks for it as a page (airbnb.com, booking.com, carousell.sg, hilton.com, pexels.com, pinterest.com, target.com, trip.com). Gate A: on every walk, every accepted body, said back as a body, fills step for step as itself; no step differs, and the filler and `replay` never differ. Gate B: replayed by `replay::replay` over a transport that answers from the walk's recording, 58 walks; on 54 replay comes to the same answer as the learner's caller (52 both reach it, 2 neither: amazon's hint headers). On 4 only the learner's caller reaches it, and replay's own judges of an answer are right to refuse: on amazon.com, google.co.jp and pypi.org the walk made the same request twice and the recording answers with the first, empty or a page that runs code and says nothing, where the walk's own sighting is the one with the answer; on sogou.com the second walk's page state has another shape than the first's. Tests: 20 in `unbrowse-route`, 560 in the learn crate's lib (6 ignored). Nothing runs in `app/` |
| 13 November | 4 | The lab's caller asks the judges the node's caller asks of a target, in `replay_ledgered`'s order: a status the walk did not see unless the site said it found nothing (`answer::found_nothing_for`), a reply that is no answer (`answer::not_an_answer_for`), a reply not in the step's recorded shape (`replay::answers_like`, made `pub(crate)`). The two judges read a step through a small view, `answer::Judged` (the status the walk saw, whether the step writes, whether it sends a secret): a graph's step gives one, as does the lab's, and `found_nothing` and `replayed_not_an_answer` are unchanged for every caller. Over the corpus, the routes the learner writes, called against each walk's recording: before, 35 of 37 reach both walks' answers and 2 one walk of two; after, 31 reach both, 5 one walk of two (amazon.co.jp, google.co.jp, hilton.com, pypi.org, sogou.com) and 1 none (amazon.com). The four new misses are replies the judges refuse: the walk made the same request twice and the recording answers with the first copy (empty on amazon.com and google.co.jp; a page that runs code and says nothing on pypi.org and hilton.com), and sogou.com's second walk's page state has another shape than the first's. Run by `replay` over the recording, the 29 accepted bodies now reach the same answers as the lab's caller on all 58 walks (54 before) |
| 13 November | 4 | What a second walk was asked, under the first walk's names (`lab::sighting::asked_again`): a name the second address asks by itself (`trace::asked_pairs`) takes the value it asks there; a value that is a piece of the first address's path (`slots::piece_holds`: as it is, written the way a form writes it, or inside the marks a site puts around it, `/search/chicken-`) takes the piece at the same place in the second, read the same way; anything else was asked the same. 4 tests. Nothing in the lab calls it yet; the node's switch does |
| 13 November | 4 | The node learns by example behind a switch, off by default (`UNBROWSE_LEARN_BY_EXAMPLE`, read once by `learns_by_example`; `route_of` passes it down to `route_of_by` as a bool). With it on, where `route_of` holds another walk of the page that made the target call, the same two walks `build` is given are read by `lab::compile::graph_by_example`: each walk's door set aside as `build` sets it aside (`graph::without_its_door`, made `pub(crate)`), the first asked what its inputs say (never a secret), the second what its own page's address asks under those names (`asked_again`, from its first main-frame document against `root`); the call is the node's choice, compiled where it sits (`compile::route`), said as a graph (`body::to_graph`). A graph so written takes the place of `build`'s; else `build`'s stands and one `[route]` line says why; when used, one line says both sizes (`learned by example: 1 step, 1 input (the classifier's reading of the same walks: 2 steps, 1 input)`). Carried: `sets_cookie`, read off the walk's own call as `build` reads it, since `build`'s step numbers count its own cut of the walk and cannot be matched by number; nothing after `build` in `route_of` reads a step's number against the walk. Not carried, and why: `on_load` is set after; `response_shape` and `reads_page` are `to_graph`'s, by the same readers `build` uses; `needs_browser`, `page_signed` and `page_producers` stay false, since a body says how each value is made, and an open value is sent as walked as an unconfirmed one is; the graph-level page, scripts, door and page origin are set after by `route_of` itself. The diff in `app/src/learn.rs` is `route_of` and two tests: by example, a value two walks send the same that one walk ties to an advert's reply is the call's own text and the route one plain step (the classifier's reading has two steps), and with the switch off the route is the one every caller gets; a call the lab cannot say as a graph (a body leaf read from an earlier reply) keeps the classifier's route, the same as with the switch off |
| 13 November | 4 | Built and tested, offline. `cargo build -p unbrowse-node-app --bin unbrowse-node` under `agentgrid heavy`: built, `unbrowse-node/target/debug/unbrowse-node` at 21:10:49. The app's learn tests (`-- learn:: --skip corpus:: --skip the_graph_of_a_site`): 158 pass, 4 ignored, the two above among them. `cargo clippy -p unbrowse-node-app --all-targets -- -D warnings`: clean; and for `unbrowse-route` and `unbrowse-learn`. 20 in `unbrowse-route`, 565 in the learn crate's lib (6 ignored). No live site and no node was run: one site by hand on a scratch node is next |
| 13 November | live | The node itself, the switch on, one site by hand on a scratch node (`SECOND_WALK=1 LEARN_BY_EXAMPLE=1`): a support search, typed as the goal and the page only. First ask: learned in 32 s, answered in 0.5 s, no browser, the route written by example (`[route] learned by example: 1 step, 1 input`). Second ask, another word: the right articles, but learned again. Behind the first answer the node's second look had walked the page for a second word of two words; the page reads the word off its own address as the address writes it and encodes that again, no single way of writing made both walks' values, the place was sent as walked, and a route with no input took the place of the one that worked |
| 13 November | 3 | Fixed as properties (`e95ac956`): a caller's value is tried written one way after another; a place nothing explains that the first walk alone reads as the caller's keeps that reading and stays open; a value every walk was asked alike is read as one walk reads it; the node gives the learner every walk of the page it holds. Same site, a fresh node: first ask learned, 0.5 s; a second word `called` on the same route, 0.6 s, that word's articles; a nonsense word `called`, no results; no browser on any call. The second look's own reading (the word written twice) cannot be said as a graph, so the node kept the classifier's route and said so: those calls ran that route. Corpus after: 923 fixed, 69 the caller's, 22 open of 1,598; 37 routes of 60, 31 reaching both walks' answers |
| 13 November | 1 | The swap rule, in both callers (`877612dc`). The corpus gate caught it once the fix above was in: a learned body said as a graph filled one step otherwise than the body. A caller's word inside a longer value was not swapped in when the value already held that word, a guard meant for a value read from a fresh reply. The walk's own text was caught by it too: asked for `query`, a call whose walked value was `{"query":"gaza"}` searched for gaza again. The guard is now only for a value the call read from a reply; replay holds it by the field's class, the filler by whether the swapped value reads a step. 21 route tests, 570 learn tests, 266 of the app's learn, api, run and recipe tests; the 275 kept routes still fill as replay builds them; the corpus gate is at 0 steps |
| 13 November | 4 | A page asked for as a page can be said as a graph. A graph now says which of its steps are pages the browser went to, answered by the state they embed (`Graph::visited`, by exchange; serde default, left out when empty), and whether a step is asked for as a page is one reader, `Graph::asks_as_a_page` (its answer is the page read, or its reply holds no JSON, or it is such a page), which `replay::script_shape` and `body::step_of` both ask. `graph::build` marks none, so the classifier's routes are the same bytes. `to_graph` marks a step the body asks for as a page whose reply holds JSON and is not the answer read as a page. The mark sits on the graph and not on its step: the node builds `graph::Step` whole in four places in `app/` (`recipe.rs` and a test), and a field on the step would not build without them. Left as they are, since none decides whether a step is a script's call: the reply read as the answer (`client.rs`), carrying the page (`client.rs`), the skip of a step nothing reads (`replay.rs`), and `mint::navigates`, which reads a request already built. 3 tests. Over the corpus, of the 37 bodies the learner writes, all 37 are now said as a graph (29 before), none refused. Through `replay` over each walk's recording, 74 walks: on 72 replay comes to the same answer as the learner's caller (65 both reach it, 7 neither); on pinterest.com's two walks only the learner's caller does, because replay holds every page in the middle of a chain to `page::a_door` and the walk's own page there, 70 KB of script, reads as one; the learner's caller judges only its answer. Gate A: 0 steps differ. The 275 kept routes: 1,162 requests and 202 refusals compared, 0 differ |
| 13 November | 5a | The body's filler is what sends, behind a switch off by default (`UNBROWSE_FILL_BODY`, read once by `replay::fills_by_body`; `replay_ledgered` calls `replay_ledgered_by(…, bool)`, and `replay_by` takes the bool). With it on, a step's request is `route::start(&step_of(graph, step))` then `finish`: holes, address, headers, body and the values made over the request. The graph's own builders are now one function, `by_fields` (realize, address, headers and a script's shape, body, the recipe and program loops), and whichever does not send builds the step beside it where a replay is held to the filler (in tests, and under `UNBROWSE_FILL_SHADOW`). `body::held_alike` holds the two to each other on the finished request, both ways and not only up to `start`: method, address, headers, body, and the rung (`Built::rung` against the loops'); or the same refusal at the same place, the filler's stop said as replay's error by `body::refusal_of`, which is also what replay returns when the filler sends. A value of a field that an earlier reply did not hold is stepped past exactly where it was. A step's clock and chance are read once (`body::Reading`) and handed to both: the world's `now_ms` and `digits`, and the recipe loop through `signing::compute_with`; the digest itself is compared whole. So with the switch off one thing is sent differently: a recipe's clock is read at the start of its step and not as the digest is made, and its random digits are drawn from the step's seed. Everything after the request is built is shared. An upload's request, around bytes the graph sends, is the graph's builders' either way, and is compared too. Gates: the learn crate's lib, 576 pass (6 ignored) with the switch off and 576 with it on (`UNBROWSE_FILL_BODY=1` for the whole run), 3 tests of the switch among them; the 275 kept routes, off and on, 1,162 requests and 226 refusals compared (202 before: the refusals of values made over the request are compared now), 0 differ; the corpus, off and on, the same walks reach the same answers, line for line (72 of 74). `--test replay_shop` drives a browser and was not run. Not done: a program's own reading of the clock inside the sandbox is not shared between the two runs of it, and no test program reads one; a program at a query value is refused by the loops and written by the filler, and no route or test has one |
| 13 November | live | A second site through the node, with the filler sending (`SECOND_WALK=1 LEARN_BY_EXAMPLE=1 FILL_BODY=1 FILL_SHADOW=1`): a games search whose answer is the page. First ask: learned in 33 s, answered in 0.9 s. The second look learned it by example again, tried a word the page offers, and the route stood, so the route in use is the one written by example. A word no walk asked: `called` on the same route, 0.5 s, that word's projects. A nonsense word: `called`, 0.4 s, the site's own "No results found". No browser on any call, and no `[fill]` line: the fields' builders, making each request beside the filler, differed on none |
| 13 November | merge | The line this branched from, merged in (`b23c0a85`): 15 commits, PR 550 among them as a squash, so `lib.rs` and `replay.rs` conflicted where both sides carry its rungs; settled to this branch's shape. One builder rule had changed on the line (a form's field sends what the route gives it, the template's text only where nothing does) and the filler follows it. On the merged tree: 22 route tests; 580 learn tests with the switch off and 580 with it on; the 275 kept routes fill as replay builds them either way; the node builds; 271 of the app's learn, api, run and recipe tests. `examples/route_tree.rs` is cherry-picked from the x-ray session (`dca3d36d`) |
| 13 November | 4 | The corpus on the merged tree (`b23c0a85`), before anything else: as before on every count. 1,598 places, 22 open; 37 routes of 60 written, 31 reach both walks' answers; the pick and the kept call agree on 30; all 37 said as a graph; 72 of 74 walks reach the same answer through `replay`, line for line the same with `UNBROWSE_FILL_BODY` off and on |
| 13 November | 4 | One reader for "the same call on another walk": the classifier's (`graph::align_by`, from `align`, made `pub(crate)`), which the lab now asks too (`lab::sighting::pairs`), for its sightings, for the answer's experiment (`lab::answer::Two`) and nowhere else; `same_operation`, the lab's name rule, is gone, and the recording matches an ask by its values alone. `align` could not serve the lab as it stood: it read what the walk was asked from `Trace::inputs`, and it pairs greedily in the first walk's order, by requests alone, which `build` never minds because it cuts its walk to its chain first. Over whole walks the lab met a walk that asked one page twice and was answered with nothing the first time (amazon.com, google.co.jp, pypi.org): the empty copy took the other walk's only copy, and the three lost their routes. So `align_by` takes what was asked and which calls were answered with something: an answered call pairs first, and of equal candidates an answered copy is taken first; nothing is left out. `build` passes every call answered and is unchanged, byte for byte. The line's own case passes as a lab test, and so does a walk's empty copy; two lab tests changed, each for the name rule's reading (a value that reads as a name sent otherwise is the call's own value sent otherwise; another operation at the only call of the address is paired with it). Over the corpus, against the merged tree: every count the same, but 41 steps for 38: substack.com, each results page now paired with the same page of the other walk, picks a later page, which reads the feed's session id from the pages before it (4 steps, both answers reached). Pairing moved on four kept calls: on amazon.com and pypi.org the empty first copy, which the corpus's `kept_call` takes for the kept call, no longer pairs, and the copy that answered does (the walks' replies say so); on ebay.com and opentable.sg the kept call now pairs with the second walk's refused copy, which sent the same request (the old rule wanted a 2xx). 582 lib tests pass with the filler switch off and with it on; the 275 kept routes, 0 differ |
| 13 November | 3 | A value picked from a list. `unbrowse-route` has one more expression, `Expr::Pick`: a list in an earlier step's reply (by pointer), the condition its item must meet (`Fits`, a closed list of two: a field of the item equals, or holds, case aside, the value of another expression, such as a slot written some way, another place of this request, a fixed text), and the place inside the item that is sent. The `World` reads the list (`World::list`; the node's worlds and the lab's through `Exchange::own_json`), so the crate still reads no reply. The first item that fits, in the list's order, is the one taken, as a page's code takes the first match and the list's order is the site's own; none that fits stops the call, as a value a reply was to hold and did not. `lab::synth` looks, for a place that moved and that nothing else makes, in the first walk's earlier replies (nearest first) for a list holding the value at one place inside an item, and a condition on another field of that item, in a fixed order; it is kept only where `rebuilds` says it picks what every walk sent (`Kind::Pick`). `to_graph` refuses a pick by name. 4 route tests and 2 lab tests (picked by the caller's word; picked by nothing asked, the item the reply marks current). Over the corpus: 22 open places before and 22 after, and no place is a pick. The corpus has no value picked from a list: the expression and the search are built against made-up walks only. 24 route tests; 584 lib tests with the filler switch off and with it on; the 275 kept routes, 0 differ |
| 13 November | 4 | The two kept routes where the ledger's rule read the graph's step and the body's otherwise (through `examples/route_tree`): an image call on ebay.com and a search call on carousell.sg, each a POST the page sent by itself as it loaded, answered 2xx with data and no cookie. Of the rule's inputs one differed: `on_load`, true on the kept graph's step (the rule: it only asks) and false on the graph said back from its body (the rule, by the address alone: it writes). The body carried the rule's answer and not the fact, which the node's caller reads twice (the ledger's rule, and replay's skip of a step nothing reads). So a body now keeps it (`route::Step::on_load`, left out when false): `from_graph` sets it, `to_graph` writes it back, and the lab sets it false, not reading it from a walk yet. What the walk's answer set is still not in a body; a step the page sent as it loaded whose answer set a cookie is refused by `to_graph`, not said as a read (a test). Over the owner's 280 routes: 11 not said back (6 a way no class means, 5 bodies refused), none of them by the ledger's rule. 585 lib tests with the filler switch off and on; 24 route tests; the 275 kept routes, 0 differ; the corpus as before |
| 14 November | 3 | The answer is the first of a call's repeats. Of a walk's calls that are one call made again (its next pages, the page asking twice), only the first that was answered with something is a candidate for the answer (`lab::answer::candidates`): a call a walk makes again to read on is the same answer's next page, and a person came for the first. "Made again within one walk" is its own question, `lab::sighting::made_again`, the reading the node asks with `same_operation` in `app/src/learn.rs` (the same address and query keys; a cursor, a counter, a filter's choice may differ; a name that differs is another call), with that function's cases as its tests; the node's copy stays until `app/` is pointed at it. Over the corpus: substack.com is one step again (the first page, 171 lines of its own, where page 3 said 234), and three more picks moved to an earlier copy of the same call, their routes unchanged and one step each (canva.com 148 to 142 lines, discord.com 41 to 35, roblox.com 77 to 73: the later copies were later pages). 38 steps in all (41 before). The agreement table: 30 agree, 7 differ, 8 settle nothing, as before. 588 lib tests with the filler switch off and on |
| 14 November | 5b | The node's caller runs a body, whatever a graph can say of it (the learn crate's half). `body::skeleton(&route::Route) -> Graph` is what the replay loop reads of a step besides its request, and it never refuses: per step the exchange its id names, the method, the address, the status, the reply's shape, `on_load`, `sets_cookie`, the page marks (`visited`, `reads_page`), page-signed as the body's `page` says, its body's template, and whether it writes as the body says; per hole a field for each earlier step a way reads (and where), each caller's value by name (whether secret, and the walk's value, which a read keyed by it follows), a file's fact, a fresh id, and the step's own text, which the ledger's rule reads. Nothing else. `replay::replay_body` and `replay_body_ledgered` run the one loop (`replay::run`), told where a step's request comes from (`Requests::Graph { fill_body }`, or `Requests::Body`: the body's own step through the filler, `body::filled_from`); a step's rung is `Built::rung()`; nothing is built beside it. A body keeps `sets_cookie` now, as it keeps `on_load` (the carried page and the ledger read it), and `to_graph` writes it. `to_graph` no longer writes the query twice for a body said from a graph. A test can hold the clock (`fresh::HELD`), so two calls draw alike. Gate A: the 37 corpus bodies, all said as a graph, 74 walks run both ways over their recordings: 74 requests compared, 65 answered alike, 9 refused alike, 0 differ. Gate B: the 275 kept routes, 1,100 runs (nothing given or every slot anew, a jar or none): 1,162 requests compared, 688 refused alike, 412 answered alike, 0 differ; the loop's readings of 581 steps alike. Gate C: a word written with a plus and then percent-encoded, a pick, a step nothing reads stepped past, a missing reply value's error. 594 lib tests with the filler switch off and on; 24 route tests |
| 14 November | 5b | The node keeps the body it learned by example. `store::Route::body`, an optional field written only when there is one. The route file is version 1 and `store::Route` takes no unknown fields as an error, so an older node reads past the field and writes the route back without it, as `heard` was added: no new version. The body is versioned and refuses what it does not know, so it is read so that a body this build does not read is none and the route reads as its graph. `lab::compile::body_by_example` hands back the body and what `to_graph` makes of it; `route_of_by`, with the switch on, keeps the body beside whichever graph stands, and the `[route]` line says which (`learned by example: 1 step, 1 input, which a graph cannot say (…); the classifier's graph is kept beside it`). A graph from another walk takes the body with it: a heal's chain kept on the route (`run::record`), the client's own heal before its retry, a trial of another graph (`links.rs`); a learn again and a second look write the new record whole, its own body or none. A graph of the same walks, cut down or edited (the plain trial's chains, page-made headers kept in the jar, a word held in a longer value, the links proposer's chains), keeps the body. Gate B: the owner's 280 route files read and written back in memory: none gains a body or is written with one; 60 come back as the same bytes, 220 otherwise, all the store's own writing out of what an older file left unsaid (`v` 163, `stats.pass_days` 135, `stats.fields_rule` 85, a step's `sets_cookie` 13, `write` 2) |
| 14 November | 5b | The node calls the body. `RouteClient::with_body`: each run's request is the body's (`replay_body_ledgered`), and the run reads everything else off `body::skeleton_beside`, the body's skeleton with the stored graph's page context on it (`page_html`, `door`, `page`, `scripts`, `api`, `page_origin`). A body never carries those. The runner's per-step state is read off the steps that run (session-only steps, steps refused on the walk, page-signed targets, the jar's tokens, which the skeleton now names as `Minted`, the ledger), and so are the target-first check, the write rule and the answer's reading; the session store, a heal, the door, a sign-in and the browser read the stored graph as before; a body's steps are held to the call's rule beside the graph's. `run.rs` calls the body where the route keeps one and the switch is on (`learn::learns_by_example`, now readable by both), and says which ran in one `[call]` line; no field is added to any reply. Rungs and `made.jsonl` come from the same loop. Gate A: a route whose body a graph says keeps both, and the call sends the body's request; one whose body no graph says (the first live site's case, a word written with a plus and then percent-encoded) keeps the classifier's graph and the body: with the switch on the call sends `q=green%252Bchair`, and with it off the graph asks for a browser and sends nothing |
| 14 November | 5b | The body never leaves the node. A shared body is a recipe compiled field by field from the route, never the route itself: the same bytes with a body as without, so a listing and a peer's fetch carry none (`a_shared_route_carries_no_body`). What an agent is shown of a route (`route_json`: a search, an open, a `do`) and what a bug report says of one (`report::shape`) pick named fields (`a_route_an_agent_is_shown_carries_no_body`, `a_bug_report_carries_no_body`). Four owner commands hand back a stored route whole (`routes`, `share_route`, `list_route`, `delist_route`): each now hands it back without its body (`Route::shown`); the owner-command test, whose routes now keep a body, checks every answer against its schema and for the body's text. 345 app tests (`learn:: api:: run:: recipe:: share:: listing:: store::`), 35 more (`commands:: report:: formats::`); 599 learn lib tests with the filler switch off and on; 24 route tests; clippy for the three crates. The binary: 14 November, 01:21:24 +0800 |
| 14 November | merge | Ten more commits of the line merged in (`511cf4a7`). The line taught the classifier an id drawn at random on each visit (`fresh::Clock::Random`), which the body had no word for, so that merge alone does not build; `1f547a67` gives the body the word at every place the clocks are matched, and says back a made-up id inside a longer value as a graph's fresh id. 599 learn tests pass with the filler shadowing and with it sending; 274 of the app's learn, api, run and recipe tests; 275 of the owner's 280 route files go to a body and back (269 before; the other 5 hold no graph this build reads) |
| 14 November | decision | A body never carries page markup, a door or a page context: a body is data that may one day be shared (`R2.7`, `credential.never`), and markup can hold a session. The node keeps them beside the body, on its own route record, as it keeps them on the graph today |
| 14 November | live | The node running a body a graph cannot say, on the support search of the 13 November row (`a6b0abf4`'s binary, `SECOND_WALK=1 LEARN_BY_EXAMPLE=1`). First ask, one word: learned in 27 s, answered in 0.4 s. The second look wrote `learned by example: 1 step, 1 input, which a graph cannot say (step x15, query query … (Written))`, the classifier's graph kept beside it; the route file holds the body, its one slot `s`, the search word written with a plus and then percent-encoded, as the page sends it. Two words: `called`, 0.45 s, no browser, `[call] … ran the body it was learned as by example`, that phrase's articles. A two-word nonsense phrase: `called` through the body, 0.5 s, 0 results. Asked directly with both encodings, this site answers the same (639 results each), so the run shows the body running in the node, not that the encoding mattered here. Not checked live: the same call with the switch off |
| 14 November | found | The paging pass ran after the body was written: the stored graph takes `page_handle`, and the body does not. With the switch on, a call for the next page would go through the body and ask for the first page again. The same holds for every pass that edits the graph after the body is written (a shorter chain, a page-made header moved to the jar) |
| 14 November | 5b | The graph carries every pass; the body says only what the graph cannot. A body `to_graph` says is not kept: the graph is the body, and every later pass edits it. One it refuses is kept, and what runs is `body::overlay(graph, stored)`: the graph as it stands, said as a body, with each hole of the stored body that a graph does not say (`body::a_graph_says`, the hole's half of `to_graph`'s reading) laid over the graph's hole at the same place of the same call. Steps are paired by the call they make, in walk order, not by number: the classifier counts only the calls it keeps (`graph::build` drops a page nothing reads), so its `x0` was the lab's `x1`, and pairing by id would have dropped the body's hole on the very routes it is kept for; what a laid hole reads is renamed to the graph's steps (`Expr::with_steps_renamed`). A step the graph read as the page's to make only for values the body says is the body's to make. A hole whose call, place or read the graph has no longer is dropped, said in one `[call]` line; with nothing laid, the graph runs. Gates: unit tests (a slot a later pass opened is sent through the body; a hole a graph cannot say survives; a step a shorter chain cut is not run; a header moved to the jar is read from the jar; a step is known by its call, not its number; a step the page made only for a value the body says is the body's); an app test (the written-twice route, after the paging pass, asked for the next page, sends `page_handle` and the word written twice); over the corpus, the 37 learned bodies laid over their own graphs lay nothing, and the graph said back as a body runs as the body on all 74 walks |
| 14 November | 3 | A session header, by one reader. `graph::a_session_header` is the part of `session_headers` that decides (a value one sighting cannot source, not handed to the page during the visit, sent once or kept across the walk's requests), and `session_headers` asks it. The lab asks it of a header both walks send alike that no cookie holds, and gives such a header the jar's way (`Expr::Cookie`); the lab's own caller is handed the session's jar (`sighting::jar_of`). Over the corpus: 19 places on 8 sites moved from fixed to the session's (fixed 924 to 905, the session's 501 to 520): `authorization` on two sites, twelve headers Chrome writes by itself on Google's sites, a `content-type`, and four app or visit ids. The learner's results did not move (30 agree, 7 differ, 8 settle nothing; 38 steps) |
| 14 November | 5b | A route learned by example offers what its body asks. `store::Route::offer_the_bodys_slots`: each slot the stored body asks that the graph takes no input for is an optional input, the walk's value its default, written where a learn writes a route's inputs (`route_of_by`, and the paging pass that writes them again). The route then answers the page for another word (`fits`), an agent's word reaches the body (`inputs_for`), and the page a signing bridge boots is written with it. With the switch off the graph runs, and the reply lists the word in `ignored_inputs` (`unreached`); with it on the body sends it, and it is not listed. 347 app tests (`learn:: api:: run:: recipe:: share:: listing:: store::`), 35 more (`commands:: report:: formats::`); 606 learn lib tests with the filler switch off and on; 24 route tests; clippy for the three crates; the owner's 280 route files read and written back, none gains a body (60 the same bytes, 220 the store's own write-out, as before); the 275 run as bodies, 0 differ. The binary: 14 November, 01:59:40 +0800 |
| 14 November | live | Paging through a body a graph cannot say (`3fc02908`'s binary, `SECOND_WALK=1 LEARN_BY_EXAMPLE=1`), the same support search, a fresh node. The second look kept the body beside the classifier's graph again, and the route offers `s` and the paging pass's `page_handle`. A two-word phrase: `called` through the body, 0.39 s, 10 results, and a page handle in `more`. The same phrase with that handle: `called` through the body, 0.36 s, 10 other results (none shared with the first page). No browser on either. Not checked live: the same with the switch off |
| 14 November | 4/5b | A test never launches this machine's browser. `browsers::current` under `cfg(test)` returns only the browser the test named (`browsers::for_this_test`), never the owner's own Chrome: a call's heal, a walled step, a sign-in or the agent's hands all find none to launch, whatever machine the test runs on. One change, for every app test that builds a `RouteClient`. The written-twice test's switch-off call, which had opened a browser to walk 127.0.0.1, now asserts `!browser`. Gate: `a_test_is_given_no_browser_unless_it_names_one` (`current()` is None, is the named one after `for_this_test`, None again, and None on another thread of the run); the app filters pass, and the one live-reading import test names the machine's browser first |
| 14 November | 4 | The site's four tests, in the lab (`lab::verify`), over `lab::site::Site`: the walk's own value answers as the walk did, a second value answers as itself, a nonsense value finds nothing where the site has a nothing, and no write is sent twice. Read by the engine's own readers (`answer::said_lines`/`nothing_of_its_own`, `answer::found_nothing_for`), never a new judgement: a site that fills in for any word is said as such, not failed, and the second-value test is what flags it. A body with a step that writes is never sent (its read tests could not be asked, the write test holds). The nonsense value is fixed and improbable, the same every run. The verdict is data; a body is never changed. Gates: unit tests over a made-up `Site` for each test and each way it comes out; over the corpus, the recording answers the walk's own value for 33 of 37 bodies (amazon.com's recorded answer is an empty 200, pypi.org's a page that needs a browser; canva.com and vanguard.com write), and the second and nonsense values come back unheard, the recording holding only the walk's own ask |
| 14 November | 4 | Shrinking (`lab::shrink`), the smallest request a site accepts, over a `Site`: a part is left out only if the site still answers the walk's own value and a second value as itself, in a fixed order (a header sent as fixed text, a cookie, a step whose reply no later step reads), never a hole that carries the caller, never the answer step, never a step that writes. A budget bounds the asks; what was left untried is said; a body the site refuses whole is returned unchanged. Gates: unit tests over a made-up `Site` that needs exactly one header, one cookie and the token step of several, fills in for a nonsense value, and holds the budget to the ask. 619 learn lib tests with the filler switch off and on; 24 route tests; 347 app tests (the filters) and 55 more (`commands:: report:: formats:: browsers:: import::`); clippy for the three crates. `examples/lab_probe check <corpus> <site> <word> [budget]` runs both against the live site. The binary: 14 November, 02:45:08 +0800 |

**Next, in order.**

1. ~~The search for a digest's parts, so the one signature the corpus leaves open comes out as an expression.~~ Done (the table's last rows).
2. ~~Whether a step writes, asked of the one rule the ledger has (`ledger::writes`) and not of the method: until
   then the learner sends no POST, though most POSTs it meets are searches.~~ Done (the table's last rows).
3. ~~Which call is the answer, from the two walks, so nothing leans on a kept `learned.json`.~~ Done (the table's last rows); `compile::learn` asks it.
4. ~~One reader for "the same call on another walk", with PR 554 (see "For Lewis", 6).~~ Done: the line's `align`, asked by both (the table's rows).
5. ~~The caller (phase 5), which is where the node first runs a body.~~ Done behind the switch (the table's last
   rows): the node keeps the body it learned by example and calls it, a graph or not. Sharing a body is not done: a
   body never leaves the node yet.
6. What the body's own design names and the body does not hold yet, as the other session's read of this branch
   lists them (the canvas note's "Vetting the engine against the design"): the route's tests and plan, a slot's
   kind, the answer's fields as expressions, picking an item of a list and the other list operations, a step's
   lifetime (the field is there and is never set). Then enumeration that tries them: a value read from another
   place on each walk comes out open today.
7. The rest of phase 4: ~~shrinking~~ (done, `lab::shrink`), ~~the site's four tests~~ (done, `lab::verify`), a
   recording that keeps the learner's own asks as sightings, so a learn can be read back the way a live learn runs.

**Found on the way, and not yet acted on.**

- The capture does not say who wrote a header. Five of the 23 open places are network hints a browser writes by
  itself under names that do not start `sec-`; the walk's two logs of a request (what the page asked for, and what
  went on the wire) would say so, and `Exchange` keeps only their union.
- 15 of the corpus's 61 sites kept no call to read (doors, pages that are the answer, cases that cannot work).
  Phase 3's answer step has to read those itself; it cannot lean on `learned.json`.
- The learn crate had no reader of an answer's lines: `said_lines`, `nothing_of_its_own` and `TOO_LITTLE_TO_TELL`
  were the node's alone (`app/src/learn.rs`), and the engine cannot call the app. `lab/answer.rs` now holds that
  reading in the learn crate; the node's copy is to be pointed at it when `app/` is next touched, so there is one.
- "Made again within one walk" is read twice: `lab::sighting::made_again` in the learn crate, and `same_operation` in
  `app/src/learn.rs`, which the node asks for a call's repeats. The node's is to be pointed at the learn crate's.
- A reply that changed between the walks for another reason, and lists the asked word as one of its own entries (a
  site's menu, a redirect map), reads as hearing and saying the value back. `lab::answer::own_lines_back` counts
  only the lines the other walk's reply does not hold, and is 0 for both cases in the corpus. The lab's pick reads it
  (the table's rows); the node's experiment is left as it is and goes at phase 9.
- The rule of writes knows a search by the last piece of its address (`search`, `query`, …): four kept POSTs that
  only ask (`certified-search`, a search API's `/search/v2`, a flight search's stream, a list's details) stay writes.
- The lab cannot yet say a call was sent by the page by itself on load (the node reads it from the walk's actions),
  so the rule's exception for such a call is never taken for a learned step.
- A page answered by the state it embeds cannot be said as a graph: a graph asks a step with a reply shape for as
  a script's call unless the page is read as a page, and `graph::build` writes such a page target the same way, so
  the node replays those pages with a script's headers today. 8 of the 37 learned bodies are this.
- `Recorded` answers a request the walk made twice with the first copy. On four walks the first copy is empty or a
  page that runs code, and the walk's own sighting later holds the answer. The lab's caller now refuses such a
  reply, as `replay` does; which copy a recording should answer with is not settled.
- A graph cannot say a value written one way after another (`Written` of `Written`): `to_graph` refuses it, and
  the node keeps the classifier's route. Found live, on the first site driven through the node.
- ~~A body does not keep what the walk's answer set (`sets_cookie`).~~ It does now (`route::Step::sets_cookie`), and
  `to_graph` writes it.
- A body holds no page markup, no door and no page context, and the loop reads all three of a graph: where a graph
  carries its first page's markup (`page_html`) replay serves it and a body's run fetches it; a status the graph's
  door knows is a door for a graph and a plain failure for a body unless the answer shows one; with a page, a
  page-signed step counts as read only by a later address (`feeds_later`), and a bridge's refusal names the place
  its producer is (`page_producers`). None of the 275 kept routes carries page markup, a door or a page-signed step
  (22 carry a page context), and no learned body does, so gates A and B of `replay_body` do not reach these. Decided
  (Lewis, 14 November): a body never carries them; the node's route record keeps them beside the body, and the call
  sets them on the body's skeleton (`body::skeleton_beside`).
- Three kept graphs write an address that leaves out query keys their own fields send (a caller's value that may be
  left out): replay reads only the path, so the request is the same; a body's skeleton writes the keys in, and only
  an error's text differs.
- ~~A body learned by example holds, as fixed text, a header both walks sent alike that no cookie holds.~~ The lab now
  asks the classifier's reader (`graph::a_session_header`, the table's rows). That note was half wrong: the classifier
  with two walks of one session reads such a token as constant too, and moves nothing; only its one-walk reading moves
  it to the jar. The shared reader takes a long header nothing explains as the session's whoever wrote it: headers
  Chrome writes by itself beyond the browser's list (`x-browser-validation`, …) and a `content-type` among them. The
  capture does not say who wrote a header (above).
- ~~A body does not see what a learn does to its graph after the learner writes it.~~ What runs is the graph as it
  stands with the body's own holes laid over it (`body::overlay`, the table's rows).
- ~~A test that calls a route with the switch off can open the node's browser for a heal.~~ Fixed: in a test
  `browsers::current` returns only the browser the test named (the table's rows), so no test launches the machine's
  browser by any path.
- A step a body says does not write, which the ledger's rule says writes, is a write in its skeleton: no field of a
  graph's step says a POST only asks other than what the rule reads. `to_graph` refuses such a body, and
  `compile::learn` and `from_graph` write `writes` from the rule, so no body is known to be one.
