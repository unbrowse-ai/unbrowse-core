"""The benchmark's plain-HTTP configuration (UNB-260): is the right answer in the page a plain fetch gets?

    python3 http_baseline.py --cases cohort.json --sites etsy.com,pypi.org --seed <seed> --out reads-http.json [--samples dir]

It asks each site exactly what run_bank.py asks a node (the same five asks, the same values, the same nonsense word for
the same seed) and scores the answers with run_bank.py's own rule, so the three configurations differ only in who
fetches. The "node" here is a plain GET of the case's address: one request, a desktop browser's user agent and accept
headers, no cookies kept, no script run, no second try past a refusal. What it reads from the page is what any scraper
without a browser can read: the title, the visible text, and the JSON the page carries in its own <script> tags
(application/json, ld+json, __NEXT_DATA__ and the like).

The output is a reads file in run_bank.py's schema, so hard_sites.py sorts it as it sorts a node's.
"""
import argparse
import gzip
import hashlib
import html.parser
import json
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "popular-sites"))
import run_bank  # noqa: E402

TIMEOUT_SECS = 30
MAX_BYTES = 8 * 1024 * 1024
# A desktop Chrome's navigation headers, as a scraper copies them. Fixed so a rerun sends the same request.
HEADERS = {
    "User-Agent": "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
    "Accept": "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
    "Accept-Language": "en-US,en;q=0.9",
    "Accept-Encoding": "gzip, deflate",
}
BLOCK_TAGS = {"p", "div", "li", "tr", "td", "th", "br", "h1", "h2", "h3", "h4", "h5", "h6", "a", "article", "section",
              "header", "footer", "nav", "ul", "ol", "span", "option", "dt", "dd", "figcaption", "button", "label"}
HIDDEN_TAGS = {"script", "style", "noscript", "template", "svg", "head"}
JSON_SCRIPT = re.compile(r"json", re.I)


class PageReader(html.parser.HTMLParser):
    """The title, the visible text (a line per block) and every JSON object the page carries in a script tag."""

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.title, self.lines, self.state = "", [], []
        self._hidden, self._in_title, self._script, self._buf, self._line = 0, False, None, [], []

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "title":
            self._in_title = True
        if tag == "script":
            kind = attrs.get("type") or ""
            self._script = "json" if JSON_SCRIPT.search(kind) or attrs.get("id") == "__NEXT_DATA__" else "code"
            self._buf = []
        if tag in HIDDEN_TAGS:
            self._hidden += 1
        if tag in BLOCK_TAGS:
            self._flush()

    def handle_endtag(self, tag):
        if tag == "title":
            self._in_title = False
        if tag == "script" and self._script == "json":
            try:
                self.state.append(json.loads("".join(self._buf)))
            except ValueError:
                pass
        if tag == "script":
            self._script, self._buf = None, []
        if tag in HIDDEN_TAGS and self._hidden:
            self._hidden -= 1
        if tag in BLOCK_TAGS:
            self._flush()

    def handle_data(self, data):
        if self._script is not None:
            self._buf.append(data)
            return
        if self._in_title:
            self.title += data
            return
        if not self._hidden:
            self._line.append(data)

    def _flush(self):
        text = " ".join(" ".join(self._line).split())
        if text:
            self.lines.append(text)
        self._line = []

    def close(self):
        super().close()
        self._flush()


def read_page(body):
    """What a plain fetch can read of a page: {"title", "text", "state"}, the shape run_bank.read_answer reads a page in."""
    reader = PageReader()
    try:
        reader.feed(body)
        reader.close()
    except Exception:  # noqa: BLE001: a page that breaks the parser is read as far as it went
        pass
    return {"title": " ".join(reader.title.split()), "text": "\n".join(reader.lines), "state": reader.state or None}


def decode(raw, encoding, charset):
    if encoding == "gzip":
        raw = gzip.decompress(raw)
    elif encoding == "deflate":
        try:
            raw = zlib.decompress(raw)
        except zlib.error:
            raw = zlib.decompress(raw, -zlib.MAX_WBITS)
    return raw.decode(charset or "utf-8", "replace")


