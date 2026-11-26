#!/usr/bin/env python3
"""Store and recall small, route-backed Unbrowse observations on this machine."""

import argparse
from contextlib import closing
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import sqlite3
import sys
from urllib.parse import parse_qsl, urlsplit


MAX_INPUT = 1_000_000
MAX_SNAPSHOT = 64_000
MAX_VIEWS = 100
MAX_REVISIONS = 50
MAX_ROWS = 200
MAX_FIELDS = 12
MISSING = object()
NAME = re.compile(r"[a-z0-9][a-z0-9_-]{0,63}\Z")
SECRET = re.compile(
    r"(?:^|[^a-z])(?:password|passcode|cookie|authorization|credentials?|tokens?|secrets?|"
    r"session[_-]?id|api[_-]?key|signature|cvv)(?:$|[^a-z])", re.I
)

SCHEMA = """
    CREATE TABLE IF NOT EXISTS views (
        view TEXT PRIMARY KEY, label TEXT NOT NULL, binding TEXT NOT NULL,
        head INTEGER, checked_at TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS observations (
        id INTEGER PRIMARY KEY AUTOINCREMENT, view TEXT NOT NULL REFERENCES views(view),
        recorded_at TEXT NOT NULL, records TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS observations_by_view ON observations(view, id);
    CREATE VIRTUAL TABLE IF NOT EXISTS recall USING fts5(view UNINDEXED, label, content);
"""


class Problem(ValueError):
    pass


def require(condition, message):
    if not condition:
        raise Problem(message)


def encoded(value):
    return json.dumps(value, ensure_ascii=True, sort_keys=True, separators=(",", ":"), allow_nan=False)


def short_text(value, name, maximum=512):
    require(isinstance(value, str) and 0 < len(value) <= maximum, f"invalid {name}")
    return value


def name(value, label):
    require(isinstance(value, str) and NAME.fullmatch(value), f"invalid {label}; use a lowercase identifier")
    return value


def clean_value(value):
    require(
        not isinstance(value, str)
        or (len(value) <= 512 and not re.search(r"vault:|\{session\}|^bearer\s", value, re.I)),
        "a selected value is oversized or contains a credential reference",
    )
    require(value is None or type(value) in (str, int, float, bool), "selected fields must be scalars")
    return value


def sensitive_name(value):
    return bool(SECRET.search(re.sub(r"(?<=[a-z0-9])(?=[A-Z])", "_", value)))


def unambiguous_object(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "duplicate JSON property")
    return result


def pointer(value):
    require(isinstance(value, str) and len(value) <= 256 and (not value or value.startswith("/")),
            "use JSON Pointers such as /items or /title")
    require(re.search(r"~(?![01])", value) is None, "invalid JSON Pointer escape")
    parts = [part.replace("~1", "/").replace("~0", "~") for part in value.split("/")[1:]]
    require(not any(sensitive_name(part) for part in parts), "a selector names a credential field")
    return parts


def select(value, path):
    for key in pointer(path):
        if isinstance(value, dict):
            value = value.get(key, MISSING)
        elif isinstance(value, list) and re.fullmatch(r"0|[1-9][0-9]{0,3}", key):
            index = int(key)
            value = value[index] if index < len(value) else MISSING
        else:
            return MISSING
    return value


