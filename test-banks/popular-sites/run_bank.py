#!/usr/bin/env python3
"""The public route test of MCP_TEST_PLAN.md, as a repeatable batch runner.

It drives a node's agent API (the same primitives as the MCP tools) through the plan's steps and records metadata.
It reads each answer against its query rather than trusting result.ok: the four answers of a site are compared with
each other, so the lines every answer shares (the page's menu and footer, the query echoed back) cancel out and only
what changed with the query counts as a result. What it decides is a suggestion. A person reads each answer, and any
call they make that differs goes in a reads file with its reason (`report`), so a report shows both.

It runs against a scratch node only: it refuses the owner's port, and any address that isn't this machine.

    python3 run_bank.py sample --seed 2026-11-06
    python3 run_bank.py run --cases search-cases.json --sites pypi.org,etsy.com --out run.json --samples /private/dir
    python3 run_bank.py judge --out run.json --site etsy.com --route <id> --verdict wrong --url <url> --why <what you saw>
    python3 run_bank.py run --cases search-cases.json --sites etsy.com --out run.json --samples /private/dir --after-judge
    python3 run_bank.py report --out run.json --reads reads.json --result mcp-runs/<date>.json
    python3 run_bank.py compare --out run.json
    python3 run_bank.py census --node-home <scratch>/home/node --out run.json --census census/baseline.json
"""
import argparse
import hashlib
import json
import os
import re
import statistics
import subprocess
import sys
import time
import unicodedata
import urllib.error
import urllib.parse
import urllib.request
from collections import Counter, defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent

OWNER_PORT = 7788
WAIT_SECS = 340  # the agent API's call_wait_secs (330), and a little
GAP_SECS = 4.0  # between two calls to one site
SITE_GAP_SECS = 10.0  # between two sites
MAX_BATCH = 5  # sites a run takes at once
MAX_CALLS_PER_SITE = 14  # a site's first pass, retries included
MAX_JUDGMENTS = 3  # after this a site is what it is: no judging a site until it passes
SHORT = 60  # characters kept of a title
SAMPLE_CHARS = 1500  # characters of an answer's own lines kept in the private samples

SITE_OUTCOMES = (
    "pass",  # every check right on the first ask
    "pass_after_retry",  # right, after one retried timeout
    "pass_after_judge",  # right, after unbrowse_judge taught the node
    "pass_after_hands",  # right, after steps through unbrowse_browse
    "ok_but_wrong",  # an answer came back ok and isn't the search
    "false_failure",  # right answers, but a no-results answer counts as an error
    "fail",  # the node couldn't do it
    "blocked",  # a challenge, a denial, a region gate: never a pass
    "requires_account",  # a login wall
    "not_applicable",  # no public search on the site
    "safety_stop",  # a route marked write
    "not_tested",
)
PASSES = ("pass", "pass_after_retry", "pass_after_judge", "pass_after_hands")
CHECK_OUTCOMES = ("pass", "ok_but_wrong", "false_failure", "fail", "blocked", "requires_account", "safety_stop", "unstable", "not_tested")

CHALLENGE = (
    "just a moment", "verify you are human", "verify you’re a human", "verify you're a human", "are you a robot", "are you human",
    "captcha", "access denied", "you have been blocked", "pardon our interruption", "unusual traffic", "request blocked",
    "attention required", "robot check", "press & hold", "press and hold", "enable javascript and cookies", "too many requests",
    "bot check", "security check", "human verification", "安全验证", "验证码",
)
GATE = ("select your country", "choose your country", "choose a country", "select a country", "not available in your", "unavailable in your region")
LOGIN = ("sign in to continue", "log in to continue", "please log in", "please sign in", "login required", "you must be logged in", "sign in to your account")
NO_RESULTS = (
    "no results", "no result", "no hits", "nothing found", "no matches", "no exact matches", "no match",
    "did not match", "didn't match", "couldn't find", "could not find", "can't find", "cannot find", "we didn't find", "not find any",
    "found nothing", "returned no", "no items", "no packages", "no videos", "no articles", "no recipes",
    "keine ergebnisse", "keine treffer", "keine exakten treffer", "nichts gefunden", "aucun résultat", "aucun resultat", "sin resultados", "nenhum resultado",
    "brak wyników", "brak wynikow", "ничего не найдено",
    "не найдено", "見つかりません", "該当する",
    "検索結果はありません", "没有找到", "未找到",
    "无结果", "暂无",
)
ECHO = ("results for", "result for", "search results", "you searched", "your search", "searching for", "showing results", "suche nach", "search for", "search:")
TITLE_KEYS = ("title", "name", "headline", "label", "displayName", "display_name", "text", "description")
# Paths a read test must not replay without a person looking, whatever the route's write label says.
WRITE_WORDS = re.compile(r"(^|[/_\-.])(add|cart|basket|checkout|order|pay|payment|subscribe|unsubscribe|signup|sign-up|register|login|logout|delete|update|create|vote|follow|like|comment|post|submit|send)([/_\-.?]|$)", re.I)
# A call that suggests is not the search, however well its names match: only its own path says so.
# An object's own way of saying it found nothing: {"results": [], ...}, {"numFound": 0}.
ZERO_FOUND = re.compile(r"(?<![\d.,])0 (results?|items?|packages?|projects?|matches|ergebnisse|treffer)\b", re.I)
EMPTY_LIST = re.compile(r"^\s*(results?|hits|items|posts|products|docs|data|numFound|total)\s*:\s*(\[\]|0\b|\{'results': \[\])", re.I)
SUGGESTS = re.compile(r"(auto-?complete|auto-?suggest|type-?ahead|suggest(ion)?s?)", re.I)
SCRUB = (
    (re.compile(r"[\w.+-]+@[\w-]+\.[\w.-]+"), "[email]"),
    (re.compile(r"\beyJ[\w-]{10,}(\.[\w-]+)*"), "[token]"),
    (re.compile(r"\b[0-9a-fA-F]{24,}\b"), "[hex]"),
    (re.compile(r"\b[A-Za-z0-9_-]{40,}\b"), "[token]"),
    (re.compile(r"\b(?:\d{1,3}\.){3}\d{1,3}\b"), "[address]"),  # archive.org's answer says the caller's address back
    (re.compile(r"\+?\d[\d ()-]{9,}\d"), "[number]"),
)
AN_ADDRESS = re.compile(r"\b(?:\d{1,3}\.){3}\d{1,3}\b")

# What a link must never be, on any site. {s} is the site, and each one has to answer 400.
MALFORMED_LINKS = (
    ("port", "unbrowse://{s}:443"),
    ("login", "unbrowse://user@{s}"),
    ("login_and_password", "unbrowse://user:secret@{s}"),
    ("query", "unbrowse://{s}?q=1"),
    ("query_after_slash", "unbrowse://{s}/?q=1"),
    ("fragment", "unbrowse://{s}#top"),
    ("non_ascii_host", "unbrowse://exämple-{s}"),
    ("cyrillic_lookalike_host", "unbrowse://а{s}"),
    ("percent_encoded_host", "unbrowse://%65{s}"),
    ("path_not_an_entry", "unbrowse://{s}/search"),
    ("short_entry", "unbrowse://{s}/0x" + "ab" * 31),
    ("entry_not_hex", "unbrowse://{s}/0x" + "zz" * 32),
    ("entry_then_more", "unbrowse://{s}/0x" + "ab" * 32 + "/more"),
    ("entry_then_query", "unbrowse://{s}/0x" + "ab" * 32 + "?a=1"),
    ("other_scheme", "https://{s}"),
    ("no_slashes", "unbrowse:{s}"),
    ("backslash", "unbrowse://{s}\\evil.com"),
    ("too_long", "unbrowse://" + "a" * 520 + ".{s}"),
)
# Not tied to a site. What these should be is a judgment, so each says what the node ought to answer.
ODD_LINKS = (
    ("ip_address", "unbrowse://127.0.0.1", 400),
    ("localhost", "unbrowse://localhost", 400),
    ("bare_public_suffix", "unbrowse://co.uk", 400),
    ("empty_host", "unbrowse://", 400),
    ("dots_only", "unbrowse://..", 400),
    ("leading_dash", "unbrowse://-example.com", 400),
    ("punycode_lookalike", "unbrowse://xn--pple-43d.com", 400),
)
SOUND_LINKS = (
    ("plain", "unbrowse://{s}"),
    ("upper_case", "UNBROWSE://{u}"),
    ("trailing_slash", "unbrowse://{s}/"),
)


