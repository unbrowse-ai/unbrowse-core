#!/usr/bin/env python3
"""Contract-Graph bench generator and DAG runner for top-1000.json (UNB-307).

Models every site in `test-banks/popular-sites/top-1000.json` as a 2-node Contract Graph DAG:

    top1k-<slug>-cold  (execution: walks site on scratch node, learns route, writes evidence)
         │
         ├── requires + uses_evidence_from ──▶ top1k-<slug>-warm  (behavioral: browserless replay)

Subcommands:
  init     Generate `.contracts/regressions/top1k-<slug>-{cold,warm}.json` + `bench-config.json`.
  exec     Execute one contract (invoked by `contract.py check`, `contract.py event`, or `run`).
  run      Execute the contract DAG in parallel across a bounded pool of shared scratch nodes,
           automatically blocking `<slug>-warm` whenever `<slug>-cold` fails or hits a wall
           (spending zero warm model tokens) and writing `contract-graph` check-results + logs.
  score    Summarize contract statuses, quarantined walls, warm calls saved, and costs.
  cleanup  Terminate and remove any leftover ephemeral per-site scratch nodes.

Standard library only (reuses `run_gate.py` for prompts, MCP wiring, and judging).
"""
from __future__ import annotations

import argparse
import concurrent.futures as cf
from datetime import datetime, timezone
import glob
import hashlib
import json
import os
from pathlib import Path
import re
import resource
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import types
import urllib.request

GATE_DIR = Path(__file__).resolve().parent
REPO_ROOT = GATE_DIR.parents[1]
DEFAULT_BANK = REPO_ROOT / "test-banks" / "popular-sites" / "top-1000.json"
DEFAULT_REGISTER_BANK = GATE_DIR / "bank.json"

# High-risk payment, financial, cloud-admin, primary-IDP, and adult domains excluded by default
# when `--auth-mode login` runs automated signed-in reads against a user's live vault.
DEFAULT_SENSITIVE_SITES = frozenset({
    "amazon.co.jp", "amazon.co.uk", "amazon.com", "apple.com", "auth0.com", "binance.com",
    "cloudflare.com", "datadoghq.com", "digitalocean.com", "ebay.com", "godaddy.com",
    "gofundme.com", "google.com", "hostgator.com", "icloud.com", "linode.com", "live.com",
    "microsoft.com", "namecheap.com", "oracle.com", "patreon.com", "paypal.com", "pornhub.com",
    "sentry.io", "shopify.com", "stripe.com", "taobao.com", "tesla.com", "twilio.com",
    "walmart.com", "wise.com",
})

if str(GATE_DIR) not in sys.path:
    sys.path.insert(0, str(GATE_DIR))

import run_gate  # noqa: E402

_PORT_LOCK = threading.Lock()
_NEXT_PORT: dict[int, int] = {}

# The contract that holds every pass: a site whose cold and warm both passed joins `pass-floor.json` and never leaves it.
RATCHET = "top1k-pass-ratchet"
FLOOR_FILE = "pass-floor.json"
PROVIDER_BLOCKED = "PROVIDER_BLOCKED"
PROVIDER_BLOCKED_EXIT = 4

# The gate kinds a captcha solver answers: a bot check. A sign-in, paywall or geo wall is not the solver's.
SOLVER_WALL_KINDS = frozenset({"bot", "captcha"})

# The owner's captcha-solver account (createTask/getTaskResult protocol, `unbrowse-node/app/src/solver.rs`), read from
# the macOS Keychain at run time and handed to each node in its environment, never written into the bench.
SOLVER_KEYCHAIN_SERVICE = "unbrowse-2captcha"
SOLVER_KEYCHAIN_ACCOUNT = "api"
SOLVER_URL = "https://api.2captcha.com"


def solver_env(cfg: dict) -> dict[str, str]:
    """The environment that gives a node its captcha solver (`UNBROWSE_CAPTCHA_SOLVER`, "<url>|<key>"), by the bench's
    `solver` setting: `keychain` reads the owner's key from the Keychain, `env` passes the caller's own on, `node`
    leaves it to the live node's own configuration, `none` gives none. Empty when the source holds no key."""
    mode = cfg.get("solver") or "none"
    if mode == "env":
        value = os.environ.get("UNBROWSE_CAPTCHA_SOLVER", "").strip()
        return {"UNBROWSE_CAPTCHA_SOLVER": value} if "|" in value else {}
    if mode != "keychain":
        return {}
    try:
        out = subprocess.run(
            ["security", "find-generic-password", "-s", cfg.get("solver_service") or SOLVER_KEYCHAIN_SERVICE,
             "-a", cfg.get("solver_account") or SOLVER_KEYCHAIN_ACCOUNT, "-w"],
            capture_output=True, text=True, timeout=20,
        )
    except (OSError, subprocess.TimeoutExpired):
        return {}
    key = out.stdout.strip() if out.returncode == 0 else ""
    if not key:
        return {}
    return {"UNBROWSE_CAPTCHA_SOLVER": f"{cfg.get('solver_url') or SOLVER_URL}|{key}"}


def solver_ready(cfg: dict) -> bool:
    """Whether the node a task runs on has a captcha solver: one the bench hands it, or the live node's own."""
    return (cfg.get("solver") == "node") or bool(solver_env(cfg))


def solve_tried(res: dict) -> bool:
    """Whether the agent asked the node's solver (`unbrowse_challenge` `solve`), read from the task's own trace."""
    for step in res.get("trace") or []:
        tool = str(step.get("tool") or "")
        if tool.endswith("unbrowse_challenge") and (step.get("input") or {}).get("action") == "solve":
            return True
    return False


def solver_unsupported(res: dict) -> bool:
    """Whether the node's solver said the page holds no check it answers (a wall of a kind the solver doesn't speak yet,
    such as a slider with no widget key): an engine gap to count apart, not a solver the bench failed to use."""
    for step in res.get("trace") or []:
        if str(step.get("tool") or "").endswith("unbrowse_challenge") and "no check the solver answers" in str(step.get("result") or ""):
            return True
    return False


def routes_on_node(mcp_path: str, site: str, wait_s: float = 45.0, every: float = 5.0,
                   *, exclude: set[str] | None = None) -> list[str] | None:
    """The routes the node behind `mcp_path` holds for `site`, by its own listing (`unbrowse_search`, `GET /v1/routes`):
    one whose goal is the bench's on that site (`On <site>, …`, whatever host answers it), or whose site is it. Asked
    again every `every` seconds up to `wait_s`, for a learn the agent's closing of the browser started after its
    answer. Exclude routes already seen before the task. An unreadable listing is different from an empty one."""
    try:
        env = json.loads(Path(mcp_path).read_text())["mcpServers"]["unbrowse"]["env"]
        node, token = env["UNBROWSE_NODE"].rstrip("/"), env["UNBROWSE_AGENT_TOKEN"]
    except (OSError, ValueError, KeyError, TypeError):
        return None
    deadline = time.monotonic() + wait_s
    excluded = exclude or set()
    while True:
        found = None
        try:
            # An empty query lists local routes only.
            req = urllib.request.Request(f"{node}/v1/routes", headers={"authorization": f"Bearer {token}"})
            with urllib.request.urlopen(req, timeout=15) as resp:
                listing = json.load(resp)
            if isinstance(listing, dict) and isinstance(listing.get("routes"), list):
                found = []
                for route in listing["routes"]:
                    if not isinstance(route, dict) or route.get("remote"):
                        continue
                    route_id = route.get("id")
                    what = str(route.get("what") or "")
                    own = str(route.get("site") or "").lower()
                    if isinstance(route_id, str) and route_id and route_id not in excluded:
                        if what.startswith(f"On {site},") or own == site or own.endswith("." + site):
                            found.append(route_id)
        except (OSError, ValueError):
            pass
        if found or time.monotonic() >= deadline:
            return found
        time.sleep(every)


def held_to_the_site(twin: dict, res: dict, site_read, judge) -> dict:
    """A nonsense twin's result, held to what the site itself shows for the word: the gate's `none:` rule says the
    right answer serves nothing, but a site whose own search shows records for any word (a vector search, fallback
    picks) answers the word with records, and a route that serves those is the site's answer, not the route's echo.
    So where the twin served records, the site is asked for the same word in its own page (`site_read`, a cold read
    with its browser). A passing reference read made directly through the browser can supply records for the model to
    judge the twin against. The first verdict stands when the reference fails, replays a route, or supplies no records."""
    answer = res.get("answer") if isinstance(res.get("answer"), dict) else {}
    if res.get("outcome") != "confidently_wrong" or not answer.get("items"):
        return res
    site_task = {k: v for k, v in twin.items() if k != "after"}
    query = twin.get("value", "")
    site_task.update(
        id=twin["id"] + "-site", phase="cold", site_reference=True,
        task=f'Search the site for "{query}". List only the titles of up to five results that the site '
             'shows for that query, in its order. If the site shows no results, report the evidence.',
        check=f'count>=1:result the site itself shows for "{query}", each with its name or title',
    )
    said = site_read(site_task) or {}
    if said.get("outcome") != "right" or not said.get("browsed"):
        return res
    for call in said.get("trace") or []:
        tool = call.get("tool") or ""
        if run_gate.is_unbrowse_tool(tool) and not tool.endswith("unbrowse_browse"):
            return res
    shown = (said.get("answer") or {}).get("items") or [] if isinstance(said.get("answer"), dict) else []
    res["site_said"] = shown
    if not shown:
        return res
    check = "site:" + json.dumps(shown, ensure_ascii=False)
    verdict = judge(dict(twin, check=check), res)
    if verdict:
        res["outcome"] = run_gate.judged_outcome(res, verdict, {})
        res["check"] = check
    return res


def closed_with_its_goal(res: dict) -> bool:
    """Whether the agent closed the node's browser saying its goal: the close that starts a learn after the answer."""
    for step in res.get("trace") or []:
        args = step.get("input") or {}
        if str(step.get("tool") or "").endswith("unbrowse_browse") and args.get("do") == ["close"] and args.get("goal"):
            return True
    return False


def contract_graph_script() -> Path | None:
    """The drive-contract plugin's `contract.py`: `DRIVE_CONTRACT_SCRIPTS`, else where the plugin is installed."""
    candidates = [os.environ.get("DRIVE_CONTRACT_SCRIPTS", "")]
    candidates += [str(Path.home() / p) for p in (
        "work/contract-graph/plugins/drive-contract/scripts",
        ".gemini/config/plugins/drive-contract/scripts",
    )]
    for directory in candidates:
        if directory and (Path(directory) / "contract.py").is_file():
            return Path(directory) / "contract.py"
    return None


def contract_graph_module(name: str):
    """One of contract-graph's own modules (`regressions`, `gates`), so the bench records what `contract.py check`
    records, read and written the same way. `None` when the plugin is not installed."""
    script = contract_graph_script()
    if script is None:
        return None
    directory = str(script.parent)
    if directory not in sys.path:
        sys.path.append(directory)
    import importlib
    try:
        return importlib.import_module(name)
    except ImportError:
        return None

