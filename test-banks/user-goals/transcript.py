#!/usr/bin/env python3
"""Prints a run's record so it can be read: what the agent said, each tool it called and with what, how long the
reply took and how big it was, and the start of each reply. It prints; it judges nothing. Every reply is whole in
transcript.jsonl.

  transcript.py <transcript.jsonl>
"""
import json, sys

SHOWN = 1500  # characters of each reply printed here


def text_of(content):
    if isinstance(content, str):
        return content
    return '\n'.join(c.get('text', '') if isinstance(c, dict) and c.get('type') == 'text' else json.dumps(c)[:200] for c in content or [])


calls = {}
for line in open(sys.argv[1]):
    row = json.loads(line)
    t, e = row['t'], row['e']
    kind = e.get('type')
    if kind == 'system' and e.get('subtype') == 'init':
        print('## Tools the agent had\n\n%s\n' % ', '.join(e.get('tools', [])))
        print('MCP servers: %s\n' % ', '.join('%s (%s)' % (s.get('name'), s.get('status')) for s in e.get('mcp_servers', [])))
    elif kind == 'assistant':
        for c in e.get('message', {}).get('content', []):
            if c.get('type') == 'text' and c.get('text', '').strip():
                print('**[%ss] agent:** %s\n' % (t, c['text'].strip()))
            elif c.get('type') == 'tool_use':
                calls[c['id']] = (t, c['name'])
                print('**[%ss] call %s**\n\n```json\n%s\n```\n' % (t, c['name'], json.dumps(c.get('input'), indent=1)))
    elif kind == 'user':
        for c in e.get('message', {}).get('content', []):
            if isinstance(c, dict) and c.get('type') == 'tool_result':
                sent, name = calls.get(c.get('tool_use_id'), (t, '?'))
                body = text_of(c.get('content'))
                print('**[%ss] reply to %s: %.1f s, %d characters%s**\n\n```\n%s%s\n```\n' % (
                    t, name, t - sent, len(body), ', an error' if c.get('is_error') else '', body[:SHOWN],
                    '\n... (%d more characters)' % (len(body) - SHOWN) if len(body) > SHOWN else ''))
    elif kind == 'result':
        print('## The end\n\n%s after %s turns, %.0f s, $%s.\n\n%s\n' % (
            e.get('subtype'), e.get('num_turns'), (e.get('duration_ms') or 0) / 1000, e.get('total_cost_usd'), e.get('result') or ''))