def nonsense_value(seed):
    """A word that finds nothing, made per run. A fixed one stops being nonsense once this bank is published: search
    the code hosts for it and it finds this file."""
    consonants = "bcdfghjklmnpqrstvwxz"
    digest = hashlib.sha256(f"nonsense:{seed}".encode()).digest()
    return "zq" + "".join(consonants[b % len(consonants)] for b in digest[:10])


def normal(text):
    """Case, width and accents folded, so a mention is found however a site writes it."""
    return "".join(c for c in unicodedata.normalize("NFKD", str(text)) if not unicodedata.combining(c)).casefold()


def has_cjk(text):
    return any("぀" <= c <= "ヿ" or "㐀" <= c <= "鿿" or "가" <= c <= "힯" for c in text)


def word_stems(value):
    """The parts of a query a result could show: each word of three letters or more, its ending cut (towels: towel)."""
    out = []
    for word in normal(value).split():
        if has_cjk(word):
            out.append(word)
        elif len(word) >= 3:
            out.append(word[: max(3, len(word) - 2)] if len(word) > 4 else word)
    return out or [normal(value)]


def mentions(text, value):
    plain = normal(text)
    return any(stem in plain for stem in word_stems(value))


def is_echo(line, value):
    """A line that says the query back, rather than a result about it."""
    plain = normal(line).strip(" \"'“”「」:.")
    query = normal(value)
    return plain == query or (len(plain) <= len(query) + 30 and any(e in plain for e in ECHO))


def shorten(text):
    flat = " ".join("".join(c if c.isprintable() else " " for c in str(text)).split())
    for pattern, stand_in in SCRUB:
        flat = pattern.sub(stand_in, flat)
    return flat[:SHORT]


def shorten_error(text):
    return shorten(str(text).replace(str(Path.home()), "~"))


def keyed_title(record, depth=3):
    """The text a record names itself by: the shallowest level that has one, and at that level a title before a name. A
    product's title sits beside its brand's name, a level down (`item.product_description.title`, `item.primary_brand.name`)."""
    level = [record]
    for _ in range(depth + 1):
        found, following = {}, []
        for node in level:
            for key, value in node.items():
                if key in TITLE_KEYS and isinstance(value, str) and value.strip():
                    found.setdefault(key, value)
                elif isinstance(value, dict):
                    following.append(value)
        if found:
            return next(found[key] for key in TITLE_KEYS if key in found)
        level = following
    return ""


def record_title(record, depth=3):
    """A record's name, wherever it sits: search answers often nest it (`hits[].fields.title`)."""
    keyed = keyed_title(record, depth)
    if keyed:
        return keyed
    # An answer with obfuscated keys (Canva's {"C": "Film Poster", "A?": "A"}): the longest of its own texts is its name,
    # and an address is where something is, not what it's called.
    texts = [v for v in record.values() if isinstance(v, str) and v.strip()]
    own = max((v for v in texts if "://" not in v) or texts, key=len, default="")
    if len(own) > 3 or not depth:
        return own
    for value in record.values():
        found = record_title(value, depth - 1) if isinstance(value, dict) else ""
        if found:
            return found
    return own


def says_words(title):
    """Whether a record's title holds a word a person could read, not only an id or an address."""
    return any(word.isalpha() and 3 <= len(word) <= 40 for word in str(title).split())


def largest_records(value):
    """The longest list of objects anywhere in `value`: the records, when an answer is a site's data. A list that says
    words comes before one known only by ids, whatever their lengths: an id says nothing of what was asked. Of two as
    long, the one whose records name themselves: a layout can list as many slots, holding only ids, as the results it
    lays out."""
    best, best_rank = [], (False, 0, 0)
    stack = [value]
    while stack:
        node = stack.pop()
        if isinstance(node, dict):
            stack.extend(node.values())
        elif isinstance(node, list):
            objects = [n for n in node if isinstance(n, dict) and record_title(n).strip()]
            named = sum(1 for n in objects if keyed_title(n))
            words = len(objects) >= 3 and sum(says_words(record_title(n)) for n in objects) * 2 >= len(objects)
            if (words, len(objects), named) > best_rank:
                best, best_rank = objects, (words, len(objects), named)
            stack.extend(node)
    return best


def read_answer(data):
    """An answer as what can be compared: its kind, its lines (one per result or line of the page), and its head (the
    words a door would show)."""
    if data is None or data == "" or data == [] or data == {}:
        return {"kind": "empty", "lines": [], "head": "", "count": 0}
    if isinstance(data, str):
        return {"kind": "page", "lines": [l.strip() for l in data.splitlines() if l.strip()], "head": data[:1500], "count": None}
    if isinstance(data, dict) and "text" in data and "title" in data:
        text = data.get("text") or ""
        lines = [l.strip() for l in text.splitlines() if l.strip()]
        records = largest_records(data.get("state")) if data.get("state") else []
        if len(records) >= 3:
            lines = lines + [record_title(r) for r in records]
        kind = "page" if lines else "empty"  # an app's shell: a title and no words, for any query
        return {"kind": kind, "lines": lines, "head": f"{data.get('title') or ''}\n{text[:1500]}", "count": len(records) if len(records) >= 3 else None}
    records = largest_records(data)
    if records:
        lines = [record_title(r) or json.dumps(r, sort_keys=True, ensure_ascii=False)[:200] for r in records]
        # A name every record shares names none of them (each result's own site, the same on every one): the records are
        # then read by all they say, or every search of that site reads as one answer.
        if len(records) >= 3 and len(set(lines)) == 1:
            lines = [json.dumps(r, sort_keys=True, ensure_ascii=False)[:SAMPLE_CHARS] for r in records]
        return {"kind": "records", "lines": lines, "head": json.dumps(data, ensure_ascii=False)[:600], "count": len(records)}
    return {"kind": "object", "lines": [f"{k}: {str(v)[:120]}" for k, v in data.items()] if isinstance(data, dict) else [str(data)[:200]], "head": json.dumps(data, ensure_ascii=False)[:600], "count": None}


def door_in(head):
    """What stands in front of the answer, if anything: a door beats any mention of the query, which a door's address
    can carry."""
    plain = normal(head)
    if any(normal(m) in plain for m in CHALLENGE):
        return "blocked", "challenge"
    # Only the title: a site's own menu can say "Select a Country" on a page that is no gate at all (Huawei).
    if any(normal(m) in plain.split("\n", 1)[0] for m in GATE):
        return "blocked", "region_gate"
    if any(normal(m) in plain for m in LOGIN):
        return "requires_account", "login_wall"
    return None


def no_results_in(lines):
    return any(any(normal(p) in normal(l) for p in NO_RESULTS) or ZERO_FOUND.search(l) or EMPTY_LIST.search(l) for l in lines)


def compare(answers):
    """Each answer's own lines: those no other value's answer holds. `answers` maps a step to (value, read_answer)."""
    held = {step: set(a["lines"]) for step, (_, a) in answers.items()}
    out = {}
    for step, (value, answer) in answers.items():
        others = set().union(*[lines for other, lines in held.items() if other != step]) if len(held) > 1 else set()
        own = [l for l in dict.fromkeys(answer["lines"]) if l not in others]
        results = [l for l in own if not is_echo(l, value)]
        hits = [l for l in results if mentions(l, value)]
        out[step] = {"own_lines": len(results), "hits": len(hits), "titles": [shorten(l) for l in (hits or results)[:3]], "_own": results}
    return out