READ_COLD_INPUTS = [
    "unbrowse-node/crates/learn/src/page.rs",
    "unbrowse-node/app/src/browse.rs",
    "unbrowse-node/app/src/learn.rs",
]
SEARCH_COLD_INPUTS = [
    "unbrowse-node/crates/learn/src/fields.rs",
    "unbrowse-node/crates/learn/src/page.rs",
    "unbrowse-node/app/src/browse.rs",
    "unbrowse-node/app/src/learn.rs",
]
WARM_INPUTS = [
    "unbrowse-node/crates/learn/src/fields.rs",
    "unbrowse-node/crates/learn/src/page.rs",
    "unbrowse-node/app/src/run.rs",
    "unbrowse-node/app/src/browse.rs",
]


def _utc_now() -> str:
    return datetime.now(timezone.utc).isoformat()


def _raise_nofile(target: int = 16_384) -> None:
    try:
        soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
        for want in (target, 10_240, 4_096):
            goal = want if hard == resource.RLIM_INFINITY else min(want, hard)
            if soft >= goal:
                return
            try:
                resource.setrlimit(resource.RLIMIT_NOFILE, (goal, hard))
                return
            except (OSError, ValueError):
                continue
    except (OSError, ValueError):
        pass


TWIN_SUFFIXES = ("#warm", "#none", "#again")
# The value a nonsense twin searches for: a word no site has results for (the gate's own bank uses it too).
NONSENSE_VALUE = "zzqxvkwj"


def site_of_task(task_id: str) -> str:
    """The site a bench task is on: its id without the bank's prefix or a twin's suffix."""
    site = task_id.replace("top1k:", "")
    for suffix in TWIN_SUFFIXES:
        site = site.replace(suffix, "")
    return site.split("@", 1)[0]


def twin_phase(task: dict) -> str:
    """cold, warm (the second value), again (the third) or none (the nonsense value): which contract of its chain a
    task is."""
    if not task.get("after"):
        return "cold"
    if task["id"].endswith("#none"):
        return "none"
    return "again" if task["id"].endswith("#again") else "warm"


def contract_of(task: dict, slug: str) -> str:
    """The contract a task is: `<slug>-<phase>` for the site's own task and its twins, `<slug>-<action>-<phase>` for
    one of the site's further actions (`with_more_actions`)."""
    action = task.get("action")
    return f"{slug}-{action}-{twin_phase(task)}" if action else f"{slug}-{twin_phase(task)}"


def site_slug(site: str, used: set[str]) -> str:
    """Turn a domain into a unique contract-graph-valid slug (`[a-z0-9][a-z0-9_-]*`)."""
    raw = re.sub(r"[^a-z0-9]+", "-", site.lower()).strip("-")
    if not raw:
        raw = "site"
    base = f"top1k-{raw}"
    if base not in used:
        used.add(base)
        return base
    suffix = hashlib.sha256(site.encode("utf-8")).hexdigest()[:6]
    cand = f"{base}-{suffix}"
    used.add(cand)
    return cand


def definition_digest(defn: dict, name: str = "bench") -> str:
    """contract-graph's own digest of a definition (`regressions.definition_digest` on what `regressions` parses), so the
    runner's check-results are the ones `contract.py check` writes; a copy of it only when the plugin is absent."""
    regressions = contract_graph_module("regressions")
    if regressions is not None:
        return regressions.definition_digest(regressions.parse_contract(name, defn))
    payload: list = [defn["claim"], defn["test"], defn.get("requires", [])]
    uses = defn.get("uses_evidence_from", [])
    inputs = defn.get("inputs", [])
    cache = defn.get("cache", False)
    if uses or inputs or cache:
        payload.extend((uses, inputs, cache))
    if defn.get("on"):
        payload.append({"on": defn["on"]})
    if "verifier_inputs" in defn:
        payload.append({"verifier_inputs": defn["verifier_inputs"]})
    if "repair" in defn:
        payload.append({"repair": defn["repair"]})
    return hashlib.sha256(json.dumps(payload).encode("utf-8")).hexdigest()


def find_node25(explicit: str | None = None) -> str:
    probe = (
        'if(!process.permission||process.permission.has("child")||'
        'process.getBuiltinModule("node:sqlite"))process.exit(1);'
        'var d=function(e){process.exit(e&&e.code==="ERR_ACCESS_DENIED"?0:1)};'
        'try{require("net").connect(9,"127.0.0.1").on("error",d).on("connect",function(){process.exit(1)})}catch(e){d(e)}'
    )
    cands: list[str] = []
    for c in (explicit, os.environ.get("SIGNING_PROGRAM"), shutil.which("node")):
        if c:
            cands.append(c)
    cands.extend(sorted(glob.glob(str(Path.home() / ".nvm/versions/node/v*/bin/node")), reverse=True))
    cands.extend(["/opt/homebrew/bin/node", "/usr/local/bin/node"])
    seen: set[str] = set()
    for c in cands:
        if c in seen or not os.access(c, os.X_OK):
            continue
        seen.add(c)
        r = subprocess.run([c, "--permission", "--no-experimental-sqlite", "-e", probe], capture_output=True)
        if r.returncode == 0:
            return c
    raise RuntimeError("No Node 25+ runtime found for scratch-node.sh (pass --signing-program)")


def alloc_port_pair(port_base: int = 18400) -> int:
    """Reserve a free `(port, port+1)` pair clear of the owner's node (7787/7788)."""
    with _PORT_LOCK:
        start = _NEXT_PORT.get(port_base, port_base)
        for p in range(start, port_base + 1200, 2):
            if p in (7786, 7787, 7788) or (p + 1) in (7787, 7788):
                continue
            ok = True
            for q in (p, p + 1):
                s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
                try:
                    s.bind(("127.0.0.1", q))
                except OSError:
                    ok = False
                finally:
                    s.close()
            if ok:
                _NEXT_PORT[port_base] = p + 2
                return p
        raise RuntimeError(f"No free port pair starting at {port_base}")


def _parse_scratch_output(stdout: str) -> dict[str, str]:
    info: dict[str, str] = {}
    for line in stdout.splitlines():
        if "=" in line:
            k, v = line.split("=", 1)
            k = k.strip()
            if k in ("NODE_URL", "NODE_TOKEN", "NODE_PID_FILE", "HOME", "ANVIL_PID"):
                info[k] = v.strip()
    return info


def start_scratch_node(cfg: dict, port: int, tag: str) -> dict:
    """Start a fresh scratch unbrowse-node via `scratch-node.sh` and write its MCP config."""
    _raise_nofile()
    scratch_root = Path(cfg.get("scratch_root") or "/tmp")
    scratch_dir = Path(tempfile.mkdtemp(prefix=f"ubcg-{tag}-", dir=str(scratch_root)))
    home_dir = scratch_dir / "home"
    home_dir.mkdir(parents=True, exist_ok=True)
    foundry = Path.home() / ".foundry"
    if foundry.exists():
        link = home_dir / ".foundry"
        if not link.exists():
            try:
                link.symlink_to(foundry)
            except OSError:
                pass

    repo_root = Path(cfg["repo_root"])
    scratch_script = Path(cfg.get("scratch_script") or (repo_root / "test-banks" / "popular-sites" / "scratch-node.sh"))
    node_bin = cfg.get("node") or str(repo_root / "unbrowse-node" / "target" / "debug" / "unbrowse-node")
    unb_bin = cfg.get("unb") or str(repo_root / "unbrowse-node" / "target" / "debug" / "unb")
    browser_bin = cfg.get("browser") or str(repo_root / "unbrowse-browser" / "cli" / "target" / "debug" / "agent-browser")
    # A node no agent can reach answers nothing: every task on it would be spent and recorded as "infra". Each program
    # the node and its MCP client need is there before one starts, or the run stops naming which.
    for what, path, flag in (("node", node_bin, "--node"), ("MCP client (unb)", unb_bin, "--unb"),
                             ("browser program", browser_bin, "--browser"), ("scratch script", str(scratch_script), "--scratch-script")):
        if not Path(path).is_file():
            raise RuntimeError(f"no {what} at {path}: build it, or name it with init {flag}")

    env = dict(os.environ)
    env.update(
        NODE=str(node_bin),
        BROWSER_PROGRAM=str(browser_bin),
        PORT=str(port),
        SIGNING_PROGRAM=find_node25(cfg.get("signing_program")),
    )
    # The captcha solver goes in the node's environment (scratch-node.sh carries it through its clean `env -i`).
    env.update(solver_env(cfg))
    res = subprocess.run(
        ["sh", str(scratch_script), str(scratch_dir)],
        cwd=str(repo_root),
        env=env,
        capture_output=True,
        text=True,
        timeout=180,
        start_new_session=True,
    )
    if res.returncode != 0:
        combined = ((res.stdout or "") + "\n" + (res.stderr or "")).strip()[-800:]
        stop_scratch_node({"scratch_dir": str(scratch_dir), "port": port})
        raise RuntimeError(f"scratch-node.sh failed on port {port}: {combined}")

    token_path = scratch_dir / "token"
    token = token_path.read_text().strip()
    token_path.unlink(missing_ok=True)
    node_url = f"http://127.0.0.1:{port}"
    mcp_path = scratch_dir / "mcp.json"
    mcp_cfg = {
        "mcpServers": {
            "unbrowse": {
                "command": str(unb_bin),
                "args": ["mcp"],
                "env": {
                    "UNBROWSE_NODE": node_url,
                    "UNBROWSE_AGENT_TOKEN": token,
                },
            }
        }
    }
    mcp_path.write_text(json.dumps(mcp_cfg, indent=2) + "\n")
    os.chmod(mcp_path, 0o600)
    return {
        "scratch_dir": str(scratch_dir),
        "port": port,
        "node_url": node_url,
        "node_token": token,
        "node_pid_file": str(scratch_dir / "node.pid"),
        "mcp_path": str(mcp_path),
    }


def stop_scratch_node(node: dict, keep_scratch: bool = False) -> None:
    """Terminate scratch node, its Anvil, and any child browsers; delete scratch dir."""
    scratch_dir = node.get("scratch_dir")
    port = node.get("port")
    pid_file = node.get("node_pid_file")
    pids: list[int] = []
    if pid_file and Path(pid_file).is_file():
        try:
            pids.append(int(Path(pid_file).read_text().strip()))
        except ValueError:
            pass
    for pid in pids:
        try:
            os.kill(pid, signal.SIGTERM)
        except OSError:
            pass
    pgid = node.get("pgid")
    if pgid:
        try:
            os.killpg(int(pgid), signal.SIGTERM)
        except OSError:
            pass
    if scratch_dir:
        subprocess.run(["pkill", "-f", str(scratch_dir)], capture_output=True)
    if port:
        subprocess.run(["pkill", "-f", f"anvil.*--port {int(port) + 1} "], capture_output=True)
    time.sleep(0.3)
    if pgid:
        try:
            os.killpg(int(pgid), signal.SIGKILL)
        except OSError:
            pass
    if scratch_dir and not keep_scratch:
        shutil.rmtree(scratch_dir, ignore_errors=True)