def binding_for(request, reply):
    route = reply.get("route")
    result = reply.get("result")
    require(reply.get("how") in ("learned", "called") and isinstance(route, dict),
            "expected a learned or called unbrowse_do reply with a route")
    require(route.get("write") is False and not route.get("also_sends"), "expected a read route")
    require(isinstance(result, dict) and result.get("ok") is True and not result.get("truncated")
            and not result.get("ignored_inputs") and "data" in result,
            "expected a successful reply with data, without truncation or ignored inputs")

    source = request.get("source")
    require(isinstance(source, dict), "source must contain the URL and goal used for unbrowse_do")
    url = short_text(source.get("url"), "source URL", 2048)
    parsed = urlsplit(url)
    site = short_text(route.get("site"), "route site", 253).lower()
    host = parsed.hostname or ""
    require(parsed.scheme == "https" and (host == site or host.endswith("." + site))
            and parsed.username is None and not parsed.fragment and "\\" not in url,
            "use an HTTPS source URL for the route site without user information or a fragment")
    for key, value in parse_qsl(parsed.query, keep_blank_values=True):
        require(not sensitive_name(key), "source URL contains a credential parameter")
        clean_value(value)
    goal = short_text(source.get("goal"), "source goal")
    inputs = source.get("inputs", {})
    require(isinstance(inputs, dict) and len(inputs) <= MAX_FIELDS, "invalid source inputs")
    for key, value in inputs.items():
        require(not sensitive_name(key) and isinstance(value, str), "only nonsecret string inputs may be kept")
        clean_value(value)

    source_fields = source.get("fields", [])
    require(isinstance(source_fields, list) and len(source_fields) <= MAX_FIELDS, "invalid requested fields")
    for field in source_fields:
        short_text(field, "requested field", 256)
        require(not sensitive_name(field), "a requested field names a credential")
    fields = request.get("fields")
    rows = request.get("rows", "")
    key = request.get("key")
    require(isinstance(fields, list) and 0 < len(fields) <= MAX_FIELDS, "select one to twelve fields")
    for field in [rows, *fields]:
        pointer(field)
    require(len(set(fields)) == len(fields) and all(fields), "select distinct named fields")
    if key is not None:
        pointer(key)
        require(key != "", "use a named field as the record key")
    return {
        "route_id": short_text(route.get("id"), "route ID", 128), "site": site,
        "source": {"url": url, "goal": goal, "inputs": inputs, "fields": source_fields},
        "rows": rows, "key": key, "fields": sorted(fields),
    }, result["data"]


def project(data, binding):
    rows = select(data, binding["rows"])
    if binding["key"] is None:
        require(isinstance(rows, dict), "select an object or supply a key for a collection")
        rows = [rows]
    require(isinstance(rows, list) and len(rows) <= MAX_ROWS, "expected a list of at most 200 records")
    records = {}
    for row in rows:
        key = select(row, binding["key"]) if binding["key"] is not None else "@"
        require(type(key) in (str, int) and key != "", "a record is missing a stable string or integer key")
        key = clean_value(key)
        identifier = encoded(key)
        require(identifier not in records, "duplicate record key")
        fields = {}
        for path in binding["fields"]:
            value = select(row, path)
            if value is not MISSING:
                fields[path] = clean_value(value)
        require(fields, "a record has none of the selected fields")
        records[identifier] = fields
    require(len(encoded(records)) <= MAX_SNAPSHOT, "selected response exceeds the checkpoint budget")
    return records


def difference(before, after):
    return {
        "newly_observed": [json.loads(key) for key in sorted(after.keys() - before.keys())],
        "updated": [
            {"key": json.loads(key), "fields": [
                field for field in sorted(before[key].keys() | after[key].keys())
                if field not in before[key] or field not in after[key]
                or encoded(before[key][field]) != encoded(after[key][field])
            ]}
            for key in sorted(before.keys() & after.keys())
            if encoded(before[key]) != encoded(after[key])
        ],
        "absent_from_latest_response": [json.loads(key) for key in sorted(before.keys() - after.keys())],
    }


def observation(db, identifier):
    item = db.execute("""
        SELECT o.id, o.view, o.recorded_at, o.records, v.label, v.binding
        FROM observations o JOIN views v USING (view) WHERE o.id = ?
    """, (identifier,)).fetchone()
    require(item is not None, "observation unavailable")
    return {
        "observation_id": item["id"], "view": item["view"], "label": item["label"],
        "recorded_at": item["recorded_at"], "binding": json.loads(item["binding"]),
        "records": [{"key": json.loads(key), "fields": fields}
                    for key, fields in json.loads(item["records"]).items()],
    }