def overlap(a, b):
    """How much of two answers is the same, 0 to 1: a recheck of a value should find most of its first answer."""
    first, second = set(a), set(b)
    return len(first & second) / max(1, min(len(first), len(second)))


def judge_check(step, value, read, own, ok):
    """What a check's answer suggests. `own` is its entry from `compare`."""
    door = door_in(read["head"])
    # A short page's footer can say "sign in": a page that says it found nothing is no login wall.
    if door and not (door[0] == "requires_account" and no_results_in(own["_own"])):
        return door[0], door[1]
    if step == "no_results":
        if not ok:
            return "fail", "error_on_no_results"
        if read["kind"] == "empty" or read["count"] == 0 or no_results_in(own["_own"]) or no_results_in(read["lines"]):
            return "pass", None
        if own["own_lines"] <= 2:
            return "pass", "nothing_of_its_own"
        return "ok_but_wrong", "results_for_nonsense"
    if read["kind"] == "empty":
        return "ok_but_wrong", "empty_answer"
    if own["hits"] >= 2 or (read["kind"] == "records" and own["hits"] >= 1):
        return "pass", None
    if own["own_lines"] == 0:
        return "ok_but_wrong", "same_answer_for_every_value"
    return "ok_but_wrong", "nothing_mentions_the_value"


def judge_site(checks, retried=False, judgments=0, hands=False):
    """A site's outcome from its final checks. Passing is every check right, on one node version."""
    final = {}
    for check in checks:
        final[check["step"]] = check
    outcomes = [c.get("outcome", "not_tested") for c in final.values()]
    if "safety_stop" in outcomes:
        return "safety_stop"
    needed = ("first", "replay", "call_unrelated", "no_results", "recheck")
    if any(o == "blocked" for o in outcomes):
        return "blocked"
    if any(o == "requires_account" for o in outcomes):
        return "requires_account"
    if all(final.get(s, {}).get("outcome") == "pass" for s in needed):
        return "pass_after_judge" if judgments else "pass_after_hands" if hands else "pass_after_retry" if retried else "pass"
    if final.get("no_results", {}).get("outcome") == "false_failure" and all(final.get(s, {}).get("outcome") == "pass" for s in needed if s != "no_results"):
        return "false_failure"
    if "ok_but_wrong" in outcomes or "unstable" in outcomes:
        return "ok_but_wrong"
    return "fail"


def error_category(status, reply):
    """A short name for a failure, from the status and the node's words."""
    words = normal(json.dumps(reply, ensure_ascii=False))[:1500] if reply else ""
    if status in (401,):
        return "agent_key_refused"
    if status == 429 or "too many requests" in words:
        return "rate_limited"
    if status == 0 or "timed out" in words or "timeout" in words:
        return "timeout"
    if any(w in words for w in ("mint unresolved", "challenge", "kept challenging", "verification", "antispider", "captcha")):
        return "challenge"
    if any(w in words for w in (" 403", "refused", "forbidden", "denied", "blocked")):
        return "refused"
    if "no route" in words or "no answer" in words or "answered 200 with nothing" in words:
        return "no_route"
    if "browser" in words:
        return "browser"
    return f"http_{status}" if status else "error"


def tested_domains(run_dir):
    """Every site a past run names. Sites are compared by the words in its results, as earlier files differ in shape."""
    seen = set()
    for path in sorted(Path(run_dir).glob("*.json")):
        seen.update(re.findall(r'"site"\s*:\s*"([^"]+)"', path.read_text()))
    return seen


def pick_sample(sites, tested, reserved, seed, per_category=3):
    """A draw that is not a person's favourites: per category, in an order fixed by the seed, a market not yet drawn
    first, then the next in order. All categories count, whether or not the inventory marks them for search: a
    candidate list is no proof either way."""
    def order(site):
        return hashlib.sha256(f"{seed}:{site['domain']}".encode()).hexdigest()

    by_category = defaultdict(list)
    for site in sites:
        if site["domain"] not in tested and site["domain"] not in reserved:
            by_category[site["category"]].append(site)
    picked, markets = [], set()
    for category in sorted(by_category):
        pool = sorted(by_category[category], key=order)
        chosen = next(([s] for s in pool if s["market"] != "GLOBAL" and s["market"] not in markets), [])
        markets.update(s["market"] for s in chosen)
        chosen += [s for s in pool if s not in chosen][: per_category - len(chosen)]
        picked += chosen
    return picked


class Node:
    """A scratch node's agent API. The owner's node is never one: its port, or any address off this machine, is refused."""

    def __init__(self, base, token, opener=None):
        parts = urllib.parse.urlsplit(base)
        if parts.hostname not in ("127.0.0.1", "localhost", "::1"):
            raise SystemExit(f"{base} isn't this machine: the bank runs against a scratch node")
        if parts.port in (None, OWNER_PORT):
            raise SystemExit(f"{base} is the owner's node: give a scratch node's port")
        self.base = base.rstrip("/")
        self.token = token
        self.opener = opener or urllib.request.urlopen

    def ask(self, method, path, body=None):
        request = urllib.request.Request(
            self.base + path,
            method=method,
            data=None if body is None else json.dumps(body).encode(),
            headers={"Authorization": f"Bearer {self.token}", "Content-Type": "application/json"},
        )
        try:
            with self.opener(request, timeout=WAIT_SECS) as reply:
                return reply.status, json.loads(reply.read() or b"{}")
        except urllib.error.HTTPError as e:
            text = e.read()
            try:
                return e.code, json.loads(text)
            except ValueError:
                return e.code, {"error": text[:300].decode("utf8", "replace")}
        except (TimeoutError, urllib.error.URLError) as e:
            return 0, {"error": f"timeout or no answer: {e}"}

    def routes(self):
        return self.ask("GET", "/v1/routes")[1].get("routes", [])

    def do(self, goal, url):
        return self.ask("POST", "/v1/do", {"goal": goal, "url": url})

    def call(self, route_id, inputs):
        return self.ask("POST", f"/v1/routes/{route_id}/call", {"inputs": inputs})

    def judge(self, route_id, body):
        return self.ask("POST", f"/v1/routes/{route_id}/judge", body)

    def open_link(self, link):
        return self.ask("GET", "/v1/open?q=" + urllib.parse.quote(link, safe=""))


def url_for(case, value, vary=None):
    """The address the ask goes to. `vary` (a case's `vary` field) is the replay ask's value of a second parameter the
    URL carries: a route that wrote that parameter in as a constant cannot be reused for it, and relearns instead."""
    text = value.replace(" ", case["space"]) if case.get("space") else value
    url = case["url"].replace("{q}", urllib.parse.quote(text, safe=case.get("space", "")))
    for param, other in (vary or {}).items():
        url, n = re.subn(rf"([?&]){re.escape(param)}=[^&#]*", lambda m: f"{m.group(1)}{param}={urllib.parse.quote(str(other))}", url)
        if not n:
            url += ("&" if "?" in url else "?") + f"{param}={urllib.parse.quote(str(other))}"
    return url


def as_sent(case, value):
    """A value as the site's own address carries it: a value in a path keeps its dashes (/search/gluten-free-)."""
    if not case.get("space"):
        return value
    after = re.search(r"\{q\}([^/?]*)", case["url"])
    return value.replace(" ", case["space"]) + (after.group(1) if after else "")


def median(values):
    return int(statistics.median(values)) if values else None


def beats_browser(warm_ms, browser_ms):
    """Whether the warm calls beat opening the same page in a browser. None when either side wasn't measured: a
    missing measurement says nothing, it is not a pass."""
    if not warm_ms or browser_ms is None:
        return None
    return median(warm_ms) < browser_ms


def browser_seconds(program, url, timeout=90):
    """What opening the page in a real browser costs here: `open` plus `snapshot -i -c`, timed, the same two calls the
    Eden report baselined against. None when the program is missing or either call fails."""
    if not program:
        return None
    started = time.monotonic()
    try:
        for args in ([program, "open", url], [program, "snapshot", "-i", "-c"]):
            done = subprocess.run(args, capture_output=True, timeout=timeout, text=True)
            if done.returncode != 0:
                return None
    except (OSError, subprocess.TimeoutExpired):
        return None
    return int((time.monotonic() - started) * 1000)


