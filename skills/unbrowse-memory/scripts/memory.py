#!/usr/bin/env python3
"""Store and recall small, route-backed Unbrowse observations on this machine."""

import argparse
from contextlib import closing
from datetime import datetime, timedelta, timezone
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
MAX_LINKS = 100
MAX_GRAPH_BYTES = 24_000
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
    CREATE TABLE IF NOT EXISTS response_locations (
        observation_id INTEGER PRIMARY KEY REFERENCES observations(id) ON DELETE CASCADE,
        pointers TEXT NOT NULL, partial INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS answer_origins (
        observation_id INTEGER PRIMARY KEY REFERENCES observations(id) ON DELETE CASCADE,
        origin TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS graph_links (
        name TEXT PRIMARY KEY, from_view TEXT NOT NULL REFERENCES views(view) ON DELETE CASCADE,
        to_view TEXT NOT NULL, rule TEXT NOT NULL
    );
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


def source_for(source, input_flags=None):
    require(isinstance(source, dict), "source must contain the URL and goal used for unbrowse_do")
    input_flags = input_flags or {}
    secret_inputs = {key.casefold() for key, secret in input_flags.items() if secret}

    def check_input(key):
        require(key.casefold() not in secret_inputs, "the route marks an input as secret")
        require(not secret_inputs or key in input_flags,
                "an argument could be an alias for a secret input; use the route's named nonsecret inputs")

    url = short_text(source.get("url"), "source URL", 2048)
    parsed = urlsplit(url)
    host = parsed.hostname or ""
    require(parsed.scheme == "https" and host and (parsed.port is None or parsed.port > 0)
            and parsed.username is None and not parsed.fragment and "\\" not in url,
            "use an HTTPS source URL without user information or a fragment")
    for key, value in parse_qsl(parsed.query, keep_blank_values=True):
        check_input(key)
        require(not sensitive_name(key), "source URL contains a credential parameter")
        clean_value(value)
    goal = short_text(source.get("goal"), "source goal")
    inputs = source.get("inputs", {})
    require(isinstance(inputs, dict) and len(inputs) <= MAX_FIELDS, "invalid source inputs")
    for key, value in inputs.items():
        check_input(key)
        require(not sensitive_name(key) and isinstance(value, str), "only nonsecret string inputs may be kept")
        clean_value(value)
    require(not secret_inputs or parsed.path in ("", "/"),
            "the source URL could carry a secret route input in its path")

    source_fields = source.get("fields", [])
    require(isinstance(source_fields, list) and len(source_fields) <= MAX_FIELDS, "invalid requested fields")
    for field in source_fields:
        short_text(field, "requested field", 256)
        require(not sensitive_name(field), "a requested field names a credential")
    return {"url": url, "goal": goal, "inputs": inputs, "fields": source_fields}


def input_flags_for(*routes):
    flags = {}
    for route in routes:
        inputs = route.get("inputs", [])
        require(isinstance(inputs, list) and all(isinstance(item, dict) and isinstance(item.get("name"), str)
                                            and type(item.get("secret")) is bool for item in inputs),
                "invalid route input metadata")
        for item in inputs:
            key = item["name"]
            flags[key] = flags.get(key, False) or item["secret"]
    return flags


def answer_origin(value):
    if value is None:
        return None
    endpoint = urlsplit(short_text(value, "answer origin", 2048))
    if endpoint.scheme != "https":
        return None
    port = endpoint.port
    require(endpoint.hostname and endpoint.username is None and not endpoint.query and not endpoint.fragment
            and endpoint.path in ("", "/") and (port is None or port > 0), "invalid HTTPS answer origin")
    host = f"[{endpoint.hostname}]" if ":" in endpoint.hostname else endpoint.hostname
    return f"https://{host}" if port in (None, 443) else f"https://{host}:{port}"


def binding_for(request, reply):
    route = reply.get("route")
    result = reply.get("result")
    require(isinstance(result, dict) and result.get("ok") is True and not result.get("truncated")
            and not result.get("ignored_inputs") and "data" in result,
            "expected a successful reply with data, without truncation or ignored inputs")

    inspection = request.get("inspection")
    inspected_route = inspection.get("route") if isinstance(inspection, dict) else None
    require(inspection is None or isinstance(inspected_route, dict), "expected an unbrowse_inspect reply")
    if reply.get("how") == "network":
        entry, network = reply.get("entry"), result.get("network")
        require(isinstance(entry, dict) and isinstance(network, dict) and inspected_route is not None,
                "inspect the network entry before remembering its reply")
        entry_id = short_text(entry.get("id"), "entry ID", 128)
        content_id = short_text(network.get("content_id"), "content ID", 128)
        require(entry_id == network.get("entry_id") == inspected_route.get("entry_id")
                and content_id == inspected_route.get("content_id"),
                "inspection does not identify the network route that answered")
        route = inspected_route
    else:
        require(reply.get("how") in ("learned", "called") and isinstance(route, dict),
                "expected an unbrowse_do route reply")
        if inspected_route is not None:
            require(inspected_route.get("id") == route.get("id"), "inspection does not identify the route that answered")

    require(route.get("write") is False and not route.get("also_sends")
            and not result.get("also_sends"), "expected a read route")
    route_id = short_text(route.get("id"), "route ID", 128)
    answered_by = result.get("answer_route_id")
    if answered_by is not None or reply.get("picked_by") == "the browser, for this value":
        require(answered_by == route_id, "the captured response was not verified for the standing route")
    site = short_text(route.get("site"), "route site", 253).lower()
    input_flags = input_flags_for(route) if inspected_route is None else input_flags_for(route, inspected_route)
    source = source_for(request.get("source"), input_flags)
    api_origin = answer_origin(result.get("answer_origin"))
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
        "route_id": route_id, "site": site,
        "source": source,
        "rows": rows, "key": key, "fields": sorted(fields),
    }, result, api_origin


def project(data, binding):
    rows = select(data, binding["rows"])
    if binding["key"] is None:
        require(isinstance(rows, dict), "select an object or supply a key for a collection")
        rows = [rows]
    require(isinstance(rows, list) and len(rows) <= MAX_ROWS, "expected a list of at most 200 records")
    records = {}
    locations = {}
    for index, row in enumerate(rows):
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
        require(fields or binding["key"] is not None, "the response contains none of the selected fields")
        records[identifier] = fields
        locations[identifier] = binding["rows"] if binding["key"] is None else f'{binding["rows"]}/{index}'
    require(len(encoded(records)) <= MAX_SNAPSHOT, "selected response exceeds the checkpoint budget")
    return records, locations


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
        SELECT o.id, o.view, o.recorded_at, o.records, v.label, v.binding, r.pointers, r.partial, a.origin
        FROM observations o JOIN views v USING (view)
        LEFT JOIN response_locations r ON r.observation_id = o.id
        LEFT JOIN answer_origins a ON a.observation_id = o.id WHERE o.id = ?
    """, (identifier,)).fetchone()
    require(item is not None, "observation unavailable")
    locations = json.loads(item["pointers"]) if item["pointers"] is not None else {}
    return {
        "response_coverage": ("legacy" if item["partial"] is None else
                              "partial" if item["partial"] else "recorded"),
        **({"api_origin": item["origin"]} if item["origin"] is not None else {}),
        "observation_id": item["id"], "view": item["view"], "label": item["label"],
        "recorded_at": item["recorded_at"], "binding": json.loads(item["binding"]),
        "records": [{"key": json.loads(key), "fields": fields,
                     **({"response_pointer": locations[key]} if key in locations else {})}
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
    binding, result, api_origin = binding_for(request, request["reply"])
    records, locations = project(result["data"], binding)
    partial = bool(result.get("more") or (binding["key"] is not None and result.get("browser") is True)
                   or any(len(values) < len(binding["fields"]) for values in records.values()))
    with db:
        db.execute("BEGIN IMMEDIATE")
        now = datetime.now(timezone.utc)
        existing = db.execute("SELECT * FROM views WHERE view = ?", (view,)).fetchone()
        if existing is None:
            require(expected is None, "view unavailable")
            require(db.execute("SELECT count(*) FROM views").fetchone()[0] < MAX_VIEWS, "scope view limit reached")
            db.execute("INSERT INTO views VALUES (?, ?, ?, NULL, ?)", (view, label, encoded(binding), now.isoformat()))
            before = {}
        else:
            require(expected == existing["head"] and request.get("expected_checked_at") == existing["checked_at"],
                    "view has advanced; recall again and get a fresh reply")
            now = max(now, datetime.fromisoformat(existing["checked_at"]) + timedelta(microseconds=1))
            require(existing["binding"] == encoded(binding) and existing["label"] == label,
                    "view binding changed; use a new view for another route, input set or projection")
            before = json.loads(db.execute("SELECT records FROM observations WHERE id = ?", (expected,)).fetchone()[0])
            previous = db.execute("""
                SELECT partial, pointers, origin FROM response_locations LEFT JOIN answer_origins USING (observation_id)
                WHERE observation_id = ?
            """, (expected,)).fetchone()
            if previous is not None and previous["origin"] is not None:
                require(api_origin == previous["origin"], "use matching route inspection for the view's API origin")
            if (encoded(before) == encoded(records) and previous is not None
                    and previous["partial"] == partial and previous["origin"] == api_origin
                    and previous["pointers"] == encoded(locations)):
                db.execute("UPDATE views SET checked_at = ? WHERE view = ?", (now.isoformat(), view))
                return {"view": view, "observation_id": expected, "status": "unchanged", "checked_at": now.isoformat()}
        require(db.execute("SELECT count(*) FROM observations WHERE view = ?", (view,)).fetchone()[0] < MAX_REVISIONS,
                "view checkpoint limit reached")
        identifier = db.execute(
            "INSERT INTO observations(view, recorded_at, records) VALUES (?, ?, ?)", (view, now.isoformat(), encoded(records)),
        ).lastrowid
        db.execute("INSERT INTO response_locations VALUES (?, ?, ?)", (identifier, encoded(locations), partial))
        if api_origin is not None:
            db.execute("INSERT INTO answer_origins VALUES (?, ?)", (identifier, api_origin))
        db.execute("UPDATE views SET head = ?, checked_at = ? WHERE view = ?", (identifier, now.isoformat(), view))
        db.execute("DELETE FROM recall WHERE view = ?", (view,))
        parts = [view, binding["site"], binding["source"]["goal"]]
        for record_key, fields in records.items():
            parts.append(str(json.loads(record_key)))
            parts.extend(str(value) for value in fields.values() if value is not None)
        db.execute("INSERT INTO recall VALUES (?, ?, ?)", (view, label, " ".join(parts)))
    return {"view": view, "observation_id": identifier, "previous": expected, "checked_at": now.isoformat(),
            "status": "baseline" if expected is None else "updated", "changes": difference(before, records)}



def recorded_view(db, view, identifier=None):
    if identifier is None:
        head = db.execute("SELECT head FROM views WHERE view = ?", (view,)).fetchone()
        if head is None:
            return None
        identifier = head["head"]
    item = observation(db, identifier)
    require(item["view"] == view, "observation belongs to a different view")
    return item


def includes_field(binding, field):
    return field == binding["key"] or field in binding["fields"]


def register_link(db, request):
    require(isinstance(request, dict), "pass a relationship as a JSON object")
    link = name(request.get("name"), "link name")
    left, right = request.get("from"), request.get("to")
    require(isinstance(left, dict) and isinstance(right, dict), "provide from and to objects")
    from_view, to_view = name(left.get("view"), "source view"), name(right.get("view"), "target view")
    require(from_view != to_view, "select two different views")
    from_field, to_field = left.get("field"), right.get("field")
    require(pointer(from_field) and pointer(to_field), "choose named fields for the relationship")
    rule = {"name": link, "from": {"view": from_view, "field": from_field},
            "to": {"view": to_view, "field": to_field}}
    source = source_for(right["source"]) if "source" in right else None
    with db:
        db.execute("BEGIN IMMEDIATE")
        left = recorded_view(db, from_view)
        require(left is not None and includes_field(left["binding"], from_field),
                "remember the source view with its relationship field first")
        right = recorded_view(db, to_view)
        require(right is None or ((source is None or right["binding"]["source"] == source)
                and includes_field(right["binding"], to_field)),
                "the existing target view does not match the declared read and field")
        require(not right or not (left.get("api_origin") and right.get("api_origin"))
                or left["api_origin"] == right["api_origin"], "a relationship must stay within the same API origin")
        previous = db.execute("SELECT rule FROM graph_links WHERE name = ?", (link,)).fetchone()
        if previous is not None:
            require(json.loads(previous["rule"]) == rule, "link already exists with different selectors; use a new name")
            return rule
        require(db.execute("SELECT count(*) FROM graph_links").fetchone()[0] < MAX_LINKS, "scope link limit reached")
        db.execute("INSERT INTO graph_links VALUES (?, ?, ?, ?)", (link, from_view, to_view, encoded(rule)))
    return rule


def link_value(item, row, field):
    value = row["key"] if field == item["binding"]["key"] else row["fields"].get(field)
    if type(value) is int or (isinstance(value, str) and value.strip()):
        return value
    return None


def citation(item, row, field, value):
    result = {"observation_id": item["observation_id"], "key": row["key"]}
    if value is not None and "response_pointer" in row:
        base = row["response_pointer"]
        result.update(pointer=base + field, value=value, fields={
            path: {"pointer": base + path, "value": selected} for path, selected in row["fields"].items()
        })
    return result


def graph(db, link, source_id, target_id, limit, key):
    require(1 <= limit <= 20, "graph limit must be 1 to 20")
    with db:
        db.execute("BEGIN")
        stored = db.execute("SELECT rule FROM graph_links WHERE name = ?", (link,)).fetchone()
        require(stored is not None, "link unavailable")
        rule = json.loads(stored["rule"])
        left, right = rule["from"], rule["to"]
        source = recorded_view(db, left["view"], source_id)
        target = recorded_view(db, right["view"], target_id)
    unavailable = None
    if target is None:
        unavailable = "target_unobserved"
    elif not includes_field(target["binding"], right["field"]):
        unavailable = "target_binding_mismatch"
    elif target["response_coverage"] == "legacy":
        unavailable = "target_needs_receipt"
    elif target.get("api_origin") is None:
        unavailable = "target_needs_origin"
    elif source.get("api_origin") != target["api_origin"]:
        unavailable = "target_origin_mismatch"

    postings = {}
    if unavailable is None:
        for row in target["records"]:
            value = link_value(target, row, right["field"])
            if value is not None:
                postings.setdefault(encoded(value), []).append(row)

    def receipt(item):
        return {key: item[key] for key in ("view", "observation_id", "recorded_at", "response_coverage")} | {
            "route_id": item["binding"]["route_id"], "api_origin": item.get("api_origin")
        }

    rows = source["records"]
    if key is not None:
        rows = [row for row in rows if encoded(row["key"]) == encoded(key)]
    result = {"link": link, "from": receipt(source), "to": receipt(target) if target and
              unavailable != "target_binding_mismatch" else None, "records": [],
              "coverage": "observed", "omitted": len(rows)}
    if key is not None and not rows:
        result.update(coverage="partial", reason="source_record_not_observed")
    if (target_id is None and source_id is None and source.get("api_origin")
            and unavailable in ("target_unobserved", "target_needs_receipt", "target_needs_origin")):
        result["next_read"] = {"view": right["view"], "api_origin": source["api_origin"]}
        if target is not None:
            result["next_read"]["args"] = target["binding"]["source"]
    for row in rows[:limit]:
        value = link_value(source, row, left["field"])
        edge = {"from": citation(source, row, left["field"], value)}
        matches = postings.get(encoded(value), [])
        if "response_pointer" not in row:
            edge["status"] = "source_needs_receipt"
        elif source.get("api_origin") is None:
            edge["status"] = "source_needs_origin"
        elif value is None:
            edge["status"] = "source_key_unavailable"
        elif unavailable is not None:
            edge["status"] = unavailable
        elif not matches:
            edge["status"] = "target_not_matched"
        elif len(matches) > 1:
            edge.update(status="ambiguous", matches=len(matches))
        else:
            edge.update(status="linked", to=citation(target, matches[0], right["field"], value))
        result["records"].append(edge)
        if len(result["records"]) == 1 and len(encoded(result)) > MAX_GRAPH_BYTES - 64:
            # Keep the match and its pointers. Full selected fields remain on the pinned observations.
            for side in (edge["from"], edge.get("to", {})):
                if side.get("fields"):
                    side["fields_omitted"] = len(side.pop("fields"))
            if len(encoded(result)) > MAX_GRAPH_BYTES - 64 and "next_read" in result:
                result["next_read"].pop("args", None)
        if len(encoded(result)) > MAX_GRAPH_BYTES - 64:
            result["records"].pop()
            break
        result["omitted"] -= 1
    if (result["omitted"] or unavailable or source["response_coverage"] != "recorded"
            or (target and target["response_coverage"] != "recorded")
            or any(edge["status"] != "linked" for edge in result["records"])):
        result["coverage"] = "partial"
    return result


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
        # FTS5 keeps deleted terms in its segments until they are replaced. Rebuild from the remaining rows.
        db.execute("INSERT INTO recall(recall) VALUES ('rebuild')")
        db.execute("DELETE FROM graph_links WHERE from_view = ? OR to_view = ?", (view, view))
        db.execute("DELETE FROM observations WHERE view = ?", (view,))
        db.execute("DELETE FROM views WHERE view = ?", (view,))
    return {"view": view, "status": "forgotten"}


def read_request():
    raw = sys.stdin.buffer.read(MAX_INPUT + 1)
    require(len(raw) <= MAX_INPUT, "input exceeds the reply budget")
    return json.loads(raw, object_pairs_hook=unambiguous_object)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scope", required=True, help="owner-chosen local account/workspace alias")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("remember", help="read one checkpoint request from stdin")
    commands.add_parser("link", help="register one declared relationship from JSON on stdin")
    commands.add_parser("links", help="list the configured relationships in this scope")
    walk = commands.add_parser("graph", help="follow one relationship in recorded responses")
    walk.add_argument("link")
    walk.add_argument("--source", type=int, help="source observation ID")
    walk.add_argument("--target", type=int, help="target observation ID")
    walk.add_argument("--key", help="source record key as JSON (integer or quoted string)")
    walk.add_argument("--limit", type=int, default=10)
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
            db.execute("PRAGMA secure_delete = ON")
            db.executescript(SCHEMA)
            if db.execute("PRAGMA user_version").fetchone()[0] < 2:
                with db:
                    db.execute("""UPDATE graph_links SET rule = json_remove(rule, '$.to.source')
                                  WHERE json_type(rule, '$.to.source') IS NOT NULL""")
                    db.execute("INSERT INTO recall(recall) VALUES ('rebuild')")
                    db.execute("PRAGMA user_version = 2")
            if args.command == "remember":
                result = remember(db, read_request())
            elif args.command == "link":
                result = register_link(db, read_request())
            elif args.command == "links":
                result = {"links": [json.loads(row["rule"]) for row in
                                    db.execute("SELECT rule FROM graph_links ORDER BY name")]}
            elif args.command == "graph":
                key = None
                if args.key is not None:
                    key = json.loads(short_text(args.key, "source record key"))
                    require(type(key) in (int, str), "source key must be an integer or string")
                result = graph(db, name(args.link, "link"), args.source, args.target, args.limit, key)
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