def match_domains_to_bank(domains: list[str], bank_path: Path) -> list[str]:
    """Match a list of domains/subdomains (never usernames/secrets) to sites in `bank_path` in bank order."""
    data = json.loads(bank_path.read_text())
    cases = data["cases"] if "cases" in data else data.get("tasks", [])
    bank_order: list[str] = []
    bank_set: set[str] = set()
    for c in cases:
        s = str(c.get("site") or c.get("id", "").replace("top1k:", "").replace("#warm", "")).strip().lower()
        if s and s not in bank_set:
            bank_set.add(s)
            bank_order.append(s)

    matched: set[str] = set()
    for raw in domains:
        d = str(raw or "").strip().lower()
        if d.startswith("www."):
            d = d[4:]
        if not d or " " in d:
            continue
        if d in bank_set:
            matched.add(d)
            continue
        parts = d.split(".")
        for i in range(1, len(parts) - 1):
            cand = ".".join(parts[i:])
            if cand in bank_set:
                matched.add(cand)
                break
    return [s for s in bank_order if s in matched]


def domains_from_logins_json(path: Path) -> list[str]:
    """Extract only site domain names from an `unbrowse_logins` / `/v1/logins` JSON dump."""
    data = json.loads(path.read_text())
    if isinstance(data, str):
        data = json.loads(data)
    logins = data.get("logins", []) if isinstance(data, dict) else (data if isinstance(data, list) else [])
    out: list[str] = []
    for item in logins:
        if isinstance(item, dict) and item.get("site"):
            out.append(str(item["site"]))
        elif isinstance(item, str):
            out.append(item)
    return out


def with_nonsense_twins(tasks: list[dict], bank_path: Path) -> list[dict]:
    """Each search site's tasks and a third twin after its warm: the same search for a value the site has nothing for,
    asked on the route the cold learned. The honest answer is that nothing was found; records served anyway are the
    route answering whatever it is asked. Made here, beside the gate's own tasks, so the release gate's set is
    untouched."""
    cases = {c["site"]: c for c in json.loads(bank_path.read_text()).get("cases", [])}
    url_for = run_gate._url_for() if cases else None
    out = []
    for t in tasks:
        out.append(t)
        case = cases.get(t.get("site") or "")
        if t.get("after") and t.get("kind") == "search" and case and "{q}" in case.get("url", ""):
            value = NONSENSE_VALUE
            out.append({**t, "id": t["after"] + "#none", "value": value, "url": url_for(case, value),
                        "task": f'On {case["site"]}, {case["goal"]} for "{value}" and list the first 5 results it shows '
                                "(the name or title and the link of each, and its price or date where it shows one).",
                        "check": f"none:{value}"})
    return out


# What a site is asked beyond its one task (Lewis, 29 Nov 2026: "dont just do search, do more actions per site"). Each
# is a chain of its own on the site's node: a cold that has to learn a route for it, and a warm that asks it again of
# another item and has to come back from that route, faster than its cold. `{first}`/`{other}` name the item.
ITEM_FACTS = "its title, its address, and the main facts that page shows about it (such as a price, a date, an author, a rating or a description, where it shows one)"
ACTIONS = {
    "search": {
        "detail": ("the first result", "the second result",
                   'On {site}, {goal} for "{value}", open {item} it lists, and read that result\'s own page: give ' + ITEM_FACTS + ".",
                   'count>=3:fact the page of {item} of {site}\'s own search for "{value}" itself shows about it (its title first)'),
        "next": ("its second page of results", "its third page of results",
                 'On {site}, {goal} for "{value}" and list the first 5 results on {item} (the name or title and the link '
                 "of each), as the site pages them: not the results of the pages before it.",
                 'count>=3:result on {item} of {site}\'s own search for "{value}", each with its name or title and its link'),
    },
    "read": {
        "detail": ("the first of the main items", "the second of the main items",
                   "On {site}, open {item} its front page shows, and read that item's own page: give " + ITEM_FACTS + ".",
                   "count>=3:fact the page of {item} on {site}'s front page itself shows about it (its title first)"),
        "section": ("the first section", "the second section",
                    "On {site}, open {item} its front page's main menu links to, and list up to 5 of the items that "
                    "section's page shows, with the title of each and its link where it has one.",
                    "count>=3:item {item} of {site}'s main menu lists on its own page, each with its title"),
    },
}


def with_more_actions(tasks: list[dict], bank_path: Path) -> list[dict]:
    """Each site's further actions (`ACTIONS`), after its own tasks, and for a search site a third value asked of the
    route its cold learned (`#again`). An action's cold names no `after`: it learns on its own, on the site's node."""
    cases = {c["site"]: c for c in json.loads(bank_path.read_text()).get("cases", [])}
    url_for = run_gate._url_for() if cases else None
    by_site: dict[str, list[dict]] = {}
    order: list[str] = []
    for t in tasks:
        site = t.get("site") or site_of_task(t["id"])
        if site not in by_site:
            by_site[site] = []
            order.append(site)
        by_site[site].append(t)
    out: list[dict] = []
    for site in order:
        own = by_site[site]
        out.extend(own)
        cold = next((t for t in own if not t.get("after")), None)
        case = cases.get(site)
        if not cold or not case or cold.get("phase") == "authed":
            continue
        search = "{q}" in case.get("url", "")
        keep = {k: cold[k] for k in ("source", "site", "tranco_rank", "url_source", "goal") if k in cold}
        value = case["values"][0] if search else None
        if search and len(case.get("values") or []) > 2:
            third = case["values"][2]
            warm = next((t for t in own if t["id"] == cold["id"] + "#warm"), cold)
            out.append({**warm, "id": cold["id"] + "#again", "after": cold["id"], "phase": "warm", "value": third,
                        "url": url_for(case, third), "task": warm["task"].replace(f'"{warm["value"]}"', f'"{third}"'),
                        "check": warm["check"].replace(f'"{warm["value"]}"', f'"{third}"')})
        for action, (first, other, task, check) in ACTIONS["search" if search else "read"].items():
            base = f'{cold["id"]}@{action}'
            url = url_for(case, value) if search else case["url"]
            say = lambda item, text: text.format(site=site, goal=case["goal"], value=value, item=item)
            out.append({**keep, "id": base, "action": action, "kind": action, "phase": "cold", "value": first, "url": url,
                        "task": say(first, task), "check": say(first, check)})
            out.append({**keep, "id": base + "#warm", "after": base, "action": action, "kind": action, "phase": "warm",
                        "value": other, "url": url, "task": say(other, task), "check": say(other, check)})
    return out


def load_tasks_from_bank(bank_path: Path, first: int | None = None, sites: list[str] | None = None,
                         nonsense: bool = True, actions: bool = False) -> list[dict]:
    """Use `run_gate.bank_tasks` so prompts, checks, and cold/warm pairing are identical to the official gate."""
    ns = types.SimpleNamespace(
        bank=str(bank_path),
        first=first,
        shard="0/1",
        slice=None,
        ids=None,
    )
    tasks = run_gate.bank_tasks(ns)
    if nonsense:
        tasks = with_nonsense_twins(tasks, bank_path)
    if actions:
        tasks = with_more_actions(tasks, bank_path)
    if sites:
        wanted = {s.strip().lower() for s in sites if s.strip()}
        tasks = [
            t for t in tasks
            if str(t.get("site") or "").lower() in wanted
            or site_of_task(t["id"]).lower() in wanted
        ]
    return tasks


def load_register_tasks(register_bank: Path) -> list[dict]:
    """Load fresh-account registration (`phase == 'authed'`) tasks from `bank.json`."""
    data = json.loads(register_bank.read_text())
    tasks = data.get("tasks", [])
    return [t for t in tasks if t.get("phase") == "authed" or str(t.get("id", "")).endswith("#authed")]


def build_contracts(
    bench_dir: Path,
    tasks: list[dict],
    *,
    include_repo_inputs: bool = False,
    auth_mode: str = "public",
) -> tuple[dict[str, dict], dict[str, str]]:
    """Build contract-graph definitions (2 per site: cold -> warm, plus standalone authed/register tasks)."""
    by_site: dict[str, dict[str, dict]] = {}
    site_order: list[str] = []
    standalone: list[dict] = []
    for t in tasks:
        if t.get("phase") == "authed":
            standalone.append(t)
            continue
        site = site_of_task(t["id"])
        if site not in by_site:
            by_site[site] = {}
            site_order.append(site)
        by_site[site].setdefault(t.get("action"), {})[twin_phase(t)] = t

    used_slugs: set[str] = set()
    slug_by_site: dict[str, str] = {}
    contracts: dict[str, dict] = {}
    script = str(Path(__file__).resolve())
    bench_str = str(bench_dir.resolve())

    # Register (`authed`) contracts come first so fresh-account signup regressions surface immediately.
    for t in standalone:
        raw_id = t["id"].replace("phases:", "").replace("#authed", "")
        slug = site_slug(f"register-{raw_id}", used_slugs)
        slug_by_site[t["id"]] = slug
        cname = f"{slug}-authed"
        cdef: dict = {
            "claim": f"Fresh account registration and signed-in read for {raw_id} succeeds via vault:new",
            "test": [
                "python3",
                script,
                "exec",
                "--bench-dir",
                bench_str,
                "--task-id",
                t["id"],
                "--contract-name",
                cname,
            ],
            "on": ["bench.register", "bench.authed"],
            "role": "execution",
        }
        cdef["inputs"] = SEARCH_COLD_INPUTS if include_repo_inputs else ["bench-config.json"]
        contracts[cname] = cdef

    for site in site_order:
        slug = site_slug(site, used_slugs)
        slug_by_site[site] = slug
        mode_tag = "bench.login" if auth_mode == "login" else "bench.public"
        cold_verb = "Signed-in cold walk (vault login)" if auth_mode == "login" else "Cold walk"
        # The site's own task first, then each further action: a chain of its own, named `<slug>-<action>-<phase>`.
        for action in sorted(by_site[site], key=lambda a: (a is not None, a or "")):
            pair = by_site[site][action]
            cold = pair.get("cold")
            if not cold:
                continue
            kind = cold.get("kind", "search")
            what = f"{site} ({kind})" if not action else f"{site} ({action})"
            name = lambda t: contract_of(t, slug)
            exec_test = lambda t: ["python3", script, "exec", "--bench-dir", bench_str, "--task-id", t["id"], "--contract-name", name(t)]
            cold_name = name(cold)
            cold_def: dict = {
                "claim": f"{cold_verb} on {what} answers its task and learns a reusable route",
                "test": exec_test(cold),
                "on": ["bench.top1k", mode_tag, f"bench.kind.{kind}", "bench.cold"],
                "role": "execution",
            }
            if include_repo_inputs:
                cold_def["inputs"] = READ_COLD_INPUTS if kind == "read" else SEARCH_COLD_INPUTS
            else:
                cold_def["inputs"] = ["bench-config.json"]
            contracts[cold_name] = cold_def
            claims = {
                "warm": f"Warm replay on {what} answers browserlessly and matches cold evidence",
                "again": f"A third value on {what} is answered browserlessly by the route its cold learned",
                "none": f"Nonsense-value replay on {what} finds nothing, browserlessly, on the route its cold learned",
            }
            for phase in ("warm", "again", "none"):
                twin = pair.get(phase)
                if not twin:
                    continue
                contracts[name(twin)] = {
                    "claim": claims[phase],
                    "test": exec_test(twin),
                    "requires": [cold_name],
                    "uses_evidence_from": [cold_name],
                    "on": ["bench.top1k", mode_tag, f"bench.kind.{kind}", f"bench.{phase}"],
                    "role": "behavioral",
                    "inputs": WARM_INPUTS if include_repo_inputs else ["bench-config.json"],
                }

    return contracts, slug_by_site