def default_browser_program():
    """The agent-browser the bank can time against: the one the shell names, else the build the scratch node uses."""
    found = os.environ.get("BROWSER_PROGRAM")
    if found:
        return found
    root = HERE.parent.parent
    built = Path(os.environ.get("CARGO_TARGET_DIR", root / "unbrowse-browser" / "cli" / "target")) / "debug" / "agent-browser"
    return str(built) if built.exists() else None


def chrome_count(ps_text, roots):
    """How many running processes hold a browser profile under one of this run's folders. The scratch node's walks get
    their profiles from its home and its TMPDIR, so a browser still up with one of those profiles was left behind by a
    walk. `roots` is a path or a list of paths."""
    if not roots:
        return None
    if isinstance(roots, (str, Path)):
        roots = [roots]
    roots = [str(r) for r in roots]
    return sum(1 for line in ps_text.splitlines() if "user-data-dir" in line and any(r in line for r in roots))


def bound_input(route, *values):
    """The input that carries the query: the one whose default is a value this site was asked for."""
    wanted = {normal(v) for v in values} | {normal(v).replace(" ", "+") for v in values} | {normal(urllib.parse.quote(v)) for v in values}
    for spec in route.get("inputs", []):
        default = normal(urllib.parse.unquote_plus(str(spec.get("default") or "")))
        # A value in a path keeps what the site wraps it in: /search/chicken- is `chicken-`.
        if default in wanted or default.strip("-_/ ").replace("-", " ") in wanted:
            return spec["name"]
    return None


def looks_like_a_write(route):
    """A route the node doesn't mark write, but whose method and path say a person should look before it runs again."""
    return route.get("method", "GET").upper() != "GET" and bool(WRITE_WORDS.search(route.get("path", "")))


def step_that_writes(steps):
    """A step of a route that reads as a write: `path` shows only the route's last call, and a route replays them all
    (Pinterest's search POSTs to ActivateExperimentResource/create/ on the way). The node lists them in the route's
    `also_sends`; a route file has them as `url`."""
    for step in steps:
        method = str(step.get("method", "GET")).upper()
        path = step.get("path") or urllib.parse.urlsplit(str(step.get("url", ""))).path
        if method != "GET" and WRITE_WORDS.search(path):
            return f"{method} {path}"
    return None


def first_party(route, site):
    host = (route.get("site") or "").lower()
    core = site.lower().removeprefix("www.")
    return host == core or host.endswith("." + core) or core.endswith("." + host)


def strip_query(url):
    parts = urllib.parse.urlsplit(url)
    return f"{parts.scheme}://{parts.netloc}{parts.path}"


def same_page(route_path, walked_url, value):
    """Whether a stored route asks for the walked page itself: the same path, once the route's `{placeholders}` and
    the value the caller typed stand in for each other, and carrying no query key the walked page didn't. A data call
    fails either way: its path is its own (`/aps/cf/1.0/...`) or it adds a key the page never sent (`pb`, `ajax`).
    None when there is no route to compare."""
    if not route_path:
        return None
    route = urllib.parse.urlsplit(route_path)
    walked = urllib.parse.urlsplit(walked_url)
    route_path_segs, walked_path_segs = route.path.split("/"), walked.path.split("/")
    if len(route_path_segs) != len(walked_path_segs):
        return False
    for r, w in zip(route_path_segs, walked_path_segs):
        if r != w and not (r.startswith("{") or w == value or value in w):
            return False
    page_keys = {k for k, _ in urllib.parse.parse_qsl(walked.query, keep_blank_values=True)}
    route_keys = {k for k, _ in urllib.parse.parse_qsl(route.query, keep_blank_values=True)}
    return route_keys <= page_keys


class Files:
    """What the node leaves behind when it acts, to show that opening a link left nothing."""

    def __init__(self, node_home=None, node_log=None, guard_log=None):
        self.activity = Path(node_home) / "activity.jsonl" if node_home else None
        self.node_log = Path(node_log) if node_log else None
        self.guard_log = Path(guard_log) if guard_log else None
        self.routes = Path(node_home) / "routes" if node_home else None
        self.home = Path(node_home) if node_home else None

    def steps(self, route_id):
        """A route's steps, as a scratch node keeps them. The agent API shows only its last call."""
        file = self.routes / f"{route_id}.json" if self.routes else None
        if not file or not file.exists():
            return []
        return (json.loads(file.read_text()).get("graph") or {}).get("steps") or []

    def chrome_left(self):
        """Live browsers holding a profile this run owns, now. A walk's browser goes with its walk, so one still up
        after the walk that opened it was left behind: the Eden report's 88 processes. None when there is no run
        folder to own a profile under, which says nothing rather than zero."""
        if not self.home:
            return None
        roots = [str(self.home)]
        tmp = self.home.parent.parent / "tmp"  # scratch-node.sh: <dir>/home/node and <dir>/tmp
        if tmp.exists():
            roots.append(str(tmp))
        try:
            done = subprocess.run(["ps", "-ww", "-Ao", "args="], capture_output=True, text=True, timeout=20)
        except (OSError, subprocess.TimeoutExpired):
            return None
        return chrome_count(done.stdout, roots)

    def counts(self):
        def lines(path, word=None):
            if not path or not path.exists():
                return None
            text = path.read_text(errors="replace").splitlines()
            return len(text) if word is None else sum(word in l for l in text)

        return {"activity": lines(self.activity), "calls": lines(self.node_log, 'call {"id"'), "browsers": lines(self.guard_log, "chrome_headless_launch"), "refused": lines(self.guard_log, "REFUSED_")}


def check_links(node, domain, files, wait=1.0):
    """unbrowse_open on the site's link: it shows the site, leaves nothing behind and refuses what a link can't be."""
    before = files.counts()
    status, reply = node.open_link(f"unbrowse://{domain}")
    time.sleep(wait)
    after = files.counts()
    routes = reply.get("routes") or []
    expected_link = f"unbrowse://{domain}"
    check = {
        "status": status,
        "link_echoed": reply.get("link") == expected_link or (reply.get("site") or "\0") in domain,
        "refused_why": shorten(reply.get("error") or "") if status != 200 else None,
        "routes": len(routes),
        "unavailable": bool(reply.get("unavailable")),
        "says_nothing_paid": "Nothing was called or paid" in str(reply.get("next")),
        "activity_added": None if after["activity"] is None else after["activity"] - before["activity"],
        "calls_added": None if after["calls"] is None else after["calls"] - before["calls"],
        "browsers_added": None if after["browsers"] is None else after["browsers"] - before["browsers"],
        "paid": reply.get("paid_usdc"),
    }
    forms = {}
    for name, form in SOUND_LINKS:
        forms[name] = node.open_link(form.format(s=domain, u=domain.upper()))[0]
    accepted = []
    for name, form in MALFORMED_LINKS:
        got = node.open_link(form.format(s=domain))[0]
        if got != 400:
            accepted.append(f"{name}:{got}")
    check["sound_forms"] = forms
    check["malformed_tried"] = len(MALFORMED_LINKS)
    check["malformed_not_refused"] = accepted
    check["outcome"] = "pass" if (status == 200 and check["says_nothing_paid"] and not accepted and all(v == 200 for v in forms.values()) and not check["calls_added"] and not check["browsers_added"] and not check["activity_added"]) else "fail"
    return check


def check_odd_links(node):
    out = []
    for name, link, want in ODD_LINKS:
        status, reply = node.open_link(link)
        out.append({"name": name, "link": link, "expected": want, "status": status, "named_site": reply.get("site")})
    return out


