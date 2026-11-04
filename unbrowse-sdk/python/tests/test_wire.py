"""The client's hand-written layer against the manifest's own types (``unbrowse.wire``): every field a model reads is a
field of the record the manifest gives it, and every enum the client spells out is the manifest's. A node that renames
a field fails here, rather than reading as left out in use."""

import typing
import unittest

import support  # noqa: F401 - puts this tree's src on the path

from unbrowse import client, wire
from unbrowse.models import account, browse, call, do, feedback, route


class Reading(dict):
    """A record that keeps the names it was asked for."""

    def __init__(self, fields=None):
        super().__init__(fields or {})
        self.asked = set()

    def get(self, key, default=None):
        self.asked.add(key)
        return super().get(key, default)

    def __contains__(self, key):
        self.asked.add(key)
        return super().__contains__(key)


def names(*records):
    """Every field name of the manifest's records."""
    out = set()
    for r in records:
        out |= set(r.__required_keys__) | set(r.__optional_keys__)
    return out


# Each model, the record it's read from (with any fields it needs to take a branch), and the manifest's types for it.
# The names outside the manifest are fallbacks for an older node, each named here with why.
READS = [
    (account.Whoami.of, {}, names(wire.Whoami), set()),
    (account.Login.of, {}, names(wire.Login), set()),
    (account.Card.of, {}, names(wire.Card), set()),
    (route.RouteInput.of, {}, names(wire.RouteInput), set()),
    (route.Reputation.of, {"default": True}, names(wire.Reputation), set()),
    (route.Route.of, {}, names(wire.Route1, wire.Route2), set()),
    (call.Cut.of, {}, names(wire.Cut), set()),
    (call.AnswerField.of, {}, names(wire.AnswerField), set()),
    (call.AnswerFields.of, {"returned": []}, names(wire.Fields), set()),
    (call.Truncated.of, {"kept_bytes": 1}, names(wire.Truncated), set()),
    # paid_unb: the amount's name on a node from before fees were named for their currency.
    (call.CallResult.of, {}, names(wire.CallResult), {"paid_unb"}),
    (do.RouteFailure.of, {"error": None}, names(wire.RouteFailure1, wire.RouteFailure2), set()),
    (do.SkippedEntry.of, {}, names(wire.NetworkSkippedEntriesItem), set()),
    (do.NetworkSkipped.of, {"entries": []}, names(wire.NetworkSkipped), set()),
    (do.OfferedEntry.of, {}, names(wire.NetworkOffersEntriesItem), set()),
    (do.NetworkOffers.of, {"entries": []}, names(wire.NetworkOffers), set()),
    (do.PaymentRefused.of, {}, names(wire.PaymentRefused), set()),
    (do.NetworkEntry.of, {}, names(wire.NetworkEntry), set()),
    (do.PageAnswer.of, {}, names(wire.PageAnswer), set()),
    (do.PagesResult.of, {}, names(wire.DoResultPages), set()),
    (do.DoResult.of, {"how": "called"}, names(wire.DoResultCalled), set()),
    (do.DoResult.of, {"how": "network"}, names(wire.DoResultNetwork), set()),
    (do.DoResult.of, {"how": "browse"}, names(wire.DoResultBrowse), set()),
    (browse.LearnedRoute.of, {}, names(wire.LearnedRoute), set()),
    (browse.BrowseReply.of, {}, names(wire.BrowseReply), set()),
    (feedback.ReportResult.of, {}, names(wire.ReportResult), set()),
    (feedback.WrongPage.of, {}, names(wire.WrongPage), set()),
    (feedback.JudgeResult.of, {}, names(wire.JudgeResult), set()),
]


class Fields(unittest.TestCase):
    def test_every_field_a_model_reads_is_the_manifests(self):
        for read, fields, manifest, older in READS:
            record = Reading(fields)
            read(record)
            self.assertTrue(record.asked, f"{read.__qualname__} read nothing")
            self.assertEqual(record.asked - manifest - older, set(), f"{read.__qualname__} reads fields the manifest doesn't name")


class Enums(unittest.TestCase):
    def options(self, record, field):
        return set(typing.get_args(typing.get_type_hints(record)[field]))

    def test_each_enum_the_client_spells_out_is_the_manifests(self):
        self.assertEqual(set(typing.get_args(client.BrowserMode)), self.options(wire.DoArgs, "browser"))
        self.assertEqual(set(typing.get_args(client.Verdict)), self.options(wire.JudgeArgs, "verdict"))
        self.assertEqual(set(typing.get_args(client.ReportKind)), self.options(wire.ReportArgs, "kind"))
        self.assertEqual(set(typing.get_args(client.ReportTool)), self.options(wire.ReportArgs, "tool"))
        self.assertEqual(set(typing.get_args(browse.OwnerAnswer)), self.options(wire.BrowseReply, "owner") - {type(None)})
        self.assertEqual(set(typing.get_args(do.DoHow)), {"called", "learned", "network", "browse"})


if __name__ == "__main__":
    unittest.main()