def cmd_init(args: argparse.Namespace) -> int:
    bench_dir = Path(args.bench_dir).resolve()
    bench_dir.mkdir(parents=True, exist_ok=True)
    reg_dir = bench_dir / ".contracts" / "regressions"
    reg_dir.mkdir(parents=True, exist_ok=True)
    (bench_dir / ".contract-runs" / "logs").mkdir(parents=True, exist_ok=True)
    (bench_dir / "evidence").mkdir(parents=True, exist_ok=True)

    bank_path = Path(args.bank).resolve()
    site_list: list[str] | None = None
    if args.sites:
        site_list = [s.strip() for s in args.sites.split(",") if s.strip()]
    elif args.sites_file:
        raw_lines = [
            ln.strip() for ln in Path(args.sites_file).read_text().splitlines()
            if ln.strip() and not ln.strip().startswith("#")
        ]
        site_list = match_domains_to_bank(raw_lines, bank_path)
    elif args.from_logins_json:
        raw_domains = domains_from_logins_json(Path(args.from_logins_json))
        site_list = match_domains_to_bank(raw_domains, bank_path)

    auth_mode = getattr(args, "auth_mode", "public") or "public"
    if auth_mode == "login" and not getattr(args, "allow_sensitive", False) and site_list is not None:
        site_list = [s for s in site_list if s.lower() not in DEFAULT_SENSITIVE_SITES]

    tasks: list[dict] = []
    if getattr(args, "include_register", False):
        reg_bank = Path(getattr(args, "register_bank", None) or DEFAULT_REGISTER_BANK).resolve()
        tasks.extend(load_register_tasks(reg_bank))
    if not getattr(args, "register_only", False):
        bank_selected = load_tasks_from_bank(bank_path, first=args.first, sites=site_list,
                                             nonsense=not getattr(args, "no_nonsense", False),
                                             actions=bool(getattr(args, "actions", False)))
        if auth_mode == "login":
            for t in bank_selected:
                if not t.get("after"):
                    t = dict(t)
                    t["phase"] = "login"
                tasks.append(t)
        else:
            tasks.extend(bank_selected)
    if not tasks:
        print("No tasks matched the selection.", file=sys.stderr)
        return 1

    contracts, slug_by_site = build_contracts(
        bench_dir,
        tasks,
        include_repo_inputs=args.include_repo_inputs,
        auth_mode=auth_mode,
    )
    contracts[RATCHET] = {
        "claim": "No site whose cold and warm contracts both passed stops passing, and the bench passes at least "
                 "as many sites as its floor (pass-floor.json, which only rises)",
        "test": ["python3", str(Path(__file__).resolve()), "ratchet", "--bench-dir", str(bench_dir)],
        "inputs": ["bench-config.json"],
        "on": ["bench.top1k", "bench.ratchet"],
        "role": "behavioral",
    }
    if args.clean:
        for old in reg_dir.glob("top1k-*.json"):
            old.unlink()

    for name, defn in contracts.items():
        (reg_dir / f"{name}.json").write_text(json.dumps(defn, indent=2) + "\n")

    cfg = {
        "created_at": _utc_now(),
        "repo_root": str(Path(args.repo_root).resolve()),
        "bank": str(bank_path),
        "auth_mode": auth_mode,
        "use_existing_mcp": bool(getattr(args, "use_existing_mcp", False)),
        "mcp_config": str(Path(args.mcp_config).resolve()) if getattr(args, "mcp_config", None) else None,
        "claude": args.claude,
        "model": args.model,
        "judge_model": args.judge_model,
        "timeout": args.timeout,
        "max_turns": args.max_turns,
        "max_steps": args.max_steps,
        "rss_cap_mb": args.rss_cap_mb,
        "port_base": args.port_base,
        "node": str(Path(args.node).resolve()) if args.node else None,
        "unb": str(Path(args.unb).resolve()) if args.unb else None,
        "browser": str(Path(args.browser).resolve()) if args.browser else None,
        "signing_program": args.signing_program,
        "scratch_script": str(Path(args.scratch_script).resolve()) if args.scratch_script else None,
        "scratch_root": args.scratch_root,
        # Where the captcha solver's key comes from at run time (`solver_env`); the key itself is never written here.
        "solver": getattr(args, "solver", "keychain") or "keychain",
        "slug_by_site": slug_by_site,
        "tasks_by_id": {t["id"]: t for t in tasks},
    }
    (bench_dir / "bench-config.json").write_text(json.dumps(cfg, indent=2) + "\n")
    floor_path = bench_dir / FLOOR_FILE
    if not floor_path.is_file():
        floor_path.write_text(json.dumps({"sites": {}}, indent=2) + "\n")
    cold_n = sum(1 for n in contracts if n.endswith("-cold"))
    warm_n = sum(1 for n in contracts if n.endswith("-warm") or n.endswith("-none"))
    authed_n = sum(1 for n in contracts if n.endswith("-authed"))
    print(f"Initialized {len(contracts)} contracts ({authed_n} register, {cold_n} cold, {warm_n} warm; auth_mode={auth_mode}) in {reg_dir}")
    return 0


def _ephemeral_node_file(bench_dir: Path, slug: str) -> Path:
    d = bench_dir / "ephemeral-nodes"
    d.mkdir(parents=True, exist_ok=True)
    return d / f"{slug}.json"


# What the node itself says when it cannot use a login it lists: the node's own failure, never the site's wall.
NODE_SIDE_GATE_MARKERS = (
    "the vault holds no password",
    "the vault holds no code",
    "the vault opens once the node has its key",
    "the vault seals its secrets under this node's key",
)


def node_side_gate(res: dict) -> str | None:
    """The node-side reason behind a reported gate, if the gate came from the node and not the site."""
    answer = res.get("answer")
    text = json.dumps(answer).lower() if answer is not None else ""
    text += " " + str(res.get("final_text") or "").lower()
    for marker in NODE_SIDE_GATE_MARKERS:
        if marker in text:
            return marker
    return None


PLACEHOLDER = re.compile(r"\b(?:jar|vault):[A-Za-z0-9_]")
# A route input's own placeholder (`{search}`), written where the site's value belongs.
TEMPLATE = re.compile(r"\{[A-Za-z_][A-Za-z0-9_ ]{0,40}\}")


def _links_to(key: str) -> bool:
    """Whether a field holds an address, by its name: `url`, `href`, `link`, and names ending so (`pdpURL`)."""
    k = key.lower()
    return k.endswith(("url", "href", "link")) or k in ("uri", "permalink")


def reply_audit(res: dict) -> list[str]:
    """What a task's replies hand back that no caller can use: a `jar:` or `vault:` placeholder where a value belongs
    (in the agent's answer, or in a link the node returned), and a page read's link that is not a full http(s) address.
    A node reply listing the vault's own references (`unbrowse_logins`), or describing a route's steps with their holes
    (`unbrowse_inspect`), is what that tool is for, and is not read."""
    found: list[str] = []
    answer = res.get("answer")
    said = json.dumps(answer, ensure_ascii=False) if answer is not None else ""
    for m in PLACEHOLDER.finditer(said):
        found.append(f"the answer carries a placeholder: {said[max(0, m.start() - 30):m.end() + 30]}")

    def walk(v, key: str = "") -> None:
        if isinstance(v, dict):
            for k, x in v.items():
                if k == "links" and isinstance(x, list):
                    for link in x:
                        url = link.get("url") if isinstance(link, dict) else None
                        if isinstance(url, str) and not url.startswith(("http://", "https://")):
                            found.append(f"a page read's link is not a full address: {url[:120]}")
                walk(x, k)
        elif isinstance(v, list):
            for x in v:
                walk(x, key)
        elif isinstance(v, str) and _links_to(key) and (v.startswith(("jar:", "vault:")) or TEMPLATE.search(v)):
            found.append(f"a link in the node's reply holds a placeholder, not the site's value: {v[:120]}")

    for step in res.get("trace") or []:
        tool = str(step.get("tool") or "")
        if step.get("is_error") or not run_gate.is_unbrowse_tool(tool) or tool.endswith(("unbrowse_logins", "unbrowse_inspect")):
            continue
        try:
            walk(json.loads(step.get("result") or "null"))
        except (TypeError, ValueError):
            continue
    return list(dict.fromkeys(found))


def _gate_kind(res: dict) -> str:
    """The wall the task stopped at: the judge's word, else what the agent's own answer named."""
    judged = (res.get("judge") or {}).get("wall_kind")
    answer = res.get("answer")
    said = ((answer.get("gate") or {}).get("kind") if isinstance(answer, dict) else None)
    return str(judged or said or res.get("fail_reason") or "wall")