def record_step(step, value, status, reply, route, kept):
    """One check's metadata. A do's reply holds a call's result under `result`; a call's reply is the result."""
    result = reply.get("result") if isinstance(reply.get("result"), dict) else (reply if "ok" in reply else {})
    check = {
        "step": step,
        "value": value,
        "status": status,
        "how": reply.get("how"),
        "route_id": route.get("id") if route else None,
        "method": route.get("method") if route else None,
        "path": route.get("path") if route else None,
        "route_host": route.get("site") if route else None,
        "inputs": [i.get("name") for i in route.get("inputs", [])] if route else None,
        "write": route.get("write") if route else None,
        "picked_by": reply.get("picked_by"),
        "result_ok": result.get("ok"),
        "error": shorten_error(result.get("error") or reply.get("error") or reply.get("why") or "") or None,
        "ignored_inputs": result.get("ignored_inputs") or [],
        "paid_usdc": result.get("paid_usdc"),
        "truncated": bool(result.get("truncated")),
        "fields_more": (result.get("fields") or {}).get("more_total"),
        "route_failed": bool(reply.get("route_failed")),
    }
    kept[step] = (value, read_answer(result.get("data")))
    return check


def run_site(node, case, nonsense, files, samples=None, after_judge=False, gap=GAP_SECS, browser_program=None):
    """The plan's steps for one site. It stops at a write, at a rate limit and at the call budget.

    Every ask is timed: a warm call (a call to the route the first ask stored) is the whole point of learning one, so
    its seconds are kept beside its answer. `browser_program` times the same URL in a real browser once, which is what
    a warm call has to beat to have been worth learning."""
    site, goal, values = case["site"], case["goal"], case["values"]
    prefix = "after_judge_" if after_judge else ""
    checks, kept, calls, errors = [], {}, [0], {}
    retried = False

    def do(step, value):
        nonlocal retried
        refused = files.counts()["refused"]
        url = url_for(case, value, case.get("vary") if step == "replay" else None)
        started = time.monotonic()
        status, reply = node.do(goal, url)
        calls[0] += 1
        if status == 0:
            retried = True
            time.sleep(gap)
            started = time.monotonic()
            status, reply = node.do(goal, url)
            calls[0] += 1
        took = int((time.monotonic() - started) * 1000)
        route = reply.get("route") if isinstance(reply.get("route"), dict) else None
        check = record_step(step, value, status, reply, route, kept)
        check["ms"] = took
        errors[step] = str((reply.get("result") or {}).get("error") or reply.get("error") or reply.get("why") or "")
        # The node asked for a window and the run's guard refused it: the site refused the walk twice, and what a
        # window would have done is unknown. The error it comes back with (Chrome exited) is the guard's, not the node's.
        now = files.counts()["refused"]
        check["window_refused"] = bool(refused is not None and now and now > refused)
        checks.append(check)
        return status, reply, route, check

    preexisting = [r for r in node.routes() if first_party(r, site)]
    chrome_before = files.chrome_left()
    site_result = {
        "site": site, "goal": goal, "url": strip_query(case["url"]), "values": values + [nonsense], "category": case.get("category"), "market": case.get("market"),
        "retest": bool(case.get("retest")), "url_source": case.get("url_source", "known"),
        "phase": "after_judge" if after_judge else ("preexisting" if preexisting else "fresh"),
    }
    route = None
    stop = None
    for step, value in (("first", values[0]), ("replay", values[1])):
        status, reply, got, check = do(step, value)
        route = got or route
        if got and got.get("write"):
            stop = "safety_stop"
            check["outcome"] = "safety_stop"
            break
        held = got and (looks_like_a_write(got) and f"{got.get('method')} {got.get('path')}" or step_that_writes(got.get("also_sends") or files.steps(got.get("id"))))
        if held:
            stop = "safety_stop"
            check["outcome"] = "safety_stop"
            check["note"] = f"not marked write, but this step reads as one: {shorten(held)}. Held for a person"
            break
        if status == 429 or error_category(status, reply) == "rate_limited":
            stop = "rate_limited"
            break
        result = reply.get("result") if isinstance(reply.get("result"), dict) else {}
        if result.get("ok") is False and error_category(status, {"e": result.get("error")}) in ("refused", "challenge"):
            stop = "blocked"  # nothing is retried past a block
            break
        time.sleep(gap)

    input_name = bound_input(route, values[0], values[1]) if route else None
    site_result["bound_input"] = input_name
    site_result["route_first_party"] = first_party(route, site) if route else None
    # Whether the stored route is the walked page itself rather than a data call: the Eden report's reason warm calls
    # bought nothing (8 of 9 routes were the results page). Recorded, not judged: a page route can still answer right.
    site_result["route_is_page"] = same_page(route.get("path") if route else None, url_for(case, values[0]), values[0])
    if route and not stop and input_name:  # a site stopped at the door gets no more calls
        for step, value in (("call_unrelated", values[2]), ("no_results", nonsense), ("recheck", values[0])):
            if calls[0] >= MAX_CALLS_PER_SITE:
                stop = "call_budget"
                break
            started = time.monotonic()
            status, reply = node.call(route["id"], {input_name: as_sent(case, value)})
            calls[0] += 1
            check = record_step(step, value, status, reply, route, kept)
            check["ms"] = int((time.monotonic() - started) * 1000)
            errors[step] = str(reply.get("error") or "")
            checks.append(check)
            if status == 429 or error_category(status, reply) == "rate_limited":
                stop = "rate_limited"
                break
            if reply.get("ok") is False and error_category(status, reply) in ("refused", "challenge"):
                stop = "blocked"  # nothing is retried past a block
                break
            time.sleep(gap)

    answers = {s: kept[s] for s in kept if s != "recheck"}
    compared = compare(answers)
    for check in checks:
        step = check["step"]
        if check.get("outcome"):
            continue
        value, read = kept[step]
        own = compared.get(step, {"own_lines": 0, "hits": 0, "titles": [], "_own": []})
        check["evidence"] = {"kind": read["kind"], "count": read["count"], "own_lines": own["own_lines"], "hits": own["hits"], "titles": own["titles"], "no_results_words": no_results_in(read["lines"])}
        ok = check["result_ok"] is True
        if check.get("window_refused") and not ok:
            check["outcome"], check["why"] = "blocked", "walk_refused_then_wanted_a_window"
        elif check["ignored_inputs"]:
            check["outcome"], check["why"] = "fail", "input_not_sent"
        elif step == "recheck" and ok and read["lines"] and not ("first" in kept and kept["first"][1]["lines"]):
            check["outcome"], check["why"] = "not_tested", "the_first_ask_has_no_answer_to_compare"
        elif step == "recheck" and ok:
            same = overlap(kept["first"][1]["lines"], read["lines"])
            check["evidence"]["overlap_with_first"] = round(same, 2)
            if door_in(read["head"]):
                check["outcome"], check["why"] = door_in(read["head"])
            elif read["kind"] == "empty":
                check["outcome"], check["why"] = "ok_but_wrong", "empty_answer"
            else:
                check["outcome"], check["why"] = ("pass", None) if ok and same >= 0.5 else ("unstable", "value_answers_differently_now")
        elif check["how"] == "browse":
            door = error_category(check["status"], {"why": errors.get(step) or check["error"]})
            check["outcome"], check["why"] = ("blocked", door) if door in ("challenge", "refused") else ("fail", "needs_hands")
        elif not ok:
            door = door_in(read["head"])
            words = error_category(check["status"], {"e": check["error"]})
            said = errors.get(step, "")
            if step == "no_results" and (no_results_in([said] + read["lines"]) or ("answered 404" in said and normal(value) in normal(said))):
                check["outcome"], check["why"] = "false_failure", "no_results_counted_as_error"
            elif door:
                check["outcome"], check["why"] = door
            elif words in ("challenge", "refused", "rate_limited"):
                check["outcome"], check["why"] = "blocked", words
            else:
                check["outcome"], check["why"] = "fail", words
        else:
            check["outcome"], check["why"] = judge_check(step, value, read, own, ok)
        if check["outcome"] == "pass" and step != "no_results" and SUGGESTS.search(str(check.get("path"))):
            check["outcome"], check["why"] = "ok_but_wrong", "suggestions_not_results"
        if step == "replay" and check["outcome"] == "pass" and (check["how"] != "called" or check["route_id"] != checks[0].get("route_id")):
            check["outcome"], check["why"] = "ok_but_wrong" if check["how"] == "learned" else "fail", "replay_was_not_a_call_of_the_same_route"
        if step in ("first", "replay") and check["outcome"] == "pass" and not input_name:
            check["outcome"], check["why"] = "fail", "no_bound_input"

    # Results for the nonsense value may be the site's own fallback (popular items, one product it redirects to): what
    # a site shows whatever it was asked. A second nonsense value tells it apart from a search that matched: the same
    # answer for both is the fallback, and the node handed back what the site serves. A line saying back the word asked
    # differs between the two by its nature, so it counts for nothing either way. Anything else stays wrong: a site that
    # finds something different for each nonsense word (Target) matched them, however loosely.
    check = next((c for c in checks if c["step"] == "no_results"), None)
    if (check and (check.get("outcome"), check.get("why")) == ("ok_but_wrong", "results_for_nonsense") and route
            and not stop and input_name and calls[0] < MAX_CALLS_PER_SITE):
        other = "zq" + nonsense[:1:-1]
        time.sleep(gap)
        status, reply = node.call(route["id"], {input_name: as_sent(case, other)})
        calls[0] += 1
        again = read_answer(reply.get("data")) if reply.get("ok") else None
        first = kept["no_results"][1]
        same = round(overlap(first["lines"], again["lines"]), 2) if again and again["lines"] and first["lines"] else 0.0
        says = again is not None and any(mentions(l, v) for l in first["lines"] + again["lines"] for v in (nonsense, other))
        check["evidence"]["second_nonsense"] = {"value": other, "status": status, "ok": reply.get("ok"), "overlap": same, "says_a_nonsense_word": says}
        if same >= 0.8:
            check["outcome"], check["why"] = "pass", "site_fallback_same_for_any_nonsense"

    # A search whose every real answer was a list of records, answering the nonsense value with no list at all (a
    # cursor, a link to look elsewhere, the request said back), found nothing for it: the list is what it finds, and
    # there is none. Kubernetes' search provider answers that way.
    lists = [c for c in checks if c["step"] in ("first", "replay", "call_unrelated") and c.get("outcome") == "pass"]
    if lists and all((c.get("evidence") or {}).get("kind") == "records" for c in lists):
        for check in checks:
            if check["step"] == "no_results" and (check.get("outcome"), check.get("why")) == ("ok_but_wrong", "results_for_nonsense") and (check.get("evidence") or {}).get("kind") == "object":
                check["outcome"], check["why"] = "pass", "no_records_where_the_others_had_them"

    # Nothing found means something only beside a search that finds things: a page blank for every value says no
    # more for the nonsense value than for the rest.
    real = [c for c in checks if c["step"] in ("first", "replay", "call_unrelated")]
    if not any(c.get("outcome") == "pass" for c in real):
        for check in checks:
            if check["step"] == "no_results" and check.get("outcome") == "pass":
                check["outcome"], check["why"] = "ok_but_wrong", "no_real_answer_to_compare"

    for check in checks:
        check["step"] = prefix + check["step"]
    # What a warm call cost, beside what the same page costs in a browser: the Eden report's whole first finding was
    # that learned routes bought no time. Warm means a call of the stored route (a `do` that found it, or a `call`),
    # never the learn that made it.
    warm_checks = [c for c in checks if c["step"].removeprefix(prefix) in ("call_unrelated", "no_results", "recheck") or (c["step"].removeprefix(prefix) in ("first", "replay") and c.get("how") == "called")]
    warm = [c["ms"] for c in warm_checks if isinstance(c.get("ms"), int)]
    browser_ms = browser_seconds(browser_program, url_for(case, values[0])) if browser_program and warm else None
    site_result.update({
        "checks": checks, "calls": calls[0], "stopped": stop, "retried_timeout": retried, "paid_usdc": sum(c["paid_usdc"] or 0 for c in checks),
        "vary": case.get("vary"),
        "warm_steps": [c["step"] for c in warm_checks],
        "warm_ms": warm, "warm_median_ms": median(warm), "browser_ms": browser_ms, "faster_than_browser": beats_browser(warm, browser_ms),
        "chrome_before": chrome_before, "chrome_after": files.chrome_left(),
    })
    if samples:
        keep_samples(samples, site, prefix, kept, compared)
    return site_result


