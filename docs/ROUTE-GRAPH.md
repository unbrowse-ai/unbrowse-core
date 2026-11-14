# Routes that reference each other

Written 14 November 2026, on `feat/route-dag-2026-11-14`. Design only: no engine file changes this round. It says
what a reference between routes is, how it is said in the body's closed vocabulary (`docs/REBUILD.md` §5), what the
caller and the learner do with it, what sharing allows, and what it costs. Each change names the files it would touch
and the test named for the property it holds.

Nothing in the design graph (`unbrowse-graph`, main and `proposal/site-harness-2026-11-12`) or in the canvas plans
decides a graph across routes, composition, or routes feeding routes. The decisions it builds on: `R2.7` (a body is
data, never code), `R2.9` (a route is a graph), `credential.never`, `learn.lifetime`, `learn.rung`, `route.replace`
(no repairing: a failed route is learned again as a new one), `decide.coverage-kpi`, and Lewis's rule of 14 November
that the only fallback is the browser doing the agent's request, with the node learning from that browse.

## 1. What is true today

A route is self-contained. Inside it, steps and holes form an and-or graph and the caller fills holes in dependency
order. No stored route names another. This was checked by reading, not only by grep:

- `app/src/store.rs` `Route` has no field naming another route. `fetched` names where a listed body came from, and
  `store::took_the_place_of` follows a retired route to the route learned in its place. Neither is a dependency.
- `crates/route/src/body.rs` `Route`, `Step`, `Hole`, `Way`, `Test`, `Plan`: `Expr::Read` and `Expr::Pick` name a
  step of the same body. `Test::over_scripts` names a script by SHA-256. Nothing names a route.
- `crates/learn/src/graph.rs` `Graph` and `Class`: `Derived { origin }` names an exchange of the same walk.
  `Minted { name }` names a cookie or a token the jar supplies.

The dependencies are real but unrecorded. Three mechanisms already carry them outside the route files:

| Mechanism | Where | What it already does |
|---|---|---|
| The jar | `client.rs` `keep_set_cookies_of`, `jar_name` | A call keeps the cookies it was set, in the jar named by its route's target host. A route that sets a cookie another route sends does feed it, when both target one host |
| Setups | `app/src/setups.rs`, `crates/learn/src/setup.rs` | A sign-in or a choice is kept per site. A choice records the cookies it `earns` by name (`Setup::earns`). A call whose route sends one the jar has lost makes the choice again first (`Setup::lost_from`). This is a reference resolved by the thing given, in the call path today |
| Doors | `graph.rs` `Door { credential, earn }` | The cookie a wall issues to a browser it lets through, by name, and what earns it |

## 2. What the graph shows on the owner's 280 routes

Read by `scripts/xray/xray.sh graph` (`route_graph.py`) on `~/.unbrowse` on 14 November. These are counts only. The
report with names is outside the repository, at `~/.unbrowse-xray/route-dag/`.

| Reading | Count |
|---|---|
| Edges that are dependencies | 48: 43 cookie, 5 session, 0 door, 0 setup, 0 stored. They fall on 5 sites |
| Edges between two routes of other jars | 0 |
| Answer keys named as a caller's slot (`feeds`, by name only) | 55. Most are generic names (`id` 20 times, `type` 16, `query` 9). This is why §3 keeps feeds out of needs |
| Cycles | 3. All are among provisional routes, where each route sets cookies the others send. They are refreshers, not deadlocks: the jar breaks them once it holds either cookie |
| The same step in several routes | 41 groups, covering 71 routes. 26 groups of 2, 11 of 3, 2 of 4, 2 of 5. 4 groups cross route sites: a third party's consent or tag call carried by routes of several sites |
| The same script | 0. No owner's route keeps a body with `over_scripts`, and none keeps graph scripts |
| Takes a session nothing in the home gives | 3 routes of one site. Each sends a bearer `authorization` from the jar, and no route of that site signs in |
| Its only giver is failing or provisional | 22 routes. Only 2 of the 44 findings come from a giver that is failing; the other 42 come from provisional givers |
| Takes with no giver in the home | 4,554 jar cookies (on 77 routes), 730 mint headers, and 95 session holes. Of the session holes, 86 are an `authorization` sent as walked, on routes that sign in themselves |
| Shared steps, sends so far | 343, one send per carrier per call (`stats.calls`). 268 of them carry the caller's value, so a kept reply saves nothing (`learn.lifetime` keys a reply by its values). 75 come from 15 steps with no caller value, and 2 of those write. Once per lifetime, those 13 cost between 13 sends and the 75 sent, so at most 56 would be saved. The home keeps no `made.jsonl` and no route records a lifetime, so the range cannot be narrowed here |
| Givers with two or more takers | 7, with 13, 13, 4, 4, 3, 3 and 3 takers. Only one taker carries a copy of its giver's step. The rest rely on the jar alone, so nothing runs the giver when the cookie goes stale |
| A route whose `site` is a third party's host | 2. The cycle of 2 is between them. This is a learn reading, not a graph one, and is left for the x-ray |

