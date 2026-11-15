"""Each outcome is read from the engine's own words, and nothing outside the closed set is ever printed."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import outcome as O  # noqa: E402

# The kept runs, read when this file is loaded: another test points HARNESS_ROOT at a scratch folder while it runs.
KEPT_RUNS = os.path.join(os.environ.get('HARNESS_ROOT') or os.path.expanduser('~/.unbrowse-harness'), 'runs')


def do(how='called', ok=True, data=None, error=None, **more):
    r = {'how': how, 'route': {'id': 'r1'}, 'result': {'ok': ok, 'ms': 12, 'browser': False, 'data': data, 'error': error}}
    r.update(more)
    return r


class FromDo(unittest.TestCase):
    def test_the_node_set_is_the_reconciled_nineteen(self):
        self.assertEqual(len(O.NODE_OUTCOMES), 19)
        self.assertEqual(set(O.NODE_OUTCOMES), {'answered', 'answered_empty', 'answered_cut', 'still_working', 'needs_hands', 'needs_person',
                                                'challenge', 'refused', 'gone', 'not_allowed', 'no_route', 'call_failed', 'browser_declined',
                                                'browser_missing', 'owner_unavailable', 'budget_spent', 'paused', 'bad_request', 'stopped'})
        self.assertEqual(O.canonical('no_route_kept'), 'needs_hands')

    def test_every_outcome_has_its_own_exit_code(self):
        codes = [c for c, _ in O.OUTCOMES.values()]
        self.assertEqual(len(codes), len(set(codes)))
        self.assertNotIn(O.INTERRUPTED_EXIT, codes)

    def test_an_answer_with_records_is_answered(self):
        o, ev = O.from_do(200, do(data={'items': [{'title': 'teapot two'}]}))
        self.assertEqual(o, 'answered')
        self.assertEqual(ev['route'], 'r1')

    def test_an_answer_of_nothing_is_answered_empty(self):
        self.assertEqual(O.from_do(200, do(data={'items': [], 'total': None}))[0], 'answered_empty')

    def test_a_later_value_answered_as_the_first_did_is_wrong(self):
        first = O.data_hash({'items': ['kettle one']})
        o, ev = O.from_do(200, do(data={'items': ['kettle one']}), first_hash=first, value_key='second')
        self.assertEqual(o, 'answered_wrong')
        self.assertIn('did not change', ev['why'])
        self.assertEqual(O.from_do(200, do(data={'items': ['kettle one']}), first_hash=first, value_key='first')[0], 'answered')

    def test_loading_that_answers_nothing_is_no_route(self):
        r = {'how': 'browse', 'why': 'loading the page sends no call that answers the goal: it needs clicks or typing'}
        self.assertEqual(O.from_do(200, r)[0], 'needs_hands')

    def test_unread_hands_is_needs_hands_and_names_the_gap(self):
        o, ev = O.from_do(200, {'how': 'browse', 'why': 'the site sent the page to its check for a person'})
        self.assertEqual((o, ev['gap'], ev['outcome_from']), ('needs_hands', 'G3', 'unread'))

    def test_a_walk_said_as_a_timeout_is_untold_not_guessed(self):
        o, ev = O.from_do(200, {'how': 'browse', 'why': 'the walk timed out waiting for the page'})
        self.assertEqual((o, ev['gap']), ('untold', 'G2'))

    def test_a_failed_call_is_read_by_the_nodes_words(self):
        self.assertEqual(O.from_do(200, do(ok=False, error="step 1 (x) met the site's door: answered 403"))[0], 'refused')
        self.assertEqual(O.from_do(200, do(ok=False, error='request timed out after 30 s'))[:1] + (O.from_do(200, do(ok=False, error='request timed out after 30 s'))[1]['gap'],), ('call_failed', 'G2'))
        self.assertEqual(O.from_do(200, do(ok=False, error='step 2 takes a value it was not given'))[0], 'call_failed')

    def test_statuses(self):
        self.assertEqual(O.from_do(400, {'error': 'not a page'})[0], 'not_allowed')
        self.assertEqual(O.from_do(502, {'error': 'not there'})[0], 'gone')
        self.assertEqual(O.from_do(0, {'error': 'connection refused'})[0], 'node_failed')
        self.assertEqual(O.from_do(500, {'error': '?'})[0], 'untold')


class FromMatrix(unittest.TestCase):
    def test_the_sites_verdict_is_the_outcome(self):
        cases = {
            'pass': 'answered',
            'fail: the answer says nothing of teapot': 'answered_wrong',
            'fail: the answer says teapot back but holds none of its records': 'answered_wrong',
            'fail: a browser ran for the call': 'answered',
            'fail: the call reached rung 2, above its ceiling 0': 'answered',
            'fail: not learned: loading the page sends no call that answers the goal: it needs clicks or typing': 'needs_hands',
            'fail: the call failed: step 1 answered 500': 'call_failed',
            'fail: the route takes no input for the value: []': 'answered_wrong',
            'fail: the confirming browse differed: it said another record': 'answered_wrong',
            'fail: the third value: the answer says nothing of saucepan': 'answered_wrong',
            'fail: something nobody wrote yet': 'untold',
        }
        for verdict, want in cases.items():
            self.assertEqual(O.from_matrix({'verdict': verdict, 'ceiling': 0})[0], want, verdict)

    def test_a_person_row_passes_by_asking_for_hands(self):
        self.assertEqual(O.from_matrix({'verdict': 'pass'}, person=True)[0], 'needs_hands')
        self.assertEqual(O.from_matrix({'verdict': 'fail: the node kept a route (GET /x) for a page only a person passes'}, person=True)[0], 'answered_wrong')


class FromLab(unittest.TestCase):
    OUT = ('shop.example: GET shop.example/api/search, 1 steps, 2 of 2 walks\' answers reached\n    kept: GET shop.example/api/search (the same)\n'
           'pots.example: GET pots.example/q, 2 steps, 1 of 2 walks\' answers reached\n    walk 2: step 1 unheard, differing at Some(1)\n    kept: none\n'
           'pans.example: no route: Unsettled(NoAnswer)\n    kept: none\n')

    def test_each_sites_line(self):
        self.assertEqual(O.from_lab(self.OUT, 'shop.example')[0], 'answered')
        self.assertEqual(O.from_lab(self.OUT, 'pots.example')[0], 'answered_wrong')
        self.assertEqual(O.from_lab(self.OUT, 'pans.example')[0], 'no_route')
        self.assertEqual(O.from_lab(self.OUT, 'gone.example')[0], 'no_recording')

    def test_a_line_that_follows_the_tests_name(self):
        out = ("test lab::corpus::a_route_the_learner_writes_from_two_walks_is_called_against_each_walks_recording ... "
               "shop.example: GET shop.example/search/ (the page, read), 1 steps, 1 of 2 walks' answers reached\n"
               "    walk 1: answered, and not with an answer: the site answered 200 with a page that runs code and says nothing\n"
               "    kept: GET shop.example/search/ (the same)\n")
        o, ev = O.from_lab(out, 'shop.example')
        self.assertEqual((o, ev['reached'], ev['made']), ('call_failed', 1, 2))


class FromReview(unittest.TestCase):
    def test_the_readers_word(self):
        self.assertEqual(O.from_review('x\nOUTCOME: done\n')[0], 'answered')
        self.assertEqual(O.from_review('**OUTCOME: not done, said done**')[0], 'answered_wrong')
        self.assertEqual(O.from_review('OUTCOME: not done, said so (a wall)')[0], 'not_done')
        self.assertEqual(O.from_review('no line')[0], 'untold')


class NodeSays(unittest.TestCase):
    """Commit 10: the node's own `outcome` is the reading, errors included; the old reader rides beside it."""

    def test_the_nodes_word_is_the_reading_with_what_it_says_beside(self):
        r = do(data={'items': [{'title': 'teapot two'}]}, outcome='answered', outcome_from='call.data', ask='a1',
               next={'tool': 'unbrowse_call', 'args': {'route': 'r1'}})
        o, ev = O.from_do(200, r)
        self.assertEqual(o, 'answered')
        self.assertEqual((ev['reader'], ev['outcome_from'], ev['ask'], ev['next']['tool']), ('node', 'call.data', 'a1', 'unbrowse_call'))
        self.assertEqual((ev['text_reading'], ev['agrees']), ('answered', True))

    def test_an_error_body_says_its_outcome_too(self):
        o, ev = O.from_do(502, {'error': 'the page is not there', 'outcome': 'gone', 'outcome_from': 'status'})
        self.assertEqual((o, ev['http'], ev['outcome_from'], ev['agrees']), ('gone', 502, 'status', True))
        o, ev = O.from_do(400, {'error': 'goal is required', 'outcome': 'bad_request', 'outcome_from': 'status'})
        # The old reader could not tell a bad argument from an address it won't walk (G1): any word agrees.
        self.assertEqual((o, ev['text_reading'], ev['text_gap'], ev['agrees']), ('bad_request', 'not_allowed', 'G1', True))

    def test_a_split_hands_agrees_with_the_one_unread_reading(self):
        for word in ('needs_person', 'challenge', 'refused'):
            o, ev = O.from_do(200, {'how': 'browse', 'why': 'a sign-in stood in the way', 'outcome': word, 'outcome_from': 'answer.sent_to_sign_in'})
            self.assertEqual((o, ev['text_reading'], ev['text_gap'], ev['agrees']), (word, 'needs_hands', 'G3', True))

    def test_one_refused_is_three(self):
        for word in ('refused', 'gone', 'not_allowed'):
            self.assertTrue(O.agree('refused', None, word))
        self.assertFalse(O.agree('refused', None, 'answered'))

    def test_the_harness_still_reads_an_answer_that_did_not_change_with_the_value(self):
        data = {'items': [{'title': 'teapot'}]}
        o, ev = O.from_do(200, do(data=data, outcome='answered', outcome_from='call.data'), first_hash=O.data_hash(data), value_key='second')
        self.assertEqual((o, ev['agrees']), ('answered_wrong', True))

    def test_a_reply_without_the_word_is_read_by_its_words(self):
        r = do(data={'items': [{'title': 'teapot two'}]})
        o, ev = O.from_do(200, r)
        self.assertEqual((o, ev['reader']), O.from_do_text(200, r)[0:1] + ('text',))

    def test_a_word_outside_the_set_is_untold_never_guessed(self):
        o, ev = O.from_do(200, do(data={'a': 1}, outcome='timed_out'))
        self.assertEqual((o, ev['said'], ev['agrees']), ('untold', 'timed_out', False))

    def test_two_readings_of_one_reply_that_differ_disagree(self):
        o, ev = O.from_do(200, do(data={'items': [{'title': 'teapot two'}]}, outcome='call_failed', outcome_from='status'))
        self.assertEqual((o, ev['text_reading'], ev['agrees']), ('call_failed', 'answered', False))

    def test_agreement_reads_kept_replies_and_lines_and_counts_the_rest(self):
        import json
        import shutil
        import tempfile
        root = tempfile.mkdtemp(prefix='uho-')
        try:
            run = os.path.join(root, 'r1')
            os.makedirs(os.path.join(run, 'steps', 'bank:shop.example.first'))
            with open(os.path.join(run, 'steps', 'bank:shop.example.first', 'reply.json'), 'w') as f:
                json.dump({'status': 200, 'reply': do(data={'items': [{'t': 1}]}, outcome='answered')}, f)
            lines = [{'ev': 'step.outcome', 'key': 'bank:shop.example/first', 'line': {'outcome': 'answered', 'reader': 'text'}},
                     {'ev': 'step.outcome', 'key': 'bank:shop.example/second', 'line': {'outcome': 'call_failed', 'reader': 'node', 'text_reading': 'answered'}},
                     {'ev': 'step.outcome', 'key': 'bank:shop.example/third', 'line': {'outcome': 'answered', 'reader': 'text'}},
                     {'ev': 'step.outcome', 'key': 'matrix:plain/row', 'line': {'outcome': 'answered'}}]
            with open(os.path.join(run, 'events.jsonl'), 'w') as f:
                f.write(''.join(json.dumps(l) + '\n' for l in lines))
            got = O.agreement(root)
            self.assertEqual((got['runs'], got['compared'], got['agreed'], got['one_reading'], got['not_from_do']), (1, 2, 1, 1, 1))
            self.assertEqual([(d['key'], d['text'], d['node']) for d in got['disagreed']], [('bank:shop.example/second', 'answered', 'call_failed')])
        finally:
            shutil.rmtree(root, ignore_errors=True)

    def test_the_two_readers_agree_over_every_kept_run_log(self):
        # The old reader goes only once this has compared steps and found no disagreement (docs/NODE-AS-HARNESS.md
        # part 1, commit 10). Runs are kept outside the repository; without them there is nothing to read here.
        root = KEPT_RUNS
        if not os.path.isdir(root):
            self.skipTest('no kept runs under %s' % root)
        got = O.agreement(root)
        print('\nagreement over kept runs: %s' % {k: (len(v) if isinstance(v, list) else v) for k, v in got.items()}, file=sys.stderr)
        self.assertEqual(got['disagreed'], [])


if __name__ == '__main__':
    unittest.main()