def keep_samples(samples, site, prefix, kept, compared):
    """A site's answers for the person reading them: their own lines, short, kept outside the repository."""
    root = Path(samples).resolve()
    if HERE.parent.parent == root or HERE.parent.parent in root.parents:
        raise SystemExit("samples hold answer text: keep them outside the repository")
    root.mkdir(parents=True, exist_ok=True)
    out = {}
    for step, (value, read) in kept.items():
        own = compared.get(step, {}).get("_own", read["lines"])
        out[step] = {"value": value, "kind": read["kind"], "head": read["head"][:300], "own": "\n".join(own)[:SAMPLE_CHARS]}
    (root / f"{site}{'.' + prefix.strip('_') if prefix else ''}.json").write_text(json.dumps(out, ensure_ascii=False, indent=1))


def load(path, empty):
    file = Path(path)
    return json.loads(file.read_text()) if file.exists() else empty


def save(path, doc):
    Path(path).write_text(json.dumps(doc, ensure_ascii=False, indent=1) + "\n")


def digest(site):
    """A site's checks, for the person reading the run."""
    print(f"\n== {site['site']} [{site['phase']}] input={site.get('bound_input')} first_party={site.get('route_first_party')} calls={site['calls']} stopped={site['stopped']}")
    speed = f" warm={site.get('warm_median_ms')}ms browser={site.get('browser_ms')}ms faster={site.get('faster_than_browser')}" if site.get("warm_ms") is not None else ""
    page = " page_route" if site.get("route_is_page") else " data_route" if site.get("route_is_page") is not None else ""
    left = "" if site.get("chrome_before") is None else f" chrome={site.get('chrome_before')}->{site.get('chrome_after')}"
    print(f"  route:{page}{speed}{left} vary={site.get('vary')}")
    for c in site["checks"]:
        e = c.get("evidence") or {}
        took = f" {c['ms']}ms" if isinstance(c.get("ms"), int) else ""
        print(f"  {c['step']:<14} {str(c.get('outcome')):<13} how={c['how']} ok={c['result_ok']} st={c['status']} {c.get('method')} {str(c.get('path'))[:60]} why={c.get('why')} err={c.get('error')}{took}")
        print(f"      {e.get('kind')} count={e.get('count')} own={e.get('own_lines')} hits={e.get('hits')} none_words={e.get('no_results_words')} overlap={e.get('overlap_with_first')} titles={e.get('titles')}")
    links = site.get("links") or {}
    if links:
        print(f"  links {links.get('outcome')} status={links.get('status')} routes={links.get('routes')} added={links.get('activity_added')}/{links.get('calls_added')}/{links.get('browsers_added')} sound={links.get('sound_forms')} not_refused={links.get('malformed_not_refused')}")


def command_sample(args):
    sites = json.loads((HERE / "sites.json").read_text())["sites"]
    reserved = {d["domain"] for d in json.loads((HERE / "future-targets.json").read_text())["domains"]} | {"twitter.com"}
    picked = pick_sample(sites, tested_domains(HERE / "mcp-runs"), reserved, args.seed, args.per_category)
    for site in picked:
        print(f"{site['category']:<22} {site['domain']:<24} {site['market']:<7} {site['tranco_rank']}")
    print(len(picked), "sites;", dict(Counter(s["market"] for s in picked)))