Two things follow. First, on these routes the waste is small, but the staleness is not: most takers depend on a
cookie that only one route, or only the browser, ever sets, and no route says so. Second, the edges that matter are
cookie and session edges between routes that share a jar. A reference by name, resolved through the jar, covers them
without a new channel.

## 3. What a reference is

**Recommendation: a route names what it needs by the thing given, and the node resolves it at call time against
what it holds.** The thing is `(site, kind, name)`: a cookie by name, the site's session, a stored key, a door's
credential. A route never names another route's id.

| | By the thing given | By route id |
|---|---|---|
| A relearn (`route.replace`) gives the giver a new id | Still found: the new route gives the same thing | Stale until `took_the_place_of` is followed, and that line ends after 8 hops or on a deleted route |
| Several givers (a sign-in route, a kept setup, the door, the browser) | One need, several givers: and-or, as holes have ways | One id, one giver |
| A peer that holds the taker | Resolves against the peer's own routes and setups | The id is this node's. It means nothing on a peer, and it would leak which routes the owner holds |
| Staleness | None: nothing is stored that can go stale | Every edge is stored and must be kept true |
| A wrong match | Two unrelated cookies of one name on one site. The site is the judge: the taker's call fails as it would today, and the need's giver is marked as not having met it | A wrong id is a wrong route |
| What it costs | One dict read per need (§9) | One read per edge, plus following the line |

The id a learn saw is kept as evidence (`Need::seen_from`, a shape: "a route of this site's sign-in"), never as
authority.

### In the body's closed vocabulary

The body gains one list and one source. The cookie and stored sources stay as they are: the jar and the node's store
remain the channel through which a value passes from a giver to a taker.