def _evaluate_result(task: dict, res: dict, cold: dict | None = None, solver: bool | None = None,
                     node_routes: list[str] | None = None) -> tuple[bool, str, dict]:
    """Apply Key 1 (deterministic) + Key 2 (judged) contract gate on a single task result.

    `cold`: a warm task's cold evidence; a warm passes only when it answered faster than its cold did.
    `solver`: whether the task's node had a captcha solver; a bot wall counts as the site's only once the agent asked
    that solver (`unbrowse_challenge` `solve`), and on a node with none it is the bench's own failure. `None` (unknown,
    an old bench) keeps a bot wall quarantined."""
    is_warm = bool(task.get("after"))
    outcome = res.get("outcome") or "error"
    browsed = bool(res.get("browsed"))
    warm_browser = res.get("warm_browser") if is_warm else None
    wall_kind = None
    solver_state = None
    node_gate = node_side_gate(res) if outcome == "set_aside" else None
    if node_gate:
        # The judge set it aside as a wall, but the node refused its own vault: count it as the engine's failure so
        # early stop breaks out on it instead of quarantining every logged-in site behind the same cause.
        outcome = "node_vault_unreadable"
    elif outcome == "set_aside":
        wall_kind = _gate_kind(res)
        if wall_kind in SOLVER_WALL_KINDS and solver is not None:
            if not solver:
                outcome, wall_kind, solver_state = "wall_no_solver", None, "absent"
            elif not solve_tried(res):
                outcome, wall_kind, solver_state = "wall_unsolved", None, "not_tried"
            else:
                solver_state = "unsupported" if solver_unsupported(res) else "tried"
    key1_ok = not (is_warm and (browsed or warm_browser))
    passed = (outcome == "right") and key1_ok
    audit = reply_audit(res)
    if passed and audit:
        passed, outcome = False, "reply_audit"
    saved = run_gate.saved_routes(res) if not is_warm else None
    route_from = "trace" if saved else None
    if not is_warm and not saved and node_routes:
        # Learned when the agent closed the browser with its goal: after the answer, so no reply names it. The node
        # holding a route for the site is the route kept.
        saved, route_from = list(node_routes), "node"
    if passed and not is_warm and task.get("phase") != "authed" and not saved:
        # The cold's claim is that it answers *and* learns a reusable route: right with none kept leaves its warm
        # nothing to call, so the warm is blocked instead of spent finding that out.
        passed, outcome = False, "no_route_learned"
    wall_s = float(res.get("wall_s") or 0.0)
    cold_s = float(cold["wall_s"]) if cold and cold.get("passed") and isinstance(cold.get("wall_s"), (int, float)) else None
    slower = None
    if is_warm and passed:
        if cold_s is None:
            passed, slower = False, "no cold timing"
        elif wall_s >= cold_s:
            passed, slower = False, "slower"
    raw_cost = res.get("cost")
    if isinstance(raw_cost, dict):
        cost_val = sum(
            float(v) for k, v in raw_cost.items()
            if k.endswith("_usd") and isinstance(v, (int, float))
        )
    elif isinstance(raw_cost, (int, float)):
        cost_val = float(raw_cost)
    elif isinstance(res.get("meta"), dict) and isinstance(res["meta"].get("total_cost_usd"), (int, float)):
        cost_val = float(res["meta"]["total_cost_usd"])
    else:
        cost_val = 0.0
    if passed:
        faster = f" cold_s={cold_s:.1f} faster={cold_s / wall_s:.1f}x" if is_warm and cold_s and wall_s > 0 else ""
        summary = f"PASS {task['id']} outcome=right browserless={not browsed} wall_s={wall_s:.1f}{faster} cost=${cost_val:.3f}"
    elif slower == "slower":
        summary = f"FAIL_SLOWER {task['id']} warm took {wall_s:.1f}s, no faster than its cold {cold_s:.1f}s"
    elif slower:
        summary = f"FAIL_SLOWER {task['id']} warm answered but has no cold timing to beat (cold evidence missing or failed)"
    elif outcome == "set_aside":
        solved = f" solver={solver_state}" if solver_state else ""
        summary = f"QUARANTINED_WALL {task['id']} kind={wall_kind}{solved} (blocking dependent warm contract)"
    elif outcome == "reply_audit":
        summary = f"FAIL_AUDIT {task['id']} {audit[0][:200]}" + (f" (+{len(audit) - 1} more)" if len(audit) > 1 else "")
    elif outcome == "no_route_learned":
        summary = f"FAIL_NO_ROUTE {task['id']} answered right but kept no route (blocking dependent warm contract)"
    elif outcome == "wall_no_solver":
        summary = f"FAIL {task['id']} outcome=wall_no_solver why=a bot wall on a node with no captcha solver configured"
    elif outcome == "wall_unsolved":
        summary = f"FAIL {task['id']} outcome=wall_unsolved why=a bot wall the agent never asked the solver about (unbrowse_challenge solve)"
    elif is_warm and (browsed or warm_browser):
        why = warm_browser or "warm task opened browser"
        summary = f"FAIL_KEY1 {task['id']} {why} (warm_browsed=true)"
    else:
        why = node_gate or res.get("fail_reason") or (res.get("judge") or {}).get("why") or ""
        summary = f"FAIL {task['id']} outcome={outcome} why={why[:240]}"
    evidence = {
        "task_id": task["id"],
        "site": site_of_task(task["id"]),
        "phase": twin_phase(task) if task.get("after") or not is_warm else "warm",
        "outcome": outcome,
        "key1_ok": key1_ok,
        "passed": passed,
        "browsed": browsed,
        "warm_browser": warm_browser,
        "wall_kind": wall_kind,
        "solver": solver_state,
        "audit": audit,
        "wall_s": res.get("wall_s"),
        "cold_wall_s": cold_s,
        "cost": cost_val,
        "saved_routes": saved,
        "route_from": route_from,
        "judge": res.get("judge"),
        "recorded_at": _utc_now(),
    }
    return passed, summary, evidence


def _paired_cold(bench_dir: Path, cfg: dict, slug: str, task: dict) -> dict | None:
    if not task.get("after"):
        return None
    cold_task = cfg["tasks_by_id"][task["after"]]
    cold_path = bench_dir / "evidence" / f"{contract_of(cold_task, slug)}.json"
    return json.loads(cold_path.read_text()) if cold_path.is_file() else None


def _judge_inputs(cfg: dict, cold: dict | None, res: dict) -> dict:
    inputs = {"cold": cold}
    if res.get("outcome") == "set_aside" and "solver" in cfg:
        inputs["solver"] = solver_ready(cfg)
    return inputs


def cmd_exec(args: argparse.Namespace) -> int:
    bench_dir = Path(args.bench_dir).resolve()
    cfg = json.loads((bench_dir / "bench-config.json").read_text())
    task = cfg["tasks_by_id"].get(args.task_id)
    if not task:
        print(f"Unknown task_id: {args.task_id}", file=sys.stderr)
        return 2

    is_authed = task.get("phase") == "authed"
    site_key = task["id"] if is_authed else site_of_task(task["id"])
    slug = cfg["slug_by_site"][site_key]
    contract_name = args.contract_name or (f"{slug}-authed" if is_authed else contract_of(task, slug))
    is_warm = bool(task.get("after"))
    cold = _paired_cold(bench_dir, cfg, slug, task)
    out_jsonl = str(bench_dir / "results.jsonl")

    # Test hook for deterministic unit tests (no live Claude / Chrome).
    fake_runner = os.environ.get("BENCH_FAKE_RUNNER")
    if fake_runner:
        proc = subprocess.run(
            [sys.executable, fake_runner, "--bench-dir", str(bench_dir), "--task-id", task["id"]],
            capture_output=True,
            text=True,
        )
        if proc.returncode != 0:
            print(proc.stdout + proc.stderr, file=sys.stderr)
            return proc.returncode
        res = json.loads(proc.stdout.strip())
        run_gate.write_result(res, out_jsonl)
        passed, summary, evidence = _evaluate_result(task, res, **_judge_inputs(cfg, cold, res))
        evidence["contract"] = contract_name
        ev_dir = bench_dir / "evidence"
        ev_dir.mkdir(parents=True, exist_ok=True)
        (ev_dir / f"{contract_name}.json").write_text(json.dumps(evidence, indent=2) + "\n")
        print(summary, flush=True)
        return 0 if passed else 1

    # Pooled mode (invoked by `bench_contracts.py run`), live-node MCP mode, or standalone `contract.py check`.
    pooled_mcp = os.environ.get("BENCH_MCP_CONFIG")
    use_existing = bool(cfg.get("use_existing_mcp")) and not is_authed
    explicit_mcp = cfg.get("mcp_config") if not is_authed else None
    ephemeral_node: dict | None = None
    eph_file = _ephemeral_node_file(bench_dir, slug)
    cleanup_after = False
    watch = None
    try:
        if pooled_mcp:
            mcp_path = pooled_mcp
            pid_file = os.environ.get("BENCH_NODE_PID_FILE")
        elif use_existing:
            mcp_path = run_gate.EXISTING_MCP
            pid_file = None
        elif explicit_mcp:
            mcp_path = explicit_mcp
            pid_file = None
        elif is_warm:
            if not eph_file.is_file():
                print(f"FAIL {task['id']} missing ephemeral cold node state at {eph_file}", flush=True)
                return 1
            ephemeral_node = json.loads(eph_file.read_text())
            mcp_path = ephemeral_node["mcp_path"]
            pid_file = ephemeral_node["node_pid_file"]
            cleanup_after = True
        else:
            port = alloc_port_pair(int(cfg.get("port_base", 18400)))
            ephemeral_node = start_scratch_node(cfg, port, slug[-12:])
            if not is_authed:
                eph_file.write_text(json.dumps(ephemeral_node, indent=2) + "\n")
            else:
                cleanup_after = True
            mcp_path = ephemeral_node["mcp_path"]
            pid_file = ephemeral_node["node_pid_file"]

        if pid_file and Path(pid_file).is_file():
            try:
                watch = run_gate.NodeWatch(
                    int(Path(pid_file).read_text().strip()),
                    int(cfg.get("rss_cap_mb", 2560)),
                    10,
                )
            except ValueError:
                watch = None

        rg_args = types.SimpleNamespace(
            out=out_jsonl,
            mcp=mcp_path,
            claude=cfg.get("claude", "claude"),
            model=cfg.get("model", "sonnet"),
            judge_model=cfg.get("judge_model", "sonnet"),
            build=cfg.get("build", "local"),
            timeout=int(cfg.get("timeout", 1200)),
            max_turns=int(cfg.get("max_turns", 40)),
            max_steps=int(cfg.get("max_steps", 25)),
            node_pid_file=pid_file,
            rss_cap_mb=int(cfg.get("rss_cap_mb", 2560)),
            rss_every=10,
            stop_file=str(bench_dir / "STOP"),
            jobs=1,
        )
        routes_before = routes_on_node(mcp_path, site_key, wait_s=0) if not is_warm and not is_authed else None
        paired_routes = cold.get("saved_routes") if cold else None
        res = run_gate.run_one(task, rg_args, watch, paired_routes=paired_routes)
        if twin_phase(task) == "none":
            def site_read(site_task: dict) -> dict:
                return run_gate.run_one(site_task, rg_args, None)

            def judge(judged_task: dict, judged_res: dict) -> dict | None:
                cold = run_gate.load_results(rg_args.out).get(task["after"])
                verdict, _ = run_gate.judge_one(rg_args, judged_task, judged_res, cold)
                if str(judged_res.get("fail_reason") or "").startswith("credential:"):
                    judged_res["outcome"] = "infra"
                    run_gate.write_result(judged_res, out_jsonl)
                    run_gate.stop_on_credential_refusal(judged_res)
                return verdict

            res = held_to_the_site(task, res, site_read, judge)
            if "site_said" in res:
                cold_result = run_gate.load_results(out_jsonl).get(task["after"])
                res["outcome"] = run_gate.twin_outcome(res, cold_result, paired_routes=paired_routes)
                run_gate.write_result(res, out_jsonl)
        inputs = _judge_inputs(cfg, cold, res)
        if routes_before is not None and res.get("outcome") == "right" and not run_gate.saved_routes(res):
            inputs["node_routes"] = routes_on_node(
                mcp_path, site_key, wait_s=45.0 if closed_with_its_goal(res) else 0.0, exclude=set(routes_before),
            )
        passed, summary, evidence = _evaluate_result(task, res, **inputs)
        evidence["contract"] = contract_name
        ev_dir = bench_dir / "evidence"
        ev_dir.mkdir(parents=True, exist_ok=True)
        (ev_dir / f"{contract_name}.json").write_text(json.dumps(evidence, indent=2) + "\n")
        print(summary, flush=True)
        if not is_warm and not passed and ephemeral_node is not None:
            # Cold failed -> dependent warm will be blocked, so free the scratch node immediately.
            cleanup_after = True
        return 0 if passed else 1
    except run_gate.CredentialRefused as refusal:
        cleanup_after = True
        print(refusal, file=sys.stderr, flush=True)
        return PROVIDER_BLOCKED_EXIT
    finally:
        if watch:
            watch.done.set()
        if cleanup_after and ephemeral_node is not None:
            stop_scratch_node(ephemeral_node)
            if eph_file.exists():
                eph_file.unlink()


