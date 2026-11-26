"""Exercise the optional memory skill through its shipped command line."""

import copy
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[3]
HELPER = ROOT / "skills" / "unbrowse-memory" / "scripts" / "memory.py"


def answer(items, expected=None):
    return {
        "view": "release", "label": "Open release issues", "expected": expected,
        "source": {"url": "https://example.com/issues?state=open", "goal": "Read open release issues",
                   "inputs": {"state": "open"}, "fields": ["items[].id", "items[].title", "items[].state"]},
        "rows": "/items", "key": "/id", "fields": ["/title", "/state"],
        "reply": {"how": "learned", "route": {"id": "route-a", "site": "example.com", "write": False},
                  "result": {"ok": True, "data": {"items": items, "internal": "excluded-canary"}}},
    }


def issue(key, title, state="open"):
    return {"id": key, "title": title, "state": state}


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

        same = self.cli("remember", request=answer([issue("7", "Another issue"), issue(7, "Workspace chooser loops")], initial))
        self.assertEqual((same["status"], same["observation_id"]), ("unchanged", initial))
        next_item = self.cli("remember", request=answer([issue(7, "Workspace chooser loops", "closed"), issue(8, "Third")], initial))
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
        baseline = self.cli("remember", request=request)["observation_id"]

        def reject(change, message):
            candidate = copy.deepcopy(request)
            candidate["expected"] = baseline
            change(candidate)
            self.assertIn(message, self.cli("remember", request=candidate, succeeds=False)["error"])

        reject(lambda r: r["reply"]["route"].update(write=True), "expected a read route")
        reject(lambda r: r["reply"]["route"].update(also_sends=[{"method": "POST"}]), "expected a read route")
        reject(lambda r: r["reply"]["result"].update(truncated={"bytes": 100}), "truncation")
        reject(lambda r: r["reply"]["result"].update(ok=False), "successful")
        reject(lambda r: r["reply"]["result"].update(ignored_inputs=["state"]), "ignored inputs")
        reject(lambda r: r["reply"]["route"].update(id="route-replacement"), "binding changed")
        reject(lambda r: r["source"]["inputs"].update(state="closed"), "binding changed")
        reject(lambda r: r.update(fields=["/accessToken"]), "credential field")
        reject(lambda r: r["source"].update(url="https://example.com/issues?accessToken=canary"), "credential parameter")
        reject(lambda r: r["reply"]["result"]["data"]["items"][0].update(title="vault:session:canary"), "credential reference")
        reject(lambda r: r["reply"]["result"]["data"]["items"].append(issue(7, "Duplicate")), "duplicate record key")
        reject(lambda r: r.update(expected=baseline + 1), "view has advanced")
        self.assertEqual(self.cli("recall", "release")["views"][0]["observation_id"], baseline)


if __name__ == "__main__":
    unittest.main(verbosity=2)