def remember(db, request):
    require(isinstance(request, dict) and isinstance(request.get("reply"), dict),
            "pass a JSON object with the unbrowse_do reply")
    view = name(request.get("view"), "view")
    label = short_text(request.get("label"), "label", 160)
    expected = request.get("expected")
    require("expected" in request and (expected is None or type(expected) is int),
            "supply expected as null for a new view or its current observation ID")
    binding, data = binding_for(request, request["reply"])
    records = project(data, binding)
    now = datetime.now(timezone.utc).isoformat()
    with db:
        db.execute("BEGIN IMMEDIATE")
        existing = db.execute("SELECT * FROM views WHERE view = ?", (view,)).fetchone()
        if existing is None:
            require(expected is None, "view unavailable")
            require(db.execute("SELECT count(*) FROM views").fetchone()[0] < MAX_VIEWS, "scope view limit reached")
            db.execute("INSERT INTO views VALUES (?, ?, ?, NULL, ?)", (view, label, encoded(binding), now))
            before = {}
        else:
            require(expected == existing["head"], "view has advanced; recall again and get a fresh reply")
            require(existing["binding"] == encoded(binding) and existing["label"] == label,
                    "view binding changed; use a new view for another route, input set or projection")
            before = json.loads(db.execute("SELECT records FROM observations WHERE id = ?", (expected,)).fetchone()[0])
            if encoded(before) == encoded(records):
                db.execute("UPDATE views SET checked_at = ? WHERE view = ?", (now, view))
                return {"view": view, "observation_id": expected, "status": "unchanged", "checked_at": now}
        require(db.execute("SELECT count(*) FROM observations WHERE view = ?", (view,)).fetchone()[0] < MAX_REVISIONS,
                "view checkpoint limit reached")
        identifier = db.execute(
            "INSERT INTO observations(view, recorded_at, records) VALUES (?, ?, ?)", (view, now, encoded(records)),
        ).lastrowid
        db.execute("UPDATE views SET head = ?, checked_at = ? WHERE view = ?", (identifier, now, view))
        db.execute("DELETE FROM recall WHERE view = ?", (view,))
        parts = [view, binding["site"], binding["source"]["goal"]]
        for record_key, fields in records.items():
            parts.append(str(json.loads(record_key)))
            parts.extend(str(value) for value in fields.values() if value is not None)
        db.execute("INSERT INTO recall VALUES (?, ?, ?)", (view, label, " ".join(parts)))
    return {"view": view, "observation_id": identifier, "previous": expected,
            "status": "baseline" if expected is None else "updated", "changes": difference(before, records)}


def recall(db, query, limit, similarity):
    with db:
        db.execute("BEGIN")
        exact = db.execute("SELECT * FROM views WHERE view = ?", (query,)).fetchone()
        if exact:
            return {"views": [preview(exact)], "method": "exact"}
        text_key = encoded(query)
        integer_key = query if re.fullmatch(r"0|-?[1-9][0-9]{0,40}", query) else text_key
        records = db.execute("""
            SELECT v.* FROM views v JOIN observations o ON o.id = v.head
            WHERE json_extract(v.binding, '$.key') IS NOT NULL
            AND EXISTS (SELECT 1 FROM json_each(o.records) WHERE key IN (?, ?))
            ORDER BY v.view LIMIT ?
        """, (text_key, integer_key, limit)).fetchall()
        if records:
            return {"views": [preview(item) for item in records], "method": "exact_record"}
        terms = re.findall(r"[^\W_]+", query.casefold())[:24]
        match = " OR ".join(f'"{word}"' for word in dict.fromkeys(terms))
        lexical = db.execute("""
            SELECT v.* FROM recall JOIN views v USING (view)
            WHERE recall MATCH ? ORDER BY bm25(recall, 0, 3, 1), v.view LIMIT ?
        """, (match, limit)).fetchall() if terms else []
        if similarity is None:
            return {"views": [preview(item) for item in lexical], "method": "lexical"}
        documents = db.execute("""
            SELECT v.*, recall.content FROM recall JOIN views v USING (view) ORDER BY v.view
        """).fetchall()
    ranked = semantic(query, lexical, documents, similarity, limit)
    # Inference runs outside the read transaction. Discard withdrawn or outdated hits.
    with db:
        db.execute("BEGIN")
        heads = dict(db.execute("SELECT view, head FROM views"))
        visible = [preview(item) for item in ranked if heads.get(item["view"]) == item["head"]]
    return {"views": visible, "method": "hybrid",
            "semantic_projection_chars": 1200}


def preview(item):
    binding = json.loads(item["binding"])
    return {"view": item["view"], "label": item["label"], "observation_id": item["head"],
            "checked_at": item["checked_at"], "route_id": binding["route_id"], "site": binding["site"]}