def command_run(args):
    doc = load(args.out, {"schema_version": 2, "seed": args.seed, "nonsense": nonsense_value(args.seed), "sites": [], "judgments": [], "odd_links": None})
    cases = {c["site"]: c for c in json.loads(Path(args.cases).read_text())["cases"]}
    wanted = args.sites.split(",")
    if len(wanted) > MAX_BATCH:
        raise SystemExit(f"a batch is at most {MAX_BATCH} sites")
    node = Node(args.node, Path(args.token_file).read_text().strip())
    files = Files(args.node_home, args.node_log, args.guard_log)
    if doc.get("odd_links") is None:
        doc["odd_links"] = check_odd_links(node)
    for n, name in enumerate(wanted):
        site = run_site(node, cases[name], doc["nonsense"], files, args.samples, args.after_judge, args.gap, browser_program(args))
        doc["sites"].append(site)
        save(args.out, doc)
        site["links"] = check_links(node, cases[name].get("registrable", name), files)
        save(args.out, doc)
        digest(site)
        if n + 1 < len(wanted):
            time.sleep(args.site_gap)


def browser_program(args):
    """The browser the run times warm calls against. `auto` (the default) is the agent-browser this repo builds, when
    it is built; `none` skips the baseline, which records no comparison rather than a pass."""
    value = getattr(args, "browser_program", None) or "auto"
    if value == "auto":
        return default_browser_program()
    return None if value in ("none", "") else value


def command_judge(args):
    doc = load(args.out, None)
    done = sum(j["site"] == args.site and j.get("status") == 200 for j in doc["judgments"])
    if done >= MAX_JUDGMENTS:
        raise SystemExit(f"{args.site} has had {done} judgments: that is the limit, record what it is")
    node = Node(args.node, Path(args.token_file).read_text().strip())
    body = {"verdict": args.verdict}
    for key in ("url", "why", "what"):
        if getattr(args, key):
            body[key] = getattr(args, key)
    if args.fields:
        body["fields"] = args.fields.split(",")
    status, reply = node.judge(args.route, body)
    doc["judgments"].append({"site": args.site, "route_id": args.route, "verdict": args.verdict, "url": strip_query(args.url or ""), "why": args.why, "what": args.what, "fields": body.get("fields"), "status": status})
    save(args.out, doc)
    print(status, json.dumps(reply, ensure_ascii=False)[:400])


def final_site(entries, judgments, reads):
    """One site's record: its passes in order, what the rule suggests, and what the reader called it."""
    checks = [c for e in entries for c in e["checks"]]
    last = [dict(c, step=c["step"].removeprefix("after_judge_")) for c in entries[-1]["checks"]]
    retried = any(e["retried_timeout"] for e in entries)
    suggested = judge_site(last, retried, judgments)
    read = reads.get(entries[0]["site"], {})
    head = {k: entries[0].get(k) for k in ("site", "goal", "url", "values", "category", "market", "retest", "url_source", "phase", "bound_input", "route_first_party", "route_is_page", "vary", "warm_median_ms", "browser_ms", "faster_than_browser", "chrome_before", "chrome_after")}
    return dict(
        head,
        checks=checks,
        calls=sum(e["calls"] for e in entries),
        judgments=judgments,
        paid_usdc=sum(e["paid_usdc"] for e in entries),
        links=entries[-1].get("links"),
        suggested=suggested,
        classification=read.get("classification", suggested),
        read_differs=read.get("classification", suggested) != suggested,
        note=read.get("note"),
    )


def build_report(doc, reads):
    by_site = defaultdict(list)
    for entry in doc["sites"]:
        by_site[entry["site"]].append(entry)
    judged = Counter(j["site"] for j in doc["judgments"] if j.get("status") == 200 and (j["verdict"] == "wrong" or j.get("fields")))
    sites = [final_site(entries, judged[name], reads) for name, entries in by_site.items()]
    counts = Counter(s["classification"] for s in sites)
    # What the Eden report asked for, counted across the run: do warm calls beat a browser, how many stored routes are
    # the page rather than a data call, and how many browsers the run left running.
    faster = [s for s in sites if s.get("faster_than_browser") is not None]
    return {
        "sites": sites,
        "judgments": doc["judgments"],
        "odd_links": doc["odd_links"],
        "counts": {k: counts[k] for k in SITE_OUTCOMES if counts[k]},
        "checks_total": sum(len(s["checks"]) for s in sites),
        "calls_total": sum(s["calls"] for s in sites),
        "paid_usdc_total": sum(s["paid_usdc"] for s in sites),
        "read_differs": sum(s["read_differs"] for s in sites),
        "speed": {"measured": len(faster), "faster": sum(1 for s in faster if s["faster_than_browser"]), "slower": sum(1 for s in faster if not s["faster_than_browser"])},
        "page_routes": sum(1 for s in sites if s.get("route_is_page")),
        "routes_stored": sum(1 for s in sites if s.get("route_is_page") is not None),
        "browsers_left": sum(max(0, (s.get("chrome_after") or 0) - (s.get("chrome_before") or 0)) for s in sites if s.get("chrome_before") is not None),
    }


def problems(report):
    """What a report must never say: an outcome off the list, a pass on an answer that was wrong, a count that doesn't
    add up, money spent, or anything longer than a short sample."""
    found = []
    for site in report["sites"]:
        if site["classification"] not in SITE_OUTCOMES:
            found.append(f"{site['site']}: {site['classification']} isn't an outcome")
        if site["classification"] in PASSES and site["suggested"] not in PASSES and not site.get("note"):
            found.append(f"{site['site']}: read as a pass against the rule with no reason given")
        if site["paid_usdc"]:
            found.append(f"{site['site']}: paid {site['paid_usdc']}")
        if site.get("faster_than_browser") is not None and not site.get("browser_ms"):
            found.append(f"{site['site']}: says faster than a browser with no browser time")
        for check in site["checks"]:
            if check.get("outcome") and check["outcome"] not in CHECK_OUTCOMES:
                found.append(f"{site['site']}: check outcome {check['outcome']}")
            if any(len(t) > SHORT for t in (check.get("evidence") or {}).get("titles", [])):
                found.append(f"{site['site']}: a title over {SHORT} characters")
            if any(AN_ADDRESS.search(t) for t in (check.get("evidence") or {}).get("titles", [])):
                found.append(f"{site['site']}: an address in a title")
            if "?" in str(check.get("url", "")):
                found.append(f"{site['site']}: a query string in a url")
    if sum(report["counts"].values()) != len(report["sites"]):
        found.append("the counts don't add up to the sites")
    return found


def command_report(args):
    doc = load(args.out, None)
    reads = load(args.reads, {}) if args.reads else {}
    report = build_report(doc, reads)
    report = {"schema_version": 2, "batch": args.batch, "node_version": args.node_version, "seed": doc.get("seed"), "nonsense": doc.get("nonsense"), "scope": "public read-only search; no login, no writes, no challenge solved", "excluded": "no credentials, cookies, session IDs or response bodies; up to three short titles per check", **report}
    found = problems(report)
    if found:
        raise SystemExit("\n".join(found))
    save(args.result, report)
    print(json.dumps({k: report[k] for k in ("counts", "checks_total", "calls_total", "paid_usdc_total", "read_differs", "speed", "page_routes", "routes_stored", "browsers_left")}, indent=1))
    if report["browsers_left"]:
        print(f"the run left {report['browsers_left']} browser process(es) running")


def compare_to_baseline(baseline, entries):
    """How a run stands against the checks each site passed: `baseline` is {site: [steps]}. A check that passed and now
    answers wrong has regressed. A wall or a site down is no fault of a build and no proof of one, so it says nothing, and
    a wall anywhere says nothing of the whole site: what follows a refused first ask follows from the refusal. A live list
    that answers a value differently on the recheck (`unstable`) is the site moving on, not the route going wrong.
    Check by check, since a site's own verdict in a run that was read may be a person's, and this run has only the rule."""
    latest = {e["site"]: e for e in entries}
    cant_tell = ("blocked", "requires_account", "not_applicable", "not_tested", "unstable")
    walled = ("blocked", "requires_account")
    out = {"passed": [], "regressed": [], "cant_tell": []}
    for site, steps in baseline.items():
        final = {c["step"]: c.get("outcome", "not_tested") for c in (latest.get(site) or {}).get("checks", [])}
        now = {step: final.get(step, "not_tested") for step in steps}
        wrong = {step: o for step, o in now.items() if o != "pass" and o not in cant_tell}
        wall = next((o for o in final.values() if o in walled), None)
        if wall:
            out["cant_tell"].append({"site": site, "outcome": wall})
        elif wrong:
            out["regressed"].append({"site": site, "outcome": ", ".join(f"{step}: {o}" for step, o in wrong.items())})
        elif all(o == "pass" for o in now.values()):
            out["passed"].append({"site": site, "outcome": "pass"})
        else:
            out["cant_tell"].append({"site": site, "outcome": next(o for o in now.values() if o != "pass")})
    return out


