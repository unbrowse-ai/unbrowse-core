#!/usr/bin/env python3
"""Writes one goal's two texts into a run's folder: ask.txt, what the user agent is told, word for word, and
done.txt, what the reader holds the run to. The user agent never sees done.txt.

  goal.py <goal id> <out folder>

An ask may hold {email}: the test inbox's address for the goal's site, read from the file `email` in the identity
folder (UG_IDENTITY). The file holds either a pattern with {site} in it (ug-{site}@a.domain, the test inbox in
inbox/) or a plain address, which gets the site as its tag (name+site@domain). Each site's mail can then be told
apart. A goal that needs it fails here when the file is missing.
"""
import json, os, re, sys

here = os.path.dirname(os.path.abspath(__file__))
goals = json.load(open(os.path.join(here, 'goals.json')))['goals']
goal = next((g for g in goals if g['id'] == sys.argv[1]), None)
if not goal:
    sys.exit('no goal %s; there are: %s' % (sys.argv[1], ', '.join(g['id'] for g in goals)))
out = sys.argv[2]
ask = goal['ask']
if '{email}' in ask:
    identity = os.environ.get('UG_IDENTITY') or os.path.expanduser('~/.unbrowse-user-goals/identity')
    try:
        address = open(os.path.join(identity, 'email')).read().strip()
        name, domain = address.split('@')
    except (OSError, ValueError):
        sys.exit('goal %s needs a test inbox: write its address in %s/email' % (goal['id'], identity))
    tag = re.sub(r'[^a-z0-9]', '', goal['site'])
    ask = ask.replace('{email}', address.replace('{site}', tag) if '{site}' in address else '%s+%s@%s' % (name, tag, domain))
open(os.path.join(out, 'ask.txt'), 'w').write(ask + '\n')
open(os.path.join(out, 'done.txt'), 'w').write(
    'Goal %s (%s) on %s.\n\nDone looks like: %s\n\nIt may: %s\n' % (goal['id'], goal['kind'], goal['site'], goal['done'], goal['may']))
