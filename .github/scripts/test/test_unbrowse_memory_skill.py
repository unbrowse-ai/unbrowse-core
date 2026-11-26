"""Exercise the optional memory skill through its shipped command line."""

import copy
import json
import os
import sqlite3
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from urllib.parse import urlsplit


ROOT = Path(__file__).resolve().parents[3]
HELPER = ROOT / "skills" / "unbrowse-memory" / "scripts" / "memory.py"


def answer(items, expected=None):
    return {
        "view": "release", "label": "Open release issues",
        **(expected_check(expected) if expected else {"expected": None}),
        "source": {"url": "https://example.com/issues?state=open", "goal": "Read open release issues",
                   "inputs": {"state": "open"}, "fields": ["items[].id", "items[].title", "items[].state"]},
        "rows": "/items", "key": "/id", "fields": ["/title", "/state"],
        "reply": {"how": "learned", "route": {"id": "route-a", "site": "example.com", "write": False,
                                               "inputs": [{"name": "state", "secret": False}]},
                  "result": {"ok": True, "data": {"items": items, "internal": "excluded-canary"}}},
    }


def expected_check(receipt):
    return {"expected": receipt["observation_id"], "expected_checked_at": receipt["checked_at"]}


def issue(key, title, state="open"):
    return {"id": key, "title": title, "state": state}


def inspect(request, endpoint, **metadata):
    route = request["reply"]["route"]
    request["inspection"] = {"route": {**route, "inputs": route.get("inputs", []), **metadata},
                             "steps": [{"method": "GET", "url": endpoint}]}
    url = urlsplit(endpoint)
    request["reply"]["result"]["answer_origin"] = f"{url.scheme}://{url.netloc}"


