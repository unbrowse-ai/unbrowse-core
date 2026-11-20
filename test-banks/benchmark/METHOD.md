# Unbrowse hard-sites benchmark: method

This benchmark asks one question: **when an agent asks Unbrowse for a site's data, does the right data come back?** Not
whether a page opened, not whether a request returned 200: whether the answer holds the results a person searching the
site would see, for the term they searched.

The results are in [`results/README.md`](results/README.md) and, for machines, in
[`results/latest.json`](results/latest.json). Every run's file is also kept in `results/runs/`. Ticket: UNB-260.

The method follows the shape of browser-use's Stealth Bench V2 (browser-use/benchmark PR #55): a frozen set of
domains, a fixed probe with no model choosing steps, a separate judge, every run repeated and every attempt kept,
unresolved results left as null, and charts with this document beside them. None of its code is used (that repository
has no license). Stealth Bench checks that a page opens; this benchmark checks that the right data comes back.

## The cohort

[`cohort.json`](cohort.json), frozen on the date in its `frozen` field, holds 39 sites:

- **30 hard sites**: every case of `test-banks/popular-sites/staging-hard-sites.json` (UNB-249) as it stood that day,
  copied whole. Each was **hand-picked** because it is hard for Unbrowse: a bot wall (DataDome, Akamai, PerimeterX,
  Cloudflare, AWS WAF), a signed request, a binary API, or a site that answered wrong in the nightly runs. Each case
  says why and links its evidence.
- **9 ordinary sites as a control**: the sites of the nightly Lundy bank (`regression.json`) that are not already hard
  (pypi.org, nasa.gov, mayoclinic.org, pexels.com, usatoday.com, substack.com, wordpress.com, foodnetwork.com,
  postgresql.org), copied from `search-cases.json`.