| Thing | Holds | Where |
|---|---|---|
| `Route::needs: Vec<Need>` | What must hold before any step is sent | `crates/route/src/body.rs` |
| `Need` | `thing: Thing` (kind and name; the site is the route's), `at` (the places of this body that read it), `lifetime` (seconds, when known) | `body.rs` |
| `Thing` | `Cookie { name }`, `Session`, `Stored { area, key }`, `Door`, `Kept { name }` | `body.rs`, closed like `Expr` |
| `Route::gives: Vec<Give>` | What a route's step hands over: `thing`, `step`, and for `Kept` the place in that step's reply (`At`) | `body.rs` |
| `Expr::Kept { name }` | "What another route gives": a value the node holds because a giver's reply handed it over, for its lifetime. It is the only new source | `crates/route/src/expr.rs` |

`Kept` is for the one case the jar cannot carry: a token a reply holds, sent by another route in a header or a body.
The same lookup or token step copied into several routes is this case. A cookie needs no `Kept`: the giver's call
puts it in the jar, and the taker's `Expr::Cookie` reads it there.

An unknown `Thing` refuses the body, as an unknown op does (`Route::refused`). A `Need` holds no value. A `Give` of
`Kept` names a place in a reply, never a value.

The graph is and-or one level up. A need is an and-node: every need of a route must hold. Its givers are its ways:
any one will do, and the cheapest that is ready is taken (§4).

Answer keys named as a slot (`feeds`) are not needs. Name equality between a reply and a slot is noise on real
routes (§2). Passing one route's answer into another's slot remains the calling agent's work, which it does by
reading the answer. The graph tool shows these as proposals only.

Touches: `body.rs` (`Need`, `Thing`, `Give`, `Route::refused`), `expr.rs` (`Kept`), `format.rs` (the file form),
`crates/learn/src/body.rs` (`from_graph` writes needs from `Minted` cookies and a bearer header, and gives from
`Derived` at `SetCookie`).

Tests:
- `a_route_names_what_it_needs_by_the_thing_never_by_a_route_id`
- `an_unknown_kind_of_need_refuses_the_body`
- `a_need_and_a_give_hold_no_value`

## 4. What the caller does

1. **Gather the needs, in order.** For the route called, each need is looked up in the giver index
   (`(site, kind, name) -> [giver]`, §9). The givers' own needs are gathered the same way, transitively. Order is by
   dependency first, then by state: a sign-in before the calls that assume it (`AGENTS.md`, "Order by dependency,
   then by state").
2. **A need that already holds is not given again.** The jar holds the cookie, the store holds the `Kept` value, the
   session store holds the session, inside its lifetime. This is the common case, and it costs one read.
3. **Otherwise the cheapest giver that is ready is taken**, in rung order:

   | Rung | Giver |
   |---|---|
   | 0 | Already held |
   | 1 | A read step of a route the node holds, sent plain (`learn.rung` 0 to 2) |
   | 4 | A kept choice or a door, made in the site's browser (`setups::earn`, the door's `earn`) |
   | 5 | A kept sign-in, in the site's browser, under `setups.rs`'s rest rule |

   One giver's refusal drops that need one rung for that call, as a hole's refusal does.
4. **One run per lifetime, for all takers.** A giver's result is kept for its lifetime (`learn.lifetime`), keyed by the
   giver's step and the values it was sent. Where the cookie's own `Max-Age` says how long it lasts, that is the
   lifetime; where it does not, the lifetime is the one the node has learned. N takers called in that time cost one
   send, not N.
5. **A write is never sent again.** A giver step that writes (`ledger::writes`; a sign-in's POST) is sent at most once
   per call, never to try something, and never again inside its lifetime. The existing rest rule of a sign-in that did
   not take (`REST_AFTER_FAILING`) stands.
6. **A missing or failing giver is one typed outcome.** It says `needs: { thing, givers: [kind, state] }`, naming the
   need and what was tried, and never a value. Under Lewis's rule the only fallback is then the browser doing the
   agent's own request. The node learns from that browse, and that browse is also a new sighting of the giver's step.
   The node starts no background walk and no learn of its own to fill a need.

Touches: `app/src/run.rs` (the needs pass before `client.call_with_ledger`; the `setups::lost_from` block becomes one
case of it), `crates/learn/src/client.rs` (a giver writes into the taker's jar), `crates/learn/src/fill.rs` (`Kept`),
`app/src/store.rs` (the kept values and their expiry, beside the jar), and the reply's `fell_back` notes.

Tests:
- `a_need_is_resolved_at_call_time_against_the_routes_the_node_holds`
- `a_need_that_holds_sends_nothing`
- `the_cheapest_ready_giver_is_taken`
- `a_giver_runs_once_per_lifetime_for_all_its_takers`
- `a_giver_that_writes_is_never_sent_twice`
- `a_missing_giver_is_one_typed_outcome_that_names_the_need`
- `a_failing_giver_falls_to_the_browser_doing_the_agents_request`
- `no_need_is_met_by_a_background_walk`

**The jar is per target host.** `jar_name` names a jar after the target's host. A cookie a giver on one host sets is
not in the jar of a taker on another host of the same site, even where the cookie's domain would let a browser send
it. On the owner's routes no edge crosses two jars (§2), but routes of a site's `www` and `api` hosts would. The needs
pass writes a given cookie into every jar its `Domain` reaches, by the rule `keep_set_cookies_of` already applies to
one jar. Test: `a_cookie_given_on_one_host_reaches_a_taker_on_another_host_its_domain_covers`.

## 5. What the learner does

- **A step several routes carry is learned once and referenced, never copied.** Where a learn finds that the call it
  would write as an earlier step is a step of a route the node already holds, it writes a `Need` for what that step
  gives, not a copy of the step. "Is it the same call" has one reader: `graph::the_same_call_there` on the walk, and
  `same_call` against a request in the node (`AGENTS.md`, "One question, one reader"). A step that carries the
  caller's value is not shared: its reply answers only those values (§2: 268 of 343 sends). The giver route gains a
  `Give`. It is never edited to do so: a route learned afresh carries its gives from the start, and a kept route's
  gives are read from it (the reader in `route_graph.py`, ported).
- **A sign-in is learned once per site.** A sign-in becomes a kept setup (`Kind::SignIn`) or a route whose step
  establishes the session (`graph.rs` `establishes_session`). Every other route of the site needs `Session` and never
  copies the sign-in.
- **Two sightings of one shared step on two routes' walks count as sightings for the learner by example.** The lab
  lines up sightings by operation (`lab/sighting.rs`), labelled with what differed. Walks of two routes differ in their
  goals and asked values. For the shared step, a place that holds on both is fixed, and one that moved is held to the
  usual axes. The sightings come from each route's `tests` (shapes) and from the walks' captures where they are kept.
  A shared step thus gets a second sighting from another route's walk, with no second walk of its own. This matters
  more under the browsing-only rule, since no background walk will supply one.
- **The 275 kept routes that copy a step keep running.** A migration is a reading, not an edit. `xray.sh graph` lists
  the groups and what each would save. A kept route gains needs only when it is learned again as a new route
  (`route.replace`), by its own failure on an agent's request.
- **A cycle of needs is refused at learn.** The learn says so and keeps the steps inline, as today. The graph tool
  reports cycles among kept routes and never hides them.

Touches: `crates/learn/src/lab/compile.rs` (write `Need`/`Give`), `lab/sighting.rs` (sightings across routes),
`app/src/learn.rs` (the giver index at learn time), `scripts/xray` (the reading).

Tests:
- `a_step_several_routes_carry_is_learned_once_and_needed_by_the_rest`
- `a_step_that_sends_the_callers_value_is_never_shared`
- `a_sign_in_is_learned_once_per_site`
- `two_sightings_of_one_step_in_two_routes_count_for_the_learner_by_example`
- `a_kept_route_that_copies_a_step_runs_unchanged`
- `a_cycle_of_needs_is_refused_at_learn_and_said`

## 6. Sharing

- **A shared route carries its needs and gives by name, and no session and no code.** A need is a kind and a name,
  which is data. `R2.7` holds. No id of the owner's routes travels.
- **On a peer that lacks the giver**, the need resolves against the peer's own routes, setups and door. Where nothing
  gives it, the call returns the typed outcome of §4.6, and the peer's own browser does its own agent's request and
  learns. A listing may name the things it needs, so a peer can look up a giver by site, as it looks up any route
  (`/unbrowse/site/<domain>`). A giver fetched that way runs under the peer's own session (`Fetched`).
- **Nothing of one owner's session reaches another through a reference.** The giver index is a node's own. A `Kept`
  value and a jar are held per node and never listed. A need is met only from this node's jar, store and givers. A
  giver whose step sends a secret slot fills it from this node's vault (`credential.never`). A route learned while
  the owner had not signed in stays local (`R2.8`), and so does any give it makes.

Touches: `app/src/recipe.rs` (needs and gives survive the strip; `Kept` values never do), `app/src/listing.rs` (a
listing's needs, by name).

Tests:
- `a_shared_route_carries_its_needs_by_name_and_no_session`
- `a_peer_without_the_giver_answers_the_need_not_a_guess`
- `one_owners_session_never_meets_another_owners_need`

## 7. Cost

- **The giver index** is a `HashMap<(site, kind, name), Vec<GiverRef>>`. It is built once at load in one pass over
  each route's gives, the setups and the doors: O(routes + gives). It is updated on save and retire in O(that route's
  gives). Each lookup is one read by key.
- **A call** reads its own needs and those of the givers it reaches: O(needs reached). Nothing else is read.
- **The graph** (the x-ray's reading) is one index of gives, one pass over takes, and Tarjan's walk over the edges:
  O(routes + gives + takes + edges). The same step and the same script are groups by a hashed key, not comparisons
  of every pair. On 280 routes it builds in under 2 s in Python. The live view's overview grows by 8 KB, and a site's
  graph (116 KB for the largest site) loads only when the site is opened.

Test: `the_giver_index_is_built_in_one_pass_and_read_by_key`.

## 8. What would prove this wrong

- **Names collide.** If the site judges a taker failed because a giver set a different cookie of the same name, often
  enough to matter, the thing needs more than a name. A test would then add the cookie's path and domain, which the
  jar already keeps (`CookieMeta`).
- **Most needs are never given by a route.** On the owner's home, 4,554 jar cookie takes have no route giver. They
  come from the browser's mint. If needs only ever resolve to "the browser", the index adds a pass and saves nothing.
  The test is the share of needs met at rung 1 on a fresh home after a week of use.
- **Kept values go stale faster than lifetimes say.** If a giver's result fails its takers inside its learned
  lifetime, the lifetime reader is wrong, not this design, but the saving of §2 goes with it.
- **A shared step changes per route.** If steps the learner calls the same carry places that differ per route
  (hidden in headers, which the same-step key leaves out), referencing them breaks routes that copying kept working.
  The x-ray's same-step groups, compared over their sightings, would show this before any engine change.

## 9. For Lewis

Not blocking. Each has a default, and the work would go ahead on it.

1. **By the thing, not by id.** Default: by the thing (§3). An id is kept only as evidence.
2. **Feeds.** An answer's key named as another route's slot. Default: not a need, and left to the calling agent. The
   55 name matches on the owner's routes are mostly generic words.
3. **Does a giver run on the caller's behalf in the call path?** A giver read step is a request the agent did not ask
   for, made to serve the one it did. Default: yes for a read giver inside its rung (it is what a copied step does
   today), and never for a write or a sign-in except through the kept setup's rest rule.
4. **Cross-host jars.** Default: a given cookie is written into every jar its domain reaches (§4).
5. **Listings name their needs.** Default: yes, by name, so a peer can find a giver by site. A listing never names a
   giver's id.
6. **The 275 kept routes.** Default: never edited. They gain needs only when learned again on their own failure. The
   x-ray reading stands in for a migration.