def _write_contract_log(bench_dir: Path, name: str, text: str) -> None:
    log_dir = bench_dir / ".contract-runs" / "logs"
    log_dir.mkdir(parents=True, exist_ok=True)
    (log_dir / f"{name}.log").write_text(text)


def _save_check_results(bench_dir: Path, updates: dict[str, dict]) -> None:
    runs_dir = bench_dir / ".contract-runs"
    runs_dir.mkdir(parents=True, exist_ok=True)
    path = runs_dir / "check-results.json"
    current: dict = {}
    if path.is_file():
        try:
            current = json.loads(path.read_text())
        except ValueError:
            current = {}
    current.update(updates)
    tmp = path.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(current, indent=2) + "\n")
    tmp.replace(path)


def _run_contract_subprocess(bench_dir: Path, name: str, defn: dict, env: dict[str, str]) -> tuple[str, str]:
    started = _utc_now()
    header = f"CHECK {name} {defn['claim']} [{' '.join(defn['test'])}]\n"
    proc = subprocess.run(
        defn["test"],
        cwd=str(bench_dir),
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        errors="replace",
    )
    status = {0: "PASS", PROVIDER_BLOCKED_EXIT: PROVIDER_BLOCKED}.get(proc.returncode, "FAIL")
    log_text = header + proc.stdout + f"{status} {name} exit {proc.returncode}\n"
    _write_contract_log(bench_dir, name, log_text)
    return status, started


def _chains(cfg: dict, defs) -> dict[str, list[tuple[str, tuple[str, ...]]]]:
    """Each site's chains, the site's own first: (cold contract, its twins), read from the bench's own tasks. A chain is
    a cold and the twins that name it as their `after`; only those with a definition count."""
    tasks = cfg.get("tasks_by_id", {})
    out: dict[str, list[tuple[str, tuple[str, ...]]]] = {}
    for site, slug in cfg["slug_by_site"].items():
        mine = [t for t in tasks.values() if t.get("phase") != "authed" and site_of_task(t["id"]) == site]
        chains = []
        for cold in sorted((t for t in mine if not t.get("after")), key=lambda t: (bool(t.get("action")), t.get("action") or "")):
            name = contract_of(cold, slug)
            if name not in defs:
                continue
            twins = tuple(contract_of(t, slug) for t in sorted((t for t in mine if t.get("after") == cold["id"]),
                                                                key=lambda t: ("warm", "none", "again").index(twin_phase(t)))
                          if contract_of(t, slug) in defs)
            chains.append((name, twins))
        if chains:
            out[site] = chains
    return out


def cmd_run(args: argparse.Namespace) -> int:
    _raise_nofile()
    bench_dir = Path(args.bench_dir).resolve()
    cfg = json.loads((bench_dir / "bench-config.json").read_text())
    reg_dir = bench_dir / ".contracts" / "regressions"
    defs = {p.stem: json.loads(p.read_text()) for p in sorted(reg_dir.glob("*.json"))}
    floor_sites = set(_read_floor(bench_dir)["sites"])
    existing = {}
    cr_path = bench_dir / ".contract-runs" / "check-results.json"
    if cr_path.is_file():
        try:
            existing = json.loads(cr_path.read_text())
        except ValueError:
            existing = {}

    def settled(name: str) -> bool:
        status = existing.get(name, {}).get("status")
        if status in ("PASS", "FAIL"):
            path = bench_dir / "evidence" / f"{name}.json"
            if path.is_file():
                evidence = json.loads(path.read_text())
                if status == "PASS":
                    return run_gate.explicit_judge_rejection(evidence.get("judge")) is None
                return evidence.get("outcome") != "infra"
        return bool(status)

    # Each site's chains (its own cold and twins, then each further action's), or its standalone authed contract, in
    # bank order. A batch takes whole sites: every chain of a site runs on that site's node.
    chains_of = _chains(cfg, defs)
    site_pairs: list[tuple[str, list[tuple[str, tuple[str, ...]]]]] = []
    for site, slug in cfg["slug_by_site"].items():
        authed_name = f"{slug}-authed"
        if authed_name in defs:
            if args.only_failed and existing.get(authed_name, {}).get("status") == "PASS" and settled(authed_name):
                continue
            if getattr(args, "resume", False) and settled(authed_name):
                continue
            site_pairs.append((site, [(authed_name, ())]))
            continue
        chains = []
        for cold_name, twins in chains_of.get(site, []):
            if args.only_failed and all(
                existing.get(n, {}).get("status") == "PASS" and settled(n) for n in (cold_name, *twins)
            ):
                continue
            if getattr(args, "resume", False):
                # Retry infrastructure failures and invalid saved passes on a fresh node with their whole chain.
                cold_st = existing.get(cold_name, {}).get("status")
                if settled(cold_name) and (cold_st != "PASS" or all(settled(n) for n in twins)):
                    continue
            chains.append((cold_name, twins))
        if chains:
            site_pairs.append((site, chains))

    authed_pairs = [p for p in site_pairs if p[1][0][0].endswith("-authed")]
    regular_pairs = [p for p in site_pairs if not p[1][0][0].endswith("-authed")]
    batches = (
        [authed_pairs[i : i + args.per] for i in range(0, len(authed_pairs), args.per)]
        + [regular_pairs[i : i + args.per] for i in range(0, len(regular_pairs), args.per)]
    )
    if args.dry_run:
        print(f"DRY RUN: {len(site_pairs)} sites across {len(batches)} batch(es) (workers={args.workers}, per={args.per}, warm_jobs={args.warm_jobs})")
        return 0
    results_lock = threading.Lock()
    stop_event = threading.Event()
    provider_blocked = threading.Event()
    breakouts: list[dict] = []
    stop_on_fail = int(getattr(args, "stop_on_fail", 0) or 0)
    stop_on_wall = bool(getattr(args, "stop_on_wall", False))
    fake_mode = bool(os.environ.get("BENCH_FAKE_RUNNER"))

    def run_if_active(name, env):
        if stop_event.is_set() or (bench_dir / "STOP").exists():
            return None
        status, started = _run_contract_subprocess(bench_dir, name, defs[name], env)
        if status == PROVIDER_BLOCKED:
            provider_blocked.set()
            stop_event.set()
            print(f"{PROVIDER_BLOCKED} {name}: model quota or credential refused the ask", flush=True)
            return None
        return status, started

    def _is_breakout_failure(name: str, status: str) -> dict | None:
        if status == "PASS":
            return None
        ev_path = bench_dir / "evidence" / f"{name}.json"
        ev = json.loads(ev_path.read_text()) if ev_path.is_file() else {}
        if ev.get("wall_kind") and not stop_on_wall and ev.get("site") not in floor_sites:
            return None
        return {
            "contract": name,
            "site": ev.get("site"),
            "phase": ev.get("phase"),
            "task_id": ev.get("task_id"),
            "outcome": ev.get("outcome") or "error",
            "key1_ok": ev.get("key1_ok"),
            "browsed": ev.get("browsed"),
            "saved_routes": ev.get("saved_routes"),
            "judge": ev.get("judge"),
            "evidence_path": str(ev_path),
            "log_path": str(bench_dir / ".contract-runs" / "logs" / f"{name}.log"),
            "detected_at": _utc_now(),
        }

    def _record_maybe_breakout(name: str, status: str) -> bool:
        if stop_on_fail <= 0:
            return False
        info = _is_breakout_failure(name, status)
        if not info:
            return False
        with results_lock:
            breakouts.append(info)
            if len(breakouts) >= stop_on_fail:
                stop_event.set()
                return True
        return False

    def run_batch(batch_idx: int, batch: list[tuple[str, list[tuple[str, tuple[str, ...]]]]]) -> dict[str, str]:
        if stop_event.is_set() or (bench_dir / "STOP").exists():
            return {}
        node = None
        env = dict(os.environ)
        batch_statuses: dict[str, str] = {}
        try:
            uses_live_node = bool(cfg.get("use_existing_mcp") or cfg.get("mcp_config"))
            batch_has_authed = any(chains[0][0].endswith("-authed") for _, chains in batch)
            if not fake_mode and (batch_has_authed or not uses_live_node):
                port = alloc_port_pair(int(cfg.get("port_base", 18400)))
                node = start_scratch_node(cfg, port, f"b{batch_idx}")
                env["BENCH_MCP_CONFIG"] = node["mcp_path"]
                env["BENCH_NODE_PID_FILE"] = node["node_pid_file"]
            elif not fake_mode and cfg.get("use_existing_mcp"):
                env["BENCH_MCP_CONFIG"] = run_gate.EXISTING_MCP
            elif not fake_mode and cfg.get("mcp_config"):
                env["BENCH_MCP_CONFIG"] = str(cfg["mcp_config"])

            ready_warms: list[tuple[str, str]] = []
            updates: dict[str, dict] = {}

            # Cold wave: sequential on the batch's scratch node, each site's chains in turn.
            for site, cold_name, twins in [(site, c, t) for site, chains in batch for c, t in chains]:
                result = run_if_active(cold_name, env)
                if result is None:
                    break
                status, started = result
                batch_statuses[cold_name] = status
                updates[cold_name] = {
                    "status": status,
                    "started": started,
                    "checked": _utc_now(),
                    "definition": definition_digest(defs[cold_name], cold_name),
                }
                for warm_name in twins:
                    if status == "PASS":
                        ready_warms.append((site, warm_name))
                    else:
                        batch_statuses[warm_name] = "BLOCKED"
                        now = _utc_now()
                        _write_contract_log(
                            bench_dir,
                            warm_name,
                            f"BLOCKED {warm_name}: prerequisite {cold_name} did not pass (status={status}); warm call skipped.\n",
                        )
                        updates[warm_name] = {
                            "status": "BLOCKED",
                            "started": now,
                            "checked": now,
                            "definition": definition_digest(defs[warm_name], warm_name),
                        }
                if _record_maybe_breakout(cold_name, status):
                    break

            # Warm wave: parallel (capped by --warm-jobs) ONLY for sites whose cold passed.
            if ready_warms and not stop_event.is_set() and not (bench_dir / "STOP").exists():
                w_jobs = max(1, min(len(ready_warms), args.warm_jobs))
                with cf.ThreadPoolExecutor(w_jobs) as wex:
                    futs = {}
                    for _, wname in ready_warms:
                        if stop_event.is_set() or (bench_dir / "STOP").exists():
                            break
                        futs[wex.submit(run_if_active, wname, env)] = wname
                    for fut in cf.as_completed(futs):
                        wname = futs[fut]
                        result = fut.result()
                        if result is None:
                            continue
                        status, started = result
                        batch_statuses[wname] = status
                        updates[wname] = {
                            "status": status,
                            "started": started,
                            "checked": _utc_now(),
                            "definition": definition_digest(defs[wname], wname),
                        }
                        _record_maybe_breakout(wname, status)

            if updates:
                with results_lock:
                    _save_check_results(bench_dir, updates)
            return batch_statuses
        finally:
            if node is not None:
                tag = f"b{batch_idx}-{os.path.basename(node['scratch_dir'])}"
                passed_sites = [site for site, chains in batch if any(batch_statuses.get(c) == "PASS" for c, _ in chains)]
                if passed_sites:
                    with results_lock:
                        _keep_routes(bench_dir, node, tag, passed_sites)
                # The node's log is what the x-ray reads to say why a learn kept nothing: kept with the batch, since
                # the node's folder goes with it.
                log = Path(node["scratch_dir"]) / "node.log"
                if log.is_file():
                    (bench_dir / KEPT_DIR / tag).mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(log, bench_dir / KEPT_DIR / tag / "node.log")
                stop_scratch_node(node)

    with cf.ThreadPoolExecutor(max(1, min(len(batches) or 1, args.workers))) as ex:
        futs = [ex.submit(run_batch, i, b) for i, b in enumerate(batches)]
        for fut in cf.as_completed(futs):
            fut.result()

    raised = _raise_floor(bench_dir)
    if raised:
        print(f"FLOOR_RAISED {len(raised)} site(s) joined {FLOOR_FILE}: {', '.join(sorted(raised)[:20])}", flush=True)
    if RATCHET in defs and not args.dry_run:
        status, _ = _run_contract_subprocess(bench_dir, RATCHET, defs[RATCHET], dict(os.environ))
        with results_lock:
            _save_check_results(bench_dir, {RATCHET: {"status": status, "started": _utc_now(), "checked": _utc_now(),
                                                       "definition": definition_digest(defs[RATCHET], RATCHET)}})
        print(f"{status} {RATCHET}", flush=True)
    cmd_score(types.SimpleNamespace(bench_dir=str(bench_dir)))
    if provider_blocked.is_set():
        return PROVIDER_BLOCKED_EXIT
    if stop_on_fail > 0 and len(breakouts) >= stop_on_fail:
        breakout_path = bench_dir / "breakout.json"
        payload = {"reason": "engine_failure", "threshold": stop_on_fail, "failures": breakouts}
        breakout_path.write_text(json.dumps(payload, indent=2) + "\n")
        first = breakouts[0]
        print(
            f"EARLY_STOP_BREAKOUT contract={first['contract']} site={first['site']} "
            f"phase={first['phase']} outcome={first['outcome']} breakout={breakout_path}",
            flush=True,
        )
        return 3
    return 0