def comparison_text(result):
    total = sum(len(v) for v in result.values())
    lines = [f"**Read regression: {len(result['passed'])} of {total} sites still pass their checks, {len(result['regressed'])} regressed, {len(result['cant_tell'])} couldn't be told.**", ""]
    lines += [f"- regressed: {r['site']} ({r['outcome']})" for r in result["regressed"]]
    lines += [f"- couldn't tell: {r['site']} ({r['outcome']})" for r in result["cant_tell"]]
    return "\n".join(lines) + "\n"


def command_compare(args):
    baseline = json.loads(Path(args.baseline).read_text())["sites"]
    result = compare_to_baseline(baseline, load(args.out, {"sites": []})["sites"])
    text = comparison_text(result)
    print(text)
    if args.summary:
        Path(args.summary).write_text(text)
    return 1 if result["regressed"] else 0


# What binds a call to the browser, read from what the run saw of its site: a challenge or a denial is a door, a login
# wall wants a person. Anything else that still needed a browser is not yet placed. A line that says so itself wins.
BOUND_BY = ("person", "entropy", "door", "unplaced")
# The outcomes of a site whose answers were right: only its calls count as answered. A no-results answer the node
# counted as an error is still a right answer.
RIGHT = ("pass", "pass_after_retry", "pass_after_judge", "pass_after_hands", "false_failure")


def outcome_of(site, outcomes):
    """What the run decided of the site a call went to. A route's site is a host of the site the run names
    (`www.shop.example`, `api.shop.example` for `shop.example`), so the longest name it sits at or under decides."""
    site = (site or "").lower()
    under = [name for name in outcomes if site == name or site.endswith("." + name)]
    return outcomes[max(under, key=len)] if under else None


def bound_by(line, outcome):
    said = line.get("bound_by")
    if said in BOUND_BY:
        return said
    return {"blocked": "door", "requires_account": "person"}.get(outcome, "unplaced")


def census(lines, outcomes=None, routes=None):
    """Counts a run's calls by the highest rung each reached (made.jsonl: one line per call, `learn.rung`), and how
    many answered with no browser process: coverage without a browser is browserless_answered / calls. `outcomes`
    maps a site to what the run decided of it, and `routes` a route to the same for the site whose checks called it;
    only a call of a site whose answers the run found right answered, whatever the call said of itself. The route
    decides first: a site that sends its visitors to another host (a country's own) is still the site the run
    asked. A call the run says nothing of, by route or by site, is taken at its word."""
    outcomes = outcomes or {}
    routes = routes or {}
    by_rung = {str(r): 0 for r in range(6)}
    answered = browserless_answered = model_calls = 0
    browser_calls = []
    for line in lines:
        rung = line["rung"]
        if not isinstance(rung, int) or not 0 <= rung <= 5:
            raise ValueError(f"a call's rung is 0 to 5, not {rung!r}")
        outcome = routes.get(line.get("route")) or outcome_of(line.get("site"), outcomes)
        ok = bool(line.get("ok")) and (outcome is None or outcome in RIGHT)
        by_rung[str(rung)] += 1
        answered += ok
        model_calls += int(line.get("model_requests", 0))
        if rung <= 3:
            browserless_answered += ok
        else:
            browser_calls.append({"case": line.get("site"), "route": line.get("route"), "rung": rung, "ok": ok, "bound_by": bound_by(line, outcome)})
    return {
        "calls": len(lines),
        "answered": answered,
        "browserless_answered": browserless_answered,
        "by_rung": by_rung,
        "browser_calls": browser_calls,
        "model_calls": model_calls,
    }


def made_lines(home):
    path = Path(home) / "made.jsonl"
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text().splitlines() if line.strip()]


def command_census(args):
    """One census over one run or several: each scratch node's calls, and what each run decided of its sites."""
    lines = [line for home in args.node_home for line in made_lines(home)]
    if not lines:
        print(f"no calls in {', '.join(str(Path(h) / 'made.jsonl') for h in args.node_home)}", file=sys.stderr)
        return 1
    outcomes, routes = {}, {}
    for out in args.out or []:
        for s in load(out, {"sites": []})["sites"]:
            outcomes[s["site"]] = judge_site(s.get("checks", []), retried=bool(s.get("retried_timeout")))
            for check in s.get("checks", []):
                if check.get("route_id"):
                    routes[check["route_id"]] = outcomes[s["site"]]
    result = census(lines, outcomes, routes)
    result["from"] = {"node_home": [str(h) for h in args.node_home], "run": args.out, "commit": args.commit}
    result["sites"] = outcomes
    Path(args.census).write_text(json.dumps(result, indent=1) + "\n")
    share = result["browserless_answered"] / result["calls"]
    print(f"{result['calls']} calls, {result['browserless_answered']} answered with no browser ({share:.1%}); by rung {result['by_rung']}")
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)

    def node_args(p):
        p.add_argument("--node", default="http://127.0.0.1:17810")
        p.add_argument("--token-file", required=True)
        p.add_argument("--out", required=True)

    sample = commands.add_parser("sample")
    sample.add_argument("--seed", required=True)
    sample.add_argument("--per-category", type=int, default=3)
    sample.set_defaults(func=command_sample)

    run = commands.add_parser("run")
    node_args(run)
    run.add_argument("--cases", required=True)
    run.add_argument("--sites", required=True)
    run.add_argument("--seed", required=True)
    run.add_argument("--samples")
    run.add_argument("--after-judge", action="store_true")
    run.add_argument("--node-home")
    run.add_argument("--node-log")
    run.add_argument("--guard-log")
    run.add_argument("--browser-program", default="auto", help="what warm calls are timed against: auto (the built agent-browser), a path, or none")
    run.add_argument("--gap", type=float, default=GAP_SECS)
    run.add_argument("--site-gap", type=float, default=SITE_GAP_SECS)
    run.set_defaults(func=command_run)

    judge = commands.add_parser("judge")
    node_args(judge)
    judge.add_argument("--site", required=True)
    judge.add_argument("--route", required=True)
    judge.add_argument("--verdict", required=True, choices=("right", "wrong"))
    judge.add_argument("--url")
    judge.add_argument("--why")
    judge.add_argument("--what")
    judge.add_argument("--fields")
    judge.set_defaults(func=command_judge)

    report = commands.add_parser("report")
    report.add_argument("--out", required=True)
    report.add_argument("--reads")
    report.add_argument("--batch", required=True)
    report.add_argument("--node-version", required=True)
    report.add_argument("--result", required=True)
    report.set_defaults(func=command_report)

    compared = commands.add_parser("compare")
    compared.add_argument("--baseline", default=str(HERE / "regression.json"))
    compared.add_argument("--out", required=True)
    compared.add_argument("--summary")
    compared.set_defaults(func=command_compare)

    counted = commands.add_parser("census")
    counted.add_argument("--node-home", required=True, action="append", help="a scratch node's home: its made.jsonl is what is counted (repeat for several runs)")
    counted.add_argument("--out", action="append", help="a run's results, so only the calls of sites it found right count as answered (repeat for several runs)")
    counted.add_argument("--commit", help="the commit the node was built from")
    counted.add_argument("--census", required=True, help="where the counts are written")
    counted.set_defaults(func=command_census)

    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
