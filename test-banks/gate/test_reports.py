"""Every site bug a customer reported has a gate-bank task that carries its source (UNB-300, requirement e).

Run: python3 -m unittest discover -s test-banks/gate -p 'test_*.py' -v
"""
import json
import pathlib
import re
import unittest
from urllib.parse import urlparse

HERE = pathlib.Path(__file__).resolve().parent
QA_SOURCE = re.compile(r"-qa-\d{4}-\d{2}-\d{2}$")
LINK = re.compile(r"^(telegram:\S+/\d+|https://linear\.app/\S+)$")


def on_site(url, site):
    host = (urlparse(url).hostname or "").lower()
    return host == site or host.endswith("." + site)


def problems(ledger, bank):
    """What is wrong with the ledger against the bank: one line per fault, naming the site."""
    tasks = {t["id"]: t for t in bank["tasks"]}
    named = set()
    out = []
    for rep in ledger["reports"]:
        site = rep.get("site", "?")
        ids = rep.get("tasks") or []
        named.update(ids)
        if not ids:
            out.append(f"{site}: reported ({rep.get('said')}) and no task names it")
        for i in ids:
            if i not in tasks:
                out.append(f"{site}: task {i} is not in bank.json")
        found = [tasks[i] for i in ids if i in tasks]
        if found and not any(on_site(t["url"], site) for t in found):
            out.append(f"{site}: no task of {ids} has a url on that site")
        if not any(LINK.match(s) for s in rep.get("source") or []):
            out.append(f"{site}: the report carries no telegram: or linear.app source link")
        for t in found:
            if not QA_SOURCE.search(t.get("source", "")):
                out.append(f"{site}: task {t['id']} has source {t.get('source')!r}, not a person's QA (<person>-qa-YYYY-MM-DD)")
    for t in bank["tasks"]:
        if QA_SOURCE.search(t.get("source", "")) and t["id"] not in named:
            out.append(f"{t['id']}: from {t['source']} but no report in reports.json names it")
    return out


class ReportedSites(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.ledger = json.loads((HERE / "reports.json").read_text())
        cls.bank = json.loads((HERE / "bank.json").read_text())

    def only(self, needle):
        return [p for p in problems(self.ledger, self.bank) if needle in p]

    def test_every_reported_site_has_a_bank_task(self):
        found = [p for p in problems(self.ledger, self.bank)
                 if "no task" in p or "not in bank.json" in p or "no url on that site" in p or "url on that site" in p]
        self.assertEqual(found, [])

    def test_every_reported_task_carries_its_source(self):
        found = [p for p in problems(self.ledger, self.bank) if "source" in p]
        self.assertEqual(found, [])

    def test_a_task_from_a_persons_qa_is_in_the_ledger(self):
        found = [p for p in problems(self.ledger, self.bank) if "no report in reports.json" in p]
        self.assertEqual(found, [])

    def test_a_reported_site_with_no_task_fails(self):
        ledger = {"reports": [{"site": "example-shop.test", "said": "returns nothing", "by": "Steve",
                               "date": "2026-11-24", "source": ["telegram:steve/1"], "tasks": []}]}
        found = problems(ledger, {"tasks": []})
        self.assertTrue(any(p.startswith("example-shop.test") for p in found), found)

    def test_a_task_on_another_site_does_not_cover_a_reported_site(self):
        bank = {"tasks": [{"id": "x:a", "source": "steve-qa-2026-11-24", "url": "https://other.test/"}]}
        ledger = {"reports": [{"site": "example-shop.test", "said": "x", "by": "Steve", "date": "2026-11-24",
                               "source": ["https://linear.app/unbrowse/issue/UNB-300"], "tasks": ["x:a"]}]}
        self.assertTrue(any("example-shop.test" in p for p in problems(ledger, bank)))

    def test_a_qa_task_with_no_report_fails(self):
        bank = {"tasks": [{"id": "x:a", "source": "steve-qa-2026-11-24", "url": "https://a.test/"}]}
        self.assertTrue(any(p.startswith("x:a") for p in problems({"reports": []}, bank)))

    def test_a_report_with_no_source_link_fails(self):
        bank = {"tasks": [{"id": "x:a", "source": "steve-qa-2026-11-24", "url": "https://a.test/"}]}
        ledger = {"reports": [{"site": "a.test", "said": "x", "tasks": ["x:a"], "source": []}]}
        self.assertTrue(any("source link" in p for p in problems(ledger, bank)))


if __name__ == "__main__":
    unittest.main()