def _read_floor(bench_dir: Path) -> dict:
    path = bench_dir / FLOOR_FILE
    try:
        floor = json.loads(path.read_text())
    except (OSError, ValueError):
        floor = {}
    floor.setdefault("sites", {})
    return floor


def _site_contracts(bench_dir: Path) -> dict[str, tuple[str, tuple[str, ...]]]:
    """Each bench site's cold contract and its twins: its warm, nonsense and third-value twins, then every contract of
    its further actions (`with_more_actions`), those it has."""
    cfg = json.loads((bench_dir / "bench-config.json").read_text())
    reg = bench_dir / ".contracts" / "regressions"
    defs = {p.stem for p in reg.glob("*.json")}
    pairs: dict[str, tuple[str, tuple[str, ...]]] = {}
    for site, chains in _chains(cfg, defs).items():
        (cold, twins), rest = chains[0], chains[1:]
        if cold != f"{cfg['slug_by_site'][site]}-cold":
            continue
        pairs[site] = (cold, twins + tuple(n for c, t in rest for n in (c, *t)))
    return pairs


def _passing(history: dict, cold: str, twins) -> bool:
    if isinstance(twins, str) or twins is None:
        twins = (twins,) if twins else ()
    return all(history.get(n, {}).get("status") == "PASS" for n in (cold, *twins))


def _raise_floor(bench_dir: Path) -> list[str]:
    """The floor only rises. A site joins once its cold and its warm pass, holding every twin that passed; a twin of a
    floor site that passes later joins its site's floor. Nothing is ever removed: the ratchet holds each contract that
    once passed, and only those."""
    cr_path = bench_dir / ".contract-runs" / "check-results.json"
    history = json.loads(cr_path.read_text()) if cr_path.is_file() else {}
    floor = _read_floor(bench_dir)
    raised = []
    grew = False
    ok = lambda n: history.get(n, {}).get("status") == "PASS"
    for site, (cold, twins) in _site_contracts(bench_dir).items():
        passing = [n for n in twins if ok(n)]
        held = floor["sites"].get(site)
        if held is None:
            # A site joins on its own task: its cold and its warm. What else of it passes is held with it.
            warm = [n for n in twins if n == cold[: -len("-cold")] + "-warm"]
            if ok(cold) and all(ok(n) for n in warm):
                floor["sites"][site] = {"since": history[cold].get("checked") or _utc_now(), "cold": cold, "twins": passing}
                raised.append(site)
        else:
            had = held.get("twins") or ([held["warm"]] if held.get("warm") else [])
            new = [n for n in passing if n not in had]
            if new:
                held["twins"] = had + new
                grew = True
    if raised or grew:
        tmp = bench_dir / f"{FLOOR_FILE}.tmp"
        tmp.write_text(json.dumps(floor, indent=2) + "\n")
        tmp.replace(bench_dir / FLOOR_FILE)
    return raised


KEPT_DIR = "kept"


def _node_home(node: dict) -> Path:
    return Path(node["scratch_dir"]) / "home" / "node"


def _keep_routes(bench_dir: Path, node: dict, tag: str, sites: list[str]) -> None:
    """Keep what a batch's node learned (its routes and its jars) before the node goes, so a later recheck can ask the
    same routes on a fresh node. Names the kept folder for each site whose cold passed."""
    home = _node_home(node)
    dest = bench_dir / KEPT_DIR / tag
    for part in ("routes", "jars"):
        if (home / part).is_dir():
            shutil.copytree(home / part, dest / part, dirs_exist_ok=True)
    index_path = bench_dir / KEPT_DIR / "index.json"
    index = json.loads(index_path.read_text()) if index_path.is_file() else {}
    index.update({site: tag for site in sites})
    index_path.write_text(json.dumps(index, indent=2) + "\n")


def _restore_routes(bench_dir: Path, node: dict, tag: str) -> None:
    home = _node_home(node)
    for part in ("routes", "jars"):
        src = bench_dir / KEPT_DIR / tag / part
        if src.is_dir():
            shutil.copytree(src, home / part, dirs_exist_ok=True)


def cmd_recheck(args: argparse.Namespace) -> int:
    """Ask every floor site's twins again, later: on a fresh node given only the routes and jars its cold learned, with
    no walk and no cold, once the site last passed more than `--older-than-hours` ago. Records the results as the twins'
    own, marks the floor `rechecked`, and ends with the ratchet, which fails on any site that no longer passes (an
    expired session not earned again, a route the site moved under)."""
    bench_dir = Path(args.bench_dir).resolve()
    cfg = json.loads((bench_dir / "bench-config.json").read_text())
    defs = {p.stem: json.loads(p.read_text()) for p in sorted((bench_dir / ".contracts" / "regressions").glob("*.json"))}
    floor = _read_floor(bench_dir)
    pairs = _site_contracts(bench_dir)
    index_path = bench_dir / KEPT_DIR / "index.json"
    kept = json.loads(index_path.read_text()) if index_path.is_file() else {}
    now = datetime.now(timezone.utc)
    due = []
    for site, held in floor["sites"].items():
        last = held.get("rechecked") or held.get("since")
        try:
            age_h = (now - datetime.fromisoformat(last)).total_seconds() / 3600 if last else float("inf")
        except ValueError:
            age_h = float("inf")
        if age_h >= args.older_than_hours and site in pairs:
            due.append(site)
    fake_mode = bool(os.environ.get("BENCH_FAKE_RUNNER"))
    by_tag: dict[str, list[str]] = {}
    for site in due:
        by_tag.setdefault(kept.get(site, ""), []).append(site)
    print(f"RECHECK {len(due)} floor site(s) due (older than {args.older_than_hours}h)", flush=True)
    for tag, sites in by_tag.items():
        node = None
        env = dict(os.environ)
        try:
            if not fake_mode:
                if not tag:
                    print(f"RECHECK skipped {', '.join(sites)}: no kept routes to ask", flush=True)
                    continue
                node = start_scratch_node(cfg, alloc_port_pair(int(cfg.get("port_base", 18400))), f"r{tag[:6]}")
                _restore_routes(bench_dir, node, tag)
                env["BENCH_MCP_CONFIG"] = node["mcp_path"]
                env["BENCH_NODE_PID_FILE"] = node["node_pid_file"]
            updates = {}
            for site in sites:
                for name in pairs[site][1]:
                    status, started = _run_contract_subprocess(bench_dir, name, defs[name], env)
                    if status == PROVIDER_BLOCKED:
                        _save_check_results(bench_dir, updates)
                        print(f"{PROVIDER_BLOCKED} {name}: model quota or credential refused the ask", flush=True)
                        return PROVIDER_BLOCKED_EXIT
                    updates[name] = {"status": status, "started": started, "checked": _utc_now(),
                                     "definition": definition_digest(defs[name], name)}
                    print(f"RECHECK {status} {name}", flush=True)
                floor["sites"][site]["rechecked"] = _utc_now()
            _save_check_results(bench_dir, updates)
            (bench_dir / FLOOR_FILE).write_text(json.dumps(floor, indent=2) + "\n")
        finally:
            if node is not None:
                stop_scratch_node(node)
    return cmd_ratchet(types.SimpleNamespace(bench_dir=str(bench_dir)))


def cmd_ratchet(args: argparse.Namespace) -> int:
    """The pass ratchet: every site on the floor still passes cold and warm. A floor site that doesn't is CHANGED, to be
    read by hand, one site at a time, before it is called a regression (the gate's rule); either way the ratchet fails."""
    bench_dir = Path(args.bench_dir).resolve()
    _raise_floor(bench_dir)
    cr_path = bench_dir / ".contract-runs" / "check-results.json"
    history = json.loads(cr_path.read_text()) if cr_path.is_file() else {}
    floor = _read_floor(bench_dir)["sites"]
    pairs = _site_contracts(bench_dir)
    changed = []
    for site, held in sorted(floor.items()):
        cold = held.get("cold") or pairs.get(site, (None, ()))[0]
        twins = tuple(held.get("twins") or ([held["warm"]] if held.get("warm") else []))
        if not cold or not _passing(history, cold, twins):
            now = " ".join(f"{n.rsplit('-', 1)[-1]}={history.get(n, {}).get('status', 'unrun')}" for n in (cold, *twins))
            failing = next((n for n in (cold, *twins) if history.get(n, {}).get("status") != "PASS"), cold)
            ev = bench_dir / "evidence" / f"{failing}.json"
            changed.append(site)
            print(f"CHANGED top1k:{site} passed since {held.get('since')}, now {now} (evidence {ev})", flush=True)
    passing = sum(1 for site, held in floor.items() if site not in changed)
    print(f"RATCHET passes {passing} of a floor of {len(floor)}; {len(changed)} changed", flush=True)
    return 1 if changed else 0