def fetch(url, opener=None):
    """(status, page text or None, error words or None). Status 0 is no answer at all."""
    request = urllib.request.Request(url, headers=HEADERS)
    try:
        with (opener or urllib.request.urlopen)(request, timeout=TIMEOUT_SECS) as reply:
            raw = reply.read(MAX_BYTES)
            return reply.status, decode(raw, reply.headers.get("Content-Encoding"), reply.headers.get_content_charset()), None
    except urllib.error.HTTPError as e:
        try:
            body = decode(e.read(MAX_BYTES), e.headers.get("Content-Encoding"), e.headers.get_content_charset())
        except Exception:  # noqa: BLE001: an error page that can't be read is still a refusal
            body = ""
        return e.code, body, f"the site answered {e.code} {e.reason}"
    except Exception as e:  # noqa: BLE001: a timeout, a reset, a TLS refusal: no answer
        return 0, None, f"timeout or no answer: {type(e).__name__}: {str(e)[:200]}"


def unsend(case, sent):
    """The value a route input carried, back as the case's own value (run_bank.as_sent, reversed)."""
    if not case.get("space"):
        return sent
    after = re.search(r"\{q\}([^/?]*)", case["url"])
    tail = after.group(1) if after else ""
    if tail and sent.endswith(tail):
        sent = sent[: -len(tail)]
    return sent.replace(case["space"], " ")


class HttpNode:
    """Stands where run_bank.py's Node stands, for one case: a `do` is a GET of the case's address, and the "route" it
    learns is that address with the value as its input. A refusal is answered as the node answers one (`ok: false` with
    the site's words), so run_bank's rule sorts it the same way."""

    def __init__(self, case, opener=None):
        self.case, self.opener, self.route = case, opener, None

    def _answer(self, url, how):
        status, body, error = fetch(url, self.opener)
        if status == 0:
            return 0, {"error": error}
        if self.route is None:
            parts = urllib.parse.urlsplit(self.case["url"])
            self.route = {
                "id": "http-" + hashlib.sha256(self.case["url"].encode()).hexdigest()[:16],
                "method": "GET", "site": parts.hostname, "write": False,
                "path": parts.path + (f"?{parts.query}" if parts.query else ""),
                "inputs": [{"name": "q", "default": self.case["values"][0]}],
            }
        data = read_page(body or "")
        result = {"ok": 200 <= status < 300, "data": data, "browser": False}
        if not result["ok"]:
            result["error"] = error + (" too many requests" if status == 429 else "")
        return (429 if status == 429 else 200), {"how": how, "route": self.route, "result": result}

    def routes(self):
        return [self.route] if self.route else []

    def do(self, goal, url):
        return self._answer(url, "called" if self.route else "learned")

    def call(self, route_id, inputs):
        status, reply = self._answer(run_bank.url_for(self.case, unsend(self.case, inputs["q"])), "called")
        if status == 0:
            return 0, reply
        return status, reply["result"]


def run(cases, sites, seed, samples=None, gap=run_bank.GAP_SECS, opener=None):
    doc = {"schema_version": 2, "config": "http", "seed": seed, "nonsense": run_bank.nonsense_value(seed), "sites": [], "judgments": []}
    files = run_bank.Files()
    for name in sites:
        if samples:  # a site named with a path (uniqlo.com/sg) keeps its answers one folder down
            (Path(samples) / f"{name}.json").parent.mkdir(parents=True, exist_ok=True)
        started = time.monotonic()
        site = run_bank.run_site(HttpNode(cases[name], opener), cases[name], doc["nonsense"], files, samples, gap=gap, browser_program=None)
        site["registrable"] = run_bank.registrable(cases[name])
        site["seconds"] = round(time.monotonic() - started, 1)
        doc["sites"].append(site)
    return doc


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--cases", required=True)
    parser.add_argument("--sites", required=True, help="comma-separated")
    parser.add_argument("--seed", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--samples")
    args = parser.parse_args(argv)
    cases = {c["site"]: c for c in json.loads(Path(args.cases).read_text())["cases"]}
    doc = run(cases, [s for s in args.sites.split(",") if s], args.seed, args.samples)
    run_bank.save(args.out, doc)
    for site in doc["sites"]:
        print(site["site"], run_bank.judge_site(site["checks"]), ", ".join(f"{c['step']}:{c.get('outcome')}" for c in site["checks"]))
    return 0


if __name__ == "__main__":
    sys.exit(main())