def semantic(query, lexical, documents, similarity, limit):
    if not documents:
        return []
    try:
        from fastembed import TextEmbedding
        model = TextEmbedding("sentence-transformers/all-MiniLM-L6-v2", threads=2, local_files_only=True)
        query_vector = next(model.embed([query]))
        vectors = model.embed(f'{item["label"]} {item["content"]}'[:1200] for item in documents)
        scored = sorted(zip(documents, (float(vector @ query_vector) for vector in vectors)),
                        key=lambda pair: (-pair[1], pair[0]["view"]))
    except (ImportError, OSError, ValueError, RuntimeError) as error:
        raise Problem("local MiniLM unavailable; use lexical recall or set up FastEmbed") from error
    dense = [item for item, score in scored if score >= similarity]
    if not lexical or limit == 1:
        return (lexical or dense)[:limit]
    combined = [lexical[0], *dense[:1], *lexical[1:], *dense[1:]]
    return list({item["view"]: item for item in combined}.values())[:limit]


def forget(db, view, expected):
    with db:
        db.execute("BEGIN IMMEDIATE")
        item = db.execute("SELECT head FROM views WHERE view = ?", (view,)).fetchone()
        require(item is not None and item[0] == expected, "view unavailable or has advanced")
        db.execute("DELETE FROM recall WHERE view = ?", (view,))
        db.execute("DELETE FROM observations WHERE view = ?", (view,))
        db.execute("DELETE FROM views WHERE view = ?", (view,))
    return {"view": view, "status": "forgotten"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scope", required=True, help="owner-chosen local account/workspace alias")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("remember", help="read one checkpoint request from stdin")
    search = commands.add_parser("recall")
    search.add_argument("query")
    search.add_argument("--limit", type=int, default=5)
    search.add_argument("--semantic", type=float, metavar="MIN_COSINE")
    commands.add_parser("get").add_argument("observation", type=int)
    compare = commands.add_parser("compare")
    compare.add_argument("before", type=int)
    compare.add_argument("after", type=int)
    remove = commands.add_parser("forget")
    remove.add_argument("view")
    remove.add_argument("expected", type=int)
    args = parser.parse_args()

    os.umask(0o077)
    try:
        scope = name(args.scope, "scope")
        if args.command == "recall":
            require(1 <= args.limit <= 20 and (args.semantic is None or 0 <= args.semantic <= 1),
                    "limit must be 1 to 20 and min cosine must be 0 to 1")
            short_text(args.query, "query")
        home = Path(os.environ.get("UNBROWSE_MEMORY_HOME", Path.home() / ".unbrowse" / "memory-skill"))
        home.mkdir(mode=0o700, parents=True, exist_ok=True)
        with closing(sqlite3.connect(home / f"{scope}.sqlite3", timeout=5)) as db:
            db.row_factory = sqlite3.Row
            db.execute("PRAGMA foreign_keys = ON")
            db.executescript(SCHEMA)
            if args.command == "remember":
                raw = sys.stdin.buffer.read(MAX_INPUT + 1)
                require(len(raw) <= MAX_INPUT, "input exceeds the reply budget")
                result = remember(db, json.loads(raw, object_pairs_hook=unambiguous_object))
            elif args.command == "recall":
                result = recall(db, args.query, args.limit, args.semantic)
            elif args.command == "get":
                result = observation(db, args.observation)
            elif args.command == "compare":
                with db:
                    db.execute("BEGIN")
                    before = observation(db, args.before)
                    after = observation(db, args.after)
                    require(before["view"] == after["view"], "observations belong to different views")
                    result = {"before": args.before, "after": args.after, "view": before["view"],
                              "changes": difference(*({encoded(row["key"]): row["fields"]
                                                       for row in item["records"]} for item in (before, after)))}
            else:
                result = forget(db, name(args.view, "view"), args.expected)
            print(encoded(result))
    except Problem as error:
        print(encoded({"error": str(error)}), file=sys.stderr)
        return 1
    except (ValueError, UnicodeError, OverflowError, RecursionError):
        print(encoded({"error": "invalid JSON or unsupported value"}), file=sys.stderr)
        return 1
    except (OSError, sqlite3.Error):
        print(encoded({"error": "could not open or update the local memory store (requires SQLite FTS5)"}), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