def _empty_world_exit(test: list[str], empty: Path) -> int:
    """`test` run as written, its `--bench-dir` an empty world: a bench whose config (the task it runs) is emptied."""
    argv = list(test)
    if "--bench-dir" in argv:
        argv[argv.index("--bench-dir") + 1] = str(empty)
    env = {k: v for k, v in os.environ.items() if k != "BENCH_FAKE_RUNNER"}
    try:
        return subprocess.run(argv, capture_output=True, text=True, env=env, timeout=120).returncode
    except subprocess.TimeoutExpired:
        return 0


def cmd_qualify(args: argparse.Namespace) -> int:
    """Records how each generated contract was seen to fail, as drive-contract's `qualified` (`gates.qualify`): a
    contract counts once it has been. One the run saw fail is qualified by that run (pre-work, its log beside it); any
    other runs once against an empty world, its bench's config emptied, which it must fail. A contract that passes
    even then is left unqualified and named, and the command fails."""
    bench_dir = Path(args.bench_dir).resolve()
    reg = bench_dir / ".contracts" / "regressions"
    cr = bench_dir / ".contract-runs" / "check-results.json"
    history = json.loads(cr.read_text()) if cr.is_file() else {}
    todo = {p: json.loads(p.read_text()) for p in sorted(reg.glob("*.json"))}
    todo = {p: d for p, d in todo.items() if args.again or "qualified" not in d}
    now = _utc_now()
    unproven: list[str] = []
    with tempfile.TemporaryDirectory(prefix="bench-empty-") as tmp:
        empty = Path(tmp)
        (empty / "bench-config.json").write_text("")
        needs_run = []
        for path, defn in todo.items():
            seen = history.get(path.stem, {})
            if seen.get("status") == "FAIL":
                defn["qualified"] = {"by": "pre-work", "exit": 1, "at": seen.get("checked") or now,
                                     "log": str(bench_dir / ".contract-runs" / "logs" / f"{path.stem}.log")}
            else:
                needs_run.append(path)
        with cf.ThreadPoolExecutor(max(1, args.jobs)) as ex:
            exits = dict(zip(needs_run, ex.map(lambda p: _empty_world_exit(todo[p].get("test") or [], empty), needs_run)))
        for path, code in exits.items():
            if code != 0:
                todo[path]["qualified"] = {"by": "empty-world", "emptied": 1, "exit": code, "at": now}
            else:
                unproven.append(path.stem)
    for path, defn in todo.items():
        if "qualified" in defn:
            path.write_text(json.dumps(defn, indent=2) + "\n")
    print(f"QUALIFIED {len(todo) - len(unproven)} of {len(todo)} contract(s)"
          + (f"; never seen to fail: {', '.join(unproven[:20])}" if unproven else ""), flush=True)
    return 1 if unproven else 0


def cmd_score(args: argparse.Namespace) -> int:
    bench_dir = Path(args.bench_dir).resolve()
    cr_path = bench_dir / ".contract-runs" / "check-results.json"
    history = json.loads(cr_path.read_text()) if cr_path.is_file() else {}
    ev_dir = bench_dir / "evidence"
    ev_by_name = {}
    if ev_dir.is_dir():
        for p in ev_dir.glob("*.json"):
            try:
                ev_by_name[p.stem] = json.loads(p.read_text())
            except ValueError:
                pass

    counts = {"PASS": 0, "FAIL": 0, "BLOCKED": 0}
    walls = 0
    total_cost = 0.0
    for name, row in history.items():
        if name.startswith("_"):
            continue
        st = row.get("status", "FAIL")
        counts[st] = counts.get(st, 0) + 1
        ev = ev_by_name.get(name) or {}
        if ev.get("wall_kind"):
            walls += 1
        if isinstance(ev.get("cost"), (int, float)):
            total_cost += float(ev["cost"])

    lines = [
        f"# Contract Bench Summary ({bench_dir.name})",
        "",
        f"- **Contracts:** PASS={counts.get('PASS', 0)}, FAIL={counts.get('FAIL', 0)} (quarantined walls={walls}), BLOCKED={counts.get('BLOCKED', 0)}",
        f"- **Warm calls saved by DAG blocking:** {counts.get('BLOCKED', 0)}",
        f"- **Recorded model cost:** ${total_cost:.2f}",
    ]
    md = "\n".join(lines) + "\n"
    (bench_dir / "score.md").write_text(md)
    print(md, end="")
    return 0


def cmd_cleanup(args: argparse.Namespace) -> int:
    bench_dir = Path(args.bench_dir).resolve()
    eph_dir = bench_dir / "ephemeral-nodes"
    cleaned = 0
    if eph_dir.is_dir():
        for p in sorted(eph_dir.glob("*.json")):
            try:
                node = json.loads(p.read_text())
                stop_scratch_node(node)
                cleaned += 1
            finally:
                p.unlink(missing_ok=True)
    print(f"Cleaned {cleaned} ephemeral scratch node(s).")
    return 0


def build_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(description="Contract-Graph bench generator and runner for top-1000.json")
    sub = ap.add_subparsers(dest="cmd", required=True)

    p_init = sub.add_parser("init", help="Generate cold -> warm Contract Graph definitions")
    p_init.add_argument("--bench-dir", required=True, help="Target contract project directory")
    p_init.add_argument("--repo-root", default=str(REPO_ROOT), help="unbrowse-core checkout root")
    p_init.add_argument("--bank", default=str(DEFAULT_BANK), help="Site list JSON (default: top-1000.json)")
    p_init.add_argument("--first", type=int, default=None, help="Only include first N sites")
    p_init.add_argument("--sites", default=None, help="Comma-separated list of site domains")
    p_init.add_argument("--sites-file", default=None, help="Newline-separated file of site domains to intersect with bank")
    p_init.add_argument("--from-logins-json", default=None, help="JSON output from unbrowse_logins / /v1/logins (domains only)")
    p_init.add_argument("--auth-mode", choices=("public", "login"), default="public", help="Run public (logged-out) or vault-signed-in (`login`) tasks")
    p_init.add_argument("--allow-sensitive", action="store_true", help="Do not exclude financial/payment/admin domains in --auth-mode login")
    p_init.add_argument("--include-register", action="store_true", help="Include fresh-account signup (`authed` / `vault:new:`) contracts from bank.json")
    p_init.add_argument("--register-only", action="store_true", help="Generate only the register (`authed`) contracts")
    p_init.add_argument("--register-bank", default=str(DEFAULT_REGISTER_BANK), help="Bank JSON holding `phase=authed` register tasks")
    p_init.add_argument("--use-existing-mcp", action="store_true", help="Connect login tasks to the caller's existing unbrowse MCP server (no token copied)")
    p_init.add_argument("--mcp-config", default=None, help="Explicit MCP config JSON for live-node login tasks")
    p_init.add_argument("--include-repo-inputs", action="store_true", help="Declare repo-relative engine inputs (when bench-dir is repo root)")
    p_init.add_argument("--clean", action="store_true", help="Remove existing top1k-*.json definitions before generating")
    p_init.add_argument("--claude", default="claude")
    p_init.add_argument("--model", default="sonnet")
    p_init.add_argument("--judge-model", default="sonnet")
    p_init.add_argument("--timeout", type=int, default=1200)
    p_init.add_argument("--max-turns", type=int, default=40)
    p_init.add_argument("--max-steps", type=int, default=25)
    p_init.add_argument("--rss-cap-mb", type=int, default=2560)
    p_init.add_argument("--port-base", type=int, default=18400)
    p_init.add_argument("--node", default=None)
    p_init.add_argument("--unb", default=None)
    p_init.add_argument("--browser", default=None)
    p_init.add_argument("--signing-program", default=None)
    p_init.add_argument("--scratch-script", default=None)
    p_init.add_argument("--scratch-root", default="/tmp")
    p_init.add_argument("--no-nonsense", action="store_true", help="No nonsense-value twin for search sites")
    p_q = sub.add_parser("qualify", help="Record how each generated contract was seen to fail (drive-contract's qualified)")
    p_q.add_argument("--bench-dir", required=True)
    p_q.add_argument("--jobs", type=int, default=8, help="Empty-world runs at once")
    p_q.add_argument("--again", action="store_true", help="Qualify contracts already qualified too")
    p_q.set_defaults(func=cmd_qualify)
    p_init.add_argument("--actions", action="store_true", help="Each site's further actions too (ACTIONS): an item's own page, a next page or a section, and a third value")
    p_init.add_argument("--solver", choices=("keychain", "env", "node", "none"), default="keychain",
                        help="Captcha solver for each node: the owner's key from the Keychain (default), the caller's "
                             "UNBROWSE_CAPTCHA_SOLVER, the live node's own config, or none")
    p_init.set_defaults(func=cmd_init)

    p_exec = sub.add_parser("exec", help="Execute a single cold or warm bench contract")
    p_exec.add_argument("--bench-dir", required=True)
    p_exec.add_argument("--task-id", required=True)
    p_exec.add_argument("--contract-name", default=None)
    p_exec.set_defaults(func=cmd_exec)

    p_run = sub.add_parser("run", help="Run the contract DAG over a bounded scratch-node pool")
    p_run.add_argument("--bench-dir", required=True)
    p_run.add_argument("--workers", type=int, default=4)
    p_run.add_argument("--per", type=int, default=12)
    p_run.add_argument("--warm-jobs", type=int, default=3)
    p_run.add_argument("--only-failed", action="store_true", help="Only re-run sites whose cold or warm did not pass")
    p_run.add_argument("--resume", action="store_true", help="Retry interrupted or infrastructure-failed chains and skip settled verdicts")
    p_run.add_argument("--stop-on-fail", type=int, default=0, help="Early-stop and exit 3 after N non-wall engine failures (writes breakout.json)")
    p_run.add_argument("--stop-on-wall", action="store_true", help="Also count quarantined walls toward --stop-on-fail")
    p_run.add_argument("--dry-run", action="store_true")
    p_run.set_defaults(func=cmd_run)

    p_recheck = sub.add_parser("recheck", help="Ask the floor sites' twins again later, on a fresh node with their kept routes")
    p_recheck.add_argument("--bench-dir", required=True)
    p_recheck.add_argument("--older-than-hours", type=float, default=24.0)
    p_recheck.set_defaults(func=cmd_recheck)

    p_ratchet = sub.add_parser("ratchet", help="Fail when a site that passed cold and warm no longer does")
    p_ratchet.add_argument("--bench-dir", required=True)
    p_ratchet.set_defaults(func=cmd_ratchet)

    p_score = sub.add_parser("score", help="Summarize contract DAG results")
    p_score.add_argument("--bench-dir", required=True)
    p_score.set_defaults(func=cmd_score)

    p_clean = sub.add_parser("cleanup", help="Stop and remove any ephemeral per-site scratch nodes")
    p_clean.add_argument("--bench-dir", required=True)
    p_clean.set_defaults(func=cmd_cleanup)
    return ap


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