Every case is a search: an address with `{q}` in it, and three search terms. Every case has `right`, a sentence saying
what a right answer holds (for example "Listings for each term with names and 3 or more prices; a different list per
term"). That sentence is what the judge reads.

The cohort is **not representative of the web**. The hard sites were chosen because Unbrowse had trouble with them,
and the control sites because they were already in a nightly test. Neither is a sample of the sites people use, and
no rate here is a rate for "the web". A change to the cohort is a new file with a new `frozen` date, never an edit in
place, so results from two cohorts are never mixed.

## The four configurations

| Id | What runs | The browser |
|---|---|---|
| `fallback` | Unbrowse: a fresh scratch node (`scratch-node.sh`) built from the commit under test, as the nightly bank runs it | **Allowed as a fallback**: headless only, no window, no person's hands. The node starts it when a site needs one. |
| `learn-once` | the same node | **For the first ask only.** `NO_BROWSER=gate` and `run_bank.py --browser-gate`: once a site's first ask has answered, the guards refuse every launch and every browser the first ask left is stopped, so the other four asks are answered with no browser or not at all. This is the claim "learn a site once, then call it without a browser", enforced rather than self-reported. |
| `browserless` | the same node | **Forbidden from the start.** `NO_BROWSER=1`: the guards in front of Chrome and the browser program refuse every launch and log it (`NO_BROWSER_HELD`). The node must learn the site with no browser at all. An attempt where a browser ran anyway does not count (null). |
| `http` | no node: one plain GET of the same address (`http_baseline.py`) | None. A desktop Chrome user agent and accept headers, no cookies, no script run, no retry past a refusal. It reads the title, the visible text and the JSON the page carries in its own script tags. It answers "is the right answer in the raw page?" |

Each configuration runs on the same kind of machine (a Blacksmith macOS runner, `blacksmith-6vcpu-macos-latest`), in
the same CI run, from the same commit. The node has no decision model (its model address points at a closed port), so
when it has a choice, its own rule decides.

## The probe

Every site is asked the same five things, in order, by `run_bank.py` (the bank's own runner; the plain-HTTP
configuration runs the same function with a GET in place of the node):

1. `first`: the first term, on a node that has never seen the site;
2. `replay`: the second term;
3. `call_unrelated`: the third term;
4. `no_results`: a made-up word that should find nothing (the same word for every site and configuration in a run,
   made from the run's seed);
5. `recheck`: the first term again.

No model chooses a step. The terms, the order and the waits between asks are fixed.

## Two readers, and null

Each attempt is read twice, independently:

1. **The probe's rule** (`run_bank.py`, sorted by `hard_sites.py`): each answer's own lines (those no other term's
   answer shares) must name its own term; three or more prices where the case expects prices; nothing for the made-up
   word; the recheck the same as the first. It sorts the attempt into right, wrong, needs a browser, walled or unknown.
2. **The judge** (`judge.md`): a model with no tools (the pinned Claude CLI, model `sonnet`) reads the case's `right`
   sentence and what came back for each step (status, the answer's start, its own lines cut to 700 characters). It
   never sees the probe's verdict. It answers `right_data` (true, false, or null if it cannot tell) and `wall`.

An attempt's class stands **only when the two agree** on whether the data is right:

| Class | Meaning |
|---|---|
| `right` | Both readers say the right data came back for every step. |
| `wrong` | An answer came back, and both say it is not the right data. |
| `needs_browser` | The answer needed a browser this configuration does not allow, or a person's hands. In the browser-forbidden configuration, every attempt where the node tried to start a browser (the guard refused it) and no right answer came back is this class, whatever the node's words say next: a walk whose browser never started can read as "the site kept challenging the browser", which is no evidence of the site's wall. Whether the site walls a browser too is what the fallback configuration measures. Both readers say it is not right. |
| `walled` | The site answered with a bot check, a challenge, a refusal or a sign-in page. Both say it is not right. |
| `null` | Unresolved: the readers disagree, the judge could not tell or gave no verdict, the probe could not tell (a timeout, a site that hit the per-site cap of 1200 s), no step came back with an answer at all (only errors or timeouts: no data to call wrong), the job never uploaded, or a browser ran in the browser-forbidden configuration. Every null says why in `null_why`. |

**A null is never counted as a failure**, and never as a success. The headline right rate divides by every attempt,
nulls included (so a null lowers it, the same as any answer that is not right); the results also give the right rate
of resolved attempts, and the count of nulls beside both.

## Times

- **Time to the first right answer** (`time_to_first_right_ms`): the seconds of the `first` ask, on a node that had
  never seen the site, for an attempt classed right. For Unbrowse this includes learning the site; for plain HTTP it is
  one GET. Null for any attempt not classed right.
- **Time for a repeat call** (`repeat_ms`): the `recheck` ask, the first term again, after the node has a route.
- Both are wall-clock times measured by the runner around each ask. Medians are over attempts classed right only, and
  each median is shown with its n.

## Repeats

Every configuration runs every site **twice**, each run on its own fresh machine and node. Both runs are kept, as
separate attempts; nothing is retried to replace an attempt, and no attempt is dropped. With 39 sites, 4
configurations and 2 runs, a complete run has 312 attempts. The four node jobs that read the same sites start at
different sites (`--rotate`), so no site is asked by all of them at the same moment.

## How to run it

In CI (the source of the published results):

```sh
gh workflow run bank.yml --ref <branch> -f benchmark=true
```

This runs 60 node jobs (3 node configurations x 2 runs x 10 shards of the cohort), 2 plain-HTTP jobs and one judge job,
which writes `latest.json`, the charts and the results README to the run's `benchmark-results` artifact. Copy those
into `results/` (and `latest.json` into `results/runs/<run id>.json`) in a pull request.

On a machine of your own, one site:

```sh
sh test-banks/popular-sites/scratch-node.sh /tmp/b   # NO_BROWSER=1: browser forbidden; NO_BROWSER=gate plus --browser-gate /tmp/b/no-browser below: learn-once
python3 test-banks/popular-sites/run_bank.py run --node http://127.0.0.1:17810 --token-file /tmp/b/token \
  --cases test-banks/benchmark/cohort.json --sites etsy.com --seed my-seed --out reads.json --samples /tmp/samples \
  --browser-program none --node-home /tmp/b/home/node --node-log /tmp/b/node.log --guard-log /tmp/b/guard.log
python3 test-banks/benchmark/http_baseline.py --cases test-banks/benchmark/cohort.json --sites etsy.com --seed my-seed --out http.json
```

Checks a reviewer can run without reading the code:

```sh
python3 test-banks/benchmark/benchmark.py check --results test-banks/benchmark/results/latest.json   # RESULTS_OK attempts=312
python3 test-banks/benchmark/benchmark.py check-charts --dir test-banks/benchmark/results            # CHARTS_OK
python3 test-banks/benchmark/benchmark.py check-docs                                                 # DOCS_OK
python3 -m unittest discover -s test-banks/benchmark -p 'test_*.py'
```

## The results file

`results/latest.json` (schema_version 1) holds `run` (CI run id and URL, commit, ref), `cohort` (path, sha256,
frozen date), `judge` (model, prompt and its sha256), `summary` (per configuration and per set: n, counts per class,
right rate, right rate of resolved, sites right in both runs, median times with their n) and `attempts`: one entry per
site, configuration and run, with its class (or null and why), the probe's label and checks, the judge's verdict, its
why and the evidence it read, the times, and how many browsers started or were refused.

## Limits

- **Hand-picked, not representative of the web.** See the cohort above. The hard set was chosen for being hard for
  Unbrowse; a rate on it says how Unbrowse does on those 30 sites, not on sites in general.
- **Small numbers.** 30 hard and 9 control sites, two runs each: 60 hard attempts per configuration. One site turning
  from right to wrong in both runs moves the hard right rate by 3.3 points. There are no confidence intervals; read the
  counts.
- **One day, one kind of machine, datacenter addresses.** CI runners leave from cloud addresses, which many of these
  sites treat more harshly than a home connection. A person's own machine may do better or worse. Live sites change
  daily; a result holds for its commit and its day.
- **Runs side by side.** The node jobs of one shard run at the same time and may share an address range; a site that
  limits by address may refuse a later run because of an earlier one. The rotation spreads them out but does not
  prevent it.
- **The judge is a model.** It reads cut text (700 characters of each answer's own lines) and can be wrong. Requiring
  it to agree with the probe makes the benchmark conservative: a right answer the two read differently is null, not
  right.
- **Searches only.** Every case is a public search. Sign-ins, forms, purchases and other writes are not measured; the
  cases left out of the hard set for that reason are listed in `staging-hard-sites.json` (`left_out`).
- **The plain-HTTP configuration is a floor, not a product.** One GET with fixed headers and Python's own TLS. A
  scraper with a browser-shaped TLS client, cookies or retries would do better. It is not any other vendor's product,
  and this benchmark compares Unbrowse with no other vendor.
- **The browser-allowed configuration is headless and has no person.** A site whose wall only a window or a person can
  pass is not passed here, though an owner's own node could ask them.
- **Browser-forbidden means from the first ask.** That configuration learns each site with no browser at all. A route
  learned once with a browser and called without one afterwards (the browserless wins of UNB-241) is what `learn-once`
  measures. In `fallback`, whether the calls after the first used a browser is the node's own `browser` flag per call
  (`browser.warm_in_browser`, and the summary's `right_no_browser_after_first`); in `learn-once` the guard enforces it.
- **Cost is not measured.** Neither money nor machine time per answer is reported, beyond the times above.
- **A per-site cap.** A site that takes longer than 1200 s in one run is null for that run.