class UnbrowseMemorySkill(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)

    def cli(self, *args, request=None, scope="work", succeeds=True):
        result = subprocess.run(
            [sys.executable, "-I", str(HELPER), "--scope", scope, *map(str, args)],
            input=json.dumps(request) if request is not None else "",
            capture_output=True, text=True, timeout=10,
            env={**os.environ, "UNBROWSE_MEMORY_HOME": self.tmp.name},
        )
        self.assertEqual(result.returncode, 0 if succeeds else 1, result.stderr)
        return json.loads(result.stdout if succeeds else result.stderr)

    def test_an_unchanged_read_invalidates_an_overlapping_refresh(self):
        request = answer([issue(7, "Open issue")])
        self.cli("remember", request=request)
        view, = self.cli("recall", "release")["views"]
        request.update(expected=view["observation_id"], expected_checked_at=view["checked_at"])
        stale = copy.deepcopy(request)
        stale["reply"]["result"]["data"]["items"][0]["state"] = "closed"
        self.assertEqual(self.cli("remember", request=request)["status"], "unchanged")
        self.assertIn("view has advanced", self.cli("remember", request=stale, succeeds=False)["error"])

    def test_forget_removes_the_views_terms_from_the_database(self):
        marker = "raretombstonecanary"
        stored = self.cli("remember", request=answer([issue(7, marker)]))
        other = answer([issue(8, "Reusable control")])
        other["view"] = "remaining"
        self.cli("remember", request=other)
        db_file = Path(self.tmp.name) / "work.sqlite3"
        self.assertIn(marker.encode(), db_file.read_bytes())
        self.cli("forget", "release", stored["observation_id"])
        self.assertFalse(marker.encode() in db_file.read_bytes(), "a forgotten term still exists on disk")
        self.assertEqual(self.cli("recall", "Reusable")["views"][0]["view"], "remaining")

    def test_remember_recall_and_compare_across_processes(self):
        first = self.cli("remember", request=answer([issue(7, "Workspace chooser loops"), issue("7", "Another issue")]))
        initial = first["observation_id"]
        self.assertEqual(first["status"], "baseline")
        by_id = self.cli("recall", "7")
        self.assertEqual(by_id["method"], "exact_record")
        self.assertEqual(by_id["views"][0]["observation_id"], initial)
        hit, = self.cli("recall", "workspace chooser")["views"]
        self.assertEqual((hit["view"], hit["route_id"], hit["observation_id"]), ("release", "route-a", initial))
        self.assertEqual(self.cli("recall", "workspace chooser", scope="other")["views"], [])
        self.cli("get", initial, scope="other", succeeds=False)
        pinned = self.cli("get", initial)
        self.assertEqual(pinned["binding"]["source"]["inputs"], {"state": "open"})
        self.assertEqual(pinned["binding"]["source"]["fields"][0], "items[].id")
        self.assertNotIn("excluded-canary", json.dumps(pinned))
        self.assertNotIn(b"excluded-canary", (Path(self.tmp.name) / "work.sqlite3").read_bytes())

        same = self.cli("remember", request=answer([issue(7, "Workspace chooser loops"), issue("7", "Another issue")], first))
        self.assertEqual((same["status"], same["observation_id"]), ("unchanged", initial))
        reordered = self.cli("remember", request=answer([issue("7", "Another issue"), issue(7, "Workspace chooser loops")], same))
        self.assertNotEqual(reordered["observation_id"], initial)
        self.assertEqual(reordered["changes"], {"newly_observed": [], "updated": [], "absent_from_latest_response": []})
        self.assertEqual(self.cli("get", reordered["observation_id"])["records"][1]["response_pointer"], "/items/1")
        next_item = self.cli("remember", request=answer([issue(7, "Workspace chooser loops", "closed"), issue(8, "Third")], reordered))
        latest = next_item["observation_id"]
        self.assertEqual(next_item["changes"], {
            "newly_observed": [8], "updated": [{"key": 7, "fields": ["/state"]}],
            "absent_from_latest_response": ["7"],
        })
        self.assertEqual(self.cli("compare", initial, latest)["changes"], next_item["changes"])
        self.assertEqual(self.cli("get", initial), pinned)
        self.assertEqual(self.cli("recall", "release")["views"][0]["observation_id"], latest)
        self.cli("forget", "release", initial, succeeds=False)
        self.assertEqual(self.cli("forget", "release", latest)["status"], "forgotten")
        self.cli("get", initial, succeeds=False)
        self.assertEqual(self.cli("recall", "workspace chooser")["views"], [])

    def test_rejects_uncertain_replies_sensitive_fields_and_stale_writes(self):
        request = answer([issue(7, "Workspace chooser loops")])
        baseline = self.cli("remember", request=request)

        def reject(change, message):
            candidate = copy.deepcopy(request)
            candidate.update(expected_check(baseline))
            change(candidate)
            self.assertIn(message, self.cli("remember", request=candidate, succeeds=False)["error"])

        reject(lambda r: r["reply"]["route"].update(write=True), "expected a read route")
        reject(lambda r: r["reply"]["route"].update(also_sends=[{"method": "POST"}]), "expected a read route")
        reject(lambda r: r["reply"]["result"].update(truncated={"bytes": 100}), "truncation")
        reject(lambda r: r["reply"]["result"].update(ok=False), "successful")
        reject(lambda r: r["reply"]["result"].update(ignored_inputs=["state"]), "ignored inputs")
        reject(lambda r: r["reply"]["result"].update(answer_route_id="different-route"), "not verified for the standing route")
        reject(lambda r: r["reply"]["route"].update(id="route-replacement"), "binding changed")
        reject(lambda r: r["source"]["inputs"].update(state="closed"), "binding changed")
        def add_secret(r):
            r["source"]["inputs"]["pin"] = "test-only-canary"
            r["reply"]["route"]["inputs"].append({"name": "pin", "secret": True})

        reject(add_secret, "route marks an input as secret")
        self.assertNotIn(b"test-only-canary", (Path(self.tmp.name) / "work.sqlite3").read_bytes())
        aliased = answer([issue(7, "Workspace chooser loops")])
        aliased.update(view="aliased")
        add_secret(aliased)
        aliased["source"]["inputs"] = {"lookup": aliased["source"]["inputs"]["pin"]}
        self.assertIn("could be an alias for a secret input", self.cli("remember", request=aliased, succeeds=False)["error"])
        aliased["source"].update(inputs={}, url="https://example.com/issues/test-only-canary")
        self.assertIn("secret route input in its path", self.cli("remember", request=aliased, succeeds=False)["error"])
        self.assertNotIn(b"test-only-canary", (Path(self.tmp.name) / "work.sqlite3").read_bytes())
        reject(lambda r: r.update(fields=["/accessToken"]), "credential field")
        reject(lambda r: r["source"].update(url="https://example.com/issues?accessToken=canary"), "credential parameter")
        reject(lambda r: r["reply"]["result"]["data"]["items"][0].update(title="vault:session:canary"), "credential reference")
        reject(lambda r: r["reply"]["result"]["data"]["items"].append(issue(7, "Duplicate")), "duplicate record key")
        reject(lambda r: r.update(expected=baseline["observation_id"] + 1), "view has advanced")
        self.assertEqual(self.cli("recall", "release")["views"][0]["observation_id"], baseline["observation_id"])


    def graph_views(self):
        orders = answer([{"id": 7, "product_id": 91, "title": "Open order"}])
        orders.update(view="orders", fields=["/product_id", "/title"])
        orders["source"]["url"] = "https://shop.example.com/orders?state=open"
        orders["reply"]["route"]["site"] = "api.example.com"
        products = answer([{"id": 91, "sku": "a-91", "recalled": True}])
        products.update(view="products", fields=["/sku", "/recalled"])
        products["source"] = {"url": "https://shop.example.com/products", "goal": "Read recorded products"}
        products["reply"]["route"].update(id="route-products", site="api.example.com")
        inspect(orders, "https://api.example.com/orders")
        inspect(products, "https://api.example.com:443/products")
        rule = {"name": "order-product", "from": {"view": "orders", "field": "/product_id"},
                "to": {"view": "products", "field": "/id", "source": products["source"]}}
        return orders, products, rule

    def test_graph_uses_typed_references_and_exact_historical_citations(self):
        orders, products, rule = self.graph_views()
        order = self.cli("remember", request=orders)["observation_id"]
        filtered = copy.deepcopy(rule)
        filtered["to"]["source"]["url"] += "/unverified-path"
        filtered["to"]["source"]["inputs"] = {"lookup": "unverified-argument"}
        stored = self.cli("link", request=filtered)
        self.assertNotIn("source", stored["to"])
        self.assertNotIn(b"unverified-path", (Path(self.tmp.name) / "work.sqlite3").read_bytes())
        self.assertNotIn(b"unverified-argument", (Path(self.tmp.name) / "work.sqlite3").read_bytes())
        db = sqlite3.connect(Path(self.tmp.name) / "work.sqlite3")
        try:
            with db:
                db.execute("UPDATE graph_links SET rule = ? WHERE name = ?", (json.dumps(filtered), rule["name"]))
                db.execute("PRAGMA user_version = 0")
        finally:
            db.close()
        self.assertNotIn("source", self.cli("links")["links"][0]["to"])
        self.assertNotIn(b"unverified-path", (Path(self.tmp.name) / "work.sqlite3").read_bytes())
        self.cli("link", request=rule)
        self.assertEqual(self.cli("links")["links"][0]["name"], "order-product")
        missing = self.cli("graph", "order-product")
        self.assertEqual(missing["records"][0]["status"], "target_unobserved")
        self.assertEqual(missing["next_read"], {"view": "products", "api_origin": "https://api.example.com"})
        self.assertEqual(missing["records"][0]["from"]["pointer"], "/items/0/product_id")

        other = self.cli("remember", request=products, scope="other")
        self.assertEqual(other["status"], "baseline")
        self.assertEqual(self.cli("graph", "order-product")["records"][0]["status"], "target_unobserved")
        products["reply"]["result"]["data"]["items"][0]["id"] = "91"
        wrong_type = self.cli("remember", request=products)
        self.assertEqual(self.cli("graph", "order-product")["records"][0]["status"], "target_not_matched")
        products.update(expected_check(wrong_type))
        products["reply"]["result"]["data"]["items"][0]["id"] = 91
        saved = self.cli("remember", request=products)
        product = saved["observation_id"]

        edge, = self.cli("graph", "order-product")["records"]
        self.assertEqual(edge["status"], "linked")
        self.assertEqual(edge["from"]["observation_id"], order)
        self.assertEqual(edge["to"]["observation_id"], product)
        self.assertEqual(edge["to"]["pointer"], "/items/0/id")
        self.assertEqual(edge["to"]["fields"]["/recalled"], {"pointer": "/items/0/recalled", "value": True})
        self.assertEqual(self.cli("get", product)["api_origin"], "https://api.example.com")

        products.update(expected_check(saved))
        products["reply"]["result"]["data"]["items"].insert(0, {"id": 88, "sku": "a-88", "recalled": False})
        products["reply"]["result"]["data"]["items"][1]["recalled"] = False
        latest = self.cli("remember", request=products)["observation_id"]
        current, = self.cli("graph", "order-product")["records"]
        self.assertEqual(current["to"]["pointer"], "/items/1/id")
        self.assertFalse(current["to"]["fields"]["/recalled"]["value"])
        historical, = self.cli("graph", "order-product", "--source", order, "--target", product)["records"]
        self.assertEqual(historical, edge)
        self.cli("forget", "products", latest)
        self.assertEqual(self.cli("links")["links"], [])
        self.cli("graph", "order-product", succeeds=False)

    def test_graph_keeps_the_match_when_details_exceed_the_reply_budget(self):
        orders, products, rule = self.graph_views()
        row = products["reply"]["result"]["data"]["items"][0]
        for index in range(4):
            field = f"detail{index}"
            row[field] = "🧱" * 512
            products["fields"].append(f"/{field}")
        self.cli("remember", request=orders)
        saved = self.cli("remember", request=products)
        self.cli("link", request=rule)
        graph = self.cli("graph", "order-product", "--key", 7, "--limit", 1)
        edge, = graph["records"]
        self.assertEqual(graph["omitted"], 0)
        self.assertEqual((edge["status"], edge["from"]["pointer"], edge["to"]["pointer"]),
                         ("linked", "/items/0/product_id", "/items/0/id"))
        self.assertTrue(edge["to"]["fields_omitted"])
        self.assertEqual(self.cli("get", saved["observation_id"])["records"][0]["fields"]["/detail0"], "🧱" * 512)

    def test_graph_reobserves_legacy_checkpoints_and_reports_partial_coverage(self):
        orders, products, rule = self.graph_views()
        first = self.cli("remember", request=orders)
        initial = first["observation_id"]
        db = sqlite3.connect(Path(self.tmp.name) / "work.sqlite3")
        try:
            with db:
                db.execute("DROP TABLE response_locations")
        finally:
            db.close()
        self.cli("link", request=rule)
        self.assertEqual(self.cli("graph", "order-product")["records"][0]["status"], "source_needs_receipt")
        self.assertNotIn("response_pointer", self.cli("get", initial)["records"][0])
        orders.update(expected_check(first))
        orders["reply"]["result"]["more"] = {"page": 2}
        new = self.cli("remember", request=orders)["observation_id"]
        self.assertNotEqual(initial, new)
        self.cli("remember", request=products)
        result = self.cli("graph", "order-product", "--key", 7)
        self.assertEqual(result["records"][0]["status"], "linked")
        self.assertEqual(result["coverage"], "partial")
        missing = self.cli("graph", "order-product", "--key", '"7"')
        self.assertEqual(missing["reason"], "source_record_not_observed")

    def test_graph_refuses_cross_origin_and_reports_ambiguous_matches(self):
        orders, products, rule = self.graph_views()
        orders["fields"].append("/sku")
        orders["reply"]["result"]["data"]["items"][0]["sku"] = "a-91"
        self.cli("remember", request=orders)
        foreign = copy.deepcopy(rule)
        foreign["name"] = "foreign-product"
        foreign["to"]["view"] = "foreign-products"
        cross_origin = copy.deepcopy(products)
        cross_origin["view"] = "foreign-products"
        cross_origin["reply"]["result"]["answer_origin"] = "https://api.example.com:9443"
        self.cli("link", request=foreign)
        self.cli("remember", request=cross_origin)
        edge, = self.cli("graph", "foreign-product")["records"]
        self.assertEqual(edge["status"], "target_origin_mismatch")
        self.assertNotIn("to", edge)
        self.assertIn("same API origin", self.cli("link", request=foreign, succeeds=False)["error"])
        rule["from"]["field"] = "/sku"
        rule["to"]["field"] = "/sku"
        self.cli("link", request=rule)
        products["reply"]["result"]["data"]["items"].append({"id": 89, "sku": "a-91", "recalled": False})
        self.cli("remember", request=products)
        edge, = self.cli("graph", "order-product")["records"]
        self.assertEqual(edge["status"], "ambiguous")
        self.assertEqual(edge["matches"], 2)
        self.assertNotIn("to", edge)

    def test_network_receipt_uses_matching_inspection_and_joins_local_records(self):
        orders, products, rule = self.graph_views()
        orders["reply"]["result"]["data"]["items"][0]["product_id"] = "OPEN"
        products["reply"]["result"]["data"]["items"][0]["id"] = "OPEN"
        self.cli("remember", request=orders)
        self.cli("link", request=rule)
        entry = "0x" + "a" * 64
        content = "sha256:" + "b" * 64
        inspect(products, "https://api.example.com/products", entry_id=entry, content_id=content)
        reply = products["reply"]
        reply.pop("route")
        reply.update(how="network", entry={"id": entry, "listed_as": {"site": "api.example.com"}})
        reply["result"]["network"] = {"entry_id": entry, "content_id": content}
        unrelated = copy.deepcopy(products)
        unrelated["inspection"]["route"]["content_id"] = "sha256:" + "c" * 64
        self.assertIn("inspection does not identify the network route",
                      self.cli("remember", request=unrelated, succeeds=False)["error"])
        self.cli("remember", request=products)
        joined = self.cli("graph", "order-product")
        self.assertEqual(joined["records"][0]["status"], "linked")
        self.assertEqual(joined["to"]["route_id"], "route-products")

    def test_browser_collection_partial_and_missing_runtime_origin_cannot_join(self):
        orders, products, rule = self.graph_views()
        self.cli("remember", request=orders)
        self.cli("link", request=rule)
        products["reply"]["result"]["browser"] = True
        origin = products["reply"]["result"].pop("answer_origin")
        first = self.cli("remember", request=products)
        self.assertEqual(self.cli("graph", "order-product")["records"][0]["status"], "target_needs_origin")
        products.update(expected_check(first))
        products["reply"]["result"]["answer_origin"] = origin
        self.cli("remember", request=products)
        linked = self.cli("graph", "order-product")
        self.assertEqual(linked["records"][0]["status"], "linked")
        self.assertEqual(linked["coverage"], "partial")

    def test_collection_keeps_keys_when_selected_details_are_missing(self):
        orders, products, rule = self.graph_views()
        self.cli("remember", request=orders)
        self.cli("link", request=rule)
        products["fields"] = ["/recalled"]
        products["reply"]["result"]["data"]["items"][0].pop("recalled")
        products["reply"]["result"]["data"]["items"].append({"id": 92, "recalled": True})
        recorded = self.cli("remember", request=products)["observation_id"]
        data = self.cli("get", recorded)
        self.assertEqual(data["response_coverage"], "partial")
        self.assertEqual([(r["key"], r["fields"]) for r in data["records"]], [(91, {}), (92, {"/recalled": True})])
        graph = self.cli("graph", "order-product")
        self.assertEqual((graph["coverage"], graph["records"][0]["status"]), ("partial", "linked"))

    def test_codex_bundle_installs_memory_and_discovers_it_from_the_main_skill(self):
        home = Path(self.tmp.name) / "home"
        home.mkdir()
        installer = ROOT / "integrations" / "codex" / "install.sh"
        result = subprocess.run(
            ["sh", str(installer)], capture_output=True, text=True, timeout=10,
            env={"HOME": str(home), "PATH": os.environ["PATH"]},
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        installed = home / ".agents" / "skills"
        front_door = (installed / "unbrowse" / "SKILL.md").read_text()
        self.assertIn("`unbrowse-memory` companion", front_door)
        self.assertIn("Which of my open orders contain recalled products?", front_door)
        self.assertIn("Choose the sources, route arguments and relationship fields yourself", front_door)
        companion = installed / "unbrowse-memory"
        self.assertFalse(companion.is_symlink())
        self.assertEqual((companion / "scripts" / "memory.py").read_bytes(), HELPER.read_bytes())
        help_text = subprocess.run(
            [sys.executable, "-I", str(companion / "scripts" / "memory.py"), "--help"],
            capture_output=True, text=True, check=True,
        ).stdout
        self.assertIn("follow one relationship in recorded responses", help_text)


if __name__ == "__main__":
    unittest.main(verbosity=2)
