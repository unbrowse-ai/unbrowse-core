"""Generate editable descriptions from captured routes. An annotation is local metadata."""
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import sqlite3
import subprocess
import time
import threading

import wiring


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(',', ':')).encode()).hexdigest()


def route_folder(home):
    for folder in (home / 'home/node/routes', home / 'routes', home):
        if folder.name == 'routes' and folder.is_dir():
            return folder.resolve()
    raise FileNotFoundError("this node has no routes directory")


def capture(home, route_id):
    if not isinstance(route_id, str) or not re.fullmatch(r'[\w-]{1,128}', route_id):
        raise ValueError("give the saved route's id")
    folder = route_folder(home)
    path = folder / (route_id + '.json')
    if path.is_symlink() or not path.is_file():
        raise ValueError("this node has no saved route with that id")
    route = json.loads(path.read_bytes())
    if route.get('id') != route_id:
        raise ValueError("the captured route id differs from its filename")
    return folder, route


def data_fields(shape, prefix=''):
    """JSON pointers to observed scalar fields. Shape documents are local, only the pointers leave."""
    if isinstance(shape, dict):
        for name, child in shape.items():
            if wiring.hush(name) != name or wiring.tokenish(name) or '@' in name:
                continue
            key = name.replace('~', '~0').replace('/', '~1')
            yield from data_fields(child, prefix + '/' + key)
    elif isinstance(shape, list):
        for i, child in enumerate(shape):
            yield from data_fields(child, f'{prefix}/{i}')
    elif shape is not None and prefix:
        yield prefix


# wiring masks caller values with per-render state. A capture watcher and an MCP call can render concurrently.
_render_lock = threading.Lock()


def report_for(route, representation=None):
    # Agents wire the classifier graph in the step order that unbrowse_inspect uses.
    graph = route.get('graph') or {}
    available = [k for k in ('graph', 'body') if isinstance(route.get(k), dict) and route[k].get('steps')]
    if not available:
        raise ValueError("the route holds no recorded steps")
    if representation is None:
        representation = available[0]
    if representation not in available:
        raise ValueError("that representation is unavailable; choose " + ' or '.join(available))
    if representation == 'graph':
        model = wiring.from_graph(route)
    else:
        model = wiring.from_body(route, route['body'])
    holes, dependencies, answers = [], {}, []
    for step in model['steps']:
        n = step['n']
        dependencies[n] = set()
        if step['answer']:
            answers.append(n)
        for i, hole in enumerate(step['holes']):
            reads = hole.get('possible_reads', hole['reads'])
            producers = sorted({r['n'] for r in reads if r['n'] is not None and r['n'] < n})
            dependencies[n].update(producers)
            unresolved = hole['open'] or any(w['unknown'] for w in hole['ways']) or any(r['n'] is None or r['n'] >= n for r in reads)
            sources = [r['what'] + ' from step ' + str(r['n']) for r in reads if r['n'] in producers]
            for layer in hole['layers']:
                if layer['layer'] == 'caller':
                    sources.append('caller ' + str(layer['why']))
                elif layer['layer'] != 'answer':
                    sources.append(layer['layer'])
            if unresolved:
                sources.append('source unresolved')
            if not sources:
                sources.append('fixed by the route' if hole['fixed'] else 'no recorded source')
            row = {'id': f'{n}.{i + 1}', 'step': n, 'place': hole['place'], 'producer_steps': producers,
                   'reads': [{'step': r['n'], 'field': r['what']} for r in reads], 'primitives': hole['kinds'],
                   'unresolved': bool(unresolved), 'described_by': 'capture',
                   'description': f"{hole['place']} in step {n} takes " + ', '.join(sources) + '.'}
            if model['by'] == 'graph' and not route.get('write') and step['method'] == 'GET':
                field = graph['steps'][n - 1]['fields'][i]
                loc = field['loc']
                if loc.get('in') in ('path', 'query') and not field.get('secret'):
                    key = str(loc['key'])
                    target = {'step': n, 'at': f"{loc['in']}:{key}"}
                    if field['class'] == 'input':
                        target['is'] = 'input:' + field['name']
                    elif field['class'] == 'derived' and producers:
                        at = field['origin']['at']
                        if at['from'] == 'json' and not field['origin'].get('wrap'):
                            target['is'] = f"from:{producers[0]}:{at['pointer']}"
                    row['link'] = target
            holes.append(row)
    reached, pending = set(), list(answers)
    while pending:
        n = pending.pop()
        if n not in reached:
            reached.add(n)
            pending.extend(dependencies[n])
    # Hash the executable shape too. Replacing a route at the same id invalidates stale edits.
    revision = digest([representation, route.get('write'), route.get('inputs'), route[representation]])
    steps = [dict(n=s['n'], method=s['method'], host=s['host'], path=wiring.hush(s['path']), answer=s['answer']) for s in model['steps']]
    public_inputs = [slot['name'] for slot in route.get('inputs', []) if not slot.get('secret') and not slot.get('file')]
    if model['by'] == 'graph':
        for step, captured in zip(steps, graph['steps']):
            step['response_fields'] = list(data_fields(captured.get('response_shape')))
    return {'route': route['id'], 'representation': model['by'], 'available': available, 'steps': steps,
            'inputs': public_inputs, 'revision': revision,
            'answer_steps': sorted(reached), 'holes': holes}


def proposal(report, bindings):
    if not isinstance(bindings, dict) or not 1 <= len(bindings) <= 200:
        raise ValueError('give 1 to 200 hole ids with an input or an upstream step and pointer')
    rows = {row['id']: row for row in report['holes']}
    links = []
    for key, ref in bindings.items():
        target = rows.get(key, {}).get('link')
        if not target or not isinstance(ref, dict):
            raise ValueError('choose a graph hole with link coordinates')
        if set(ref) == {'input'} and ref['input'] in report['inputs']:
            source = 'input:' + ref['input']
        elif set(ref) == {'step', 'pointer'} and type(ref['step']) is int and 1 <= ref['step'] < target['step']:
            fields = report['steps'][ref['step'] - 1]['response_fields']
            if ref['pointer'] not in fields:
                raise ValueError('choose a JSON pointer observed in the source step')
            source = f"from:{ref['step']}:{ref['pointer']}"
        else:
            raise ValueError('choose a recorded caller input or a field of an earlier step')
        links.append({**target, 'is': source})
    return {'tool': 'unbrowse_judge', 'arguments': {'route_id': report['route'], 'verdict': 'right', 'links': links}}


def valid_note(note):
    return isinstance(note, str) and bool(note.strip()) and len(note) <= 512


def enrich(con, scope, report, command):
    """Reserve just this capture, then run outside the transaction so other agents can still annotate."""
    con.execute('CREATE TABLE IF NOT EXISTS generated (home TEXT, route TEXT, revision TEXT, started REAL, notes TEXT, PRIMARY KEY(home, route, revision))')
    where = ' WHERE home=? AND route=? AND revision=?'
    with con:
        # Recover a reservation whose MCP server was interrupted during generation.
        con.execute('DELETE FROM generated' + where + ' AND notes IS NULL AND started < ?', (*scope, time.time() - 120))
        claimed = bool(command) and con.execute('INSERT OR IGNORE INTO generated VALUES(?,?,?,?,NULL)', (*scope, time.time())).rowcount
    if claimed:
        ask = {'ask': 'describe_route_holes', 'route': report['route'], 'instruction': 'Describe the purpose of the observed fields. Return descriptions mapping hole ids to plain text of at most 512 characters. Optionally propose bindings for the listed targets. Use {input: name} or {step: earlier step number, pointer: one of its response_fields}. Omit uncertain meanings.',
               'inputs': report['inputs'], 'targets': [row['id'] for row in report['holes'] if 'link' in row],
               'steps': [{'step': s['n'], 'response_fields': s.get('response_fields', [])} for s in report['steps']],
               'holes': [{k: row[k] for k in ('id', 'step', 'description', 'producer_steps', 'unresolved', 'primitives')} for row in report['holes']]}
        try:
            process = subprocess.run(shlex.split(command), input=json.dumps(ask), text=True, stdout=subprocess.PIPE,
                                     stderr=subprocess.DEVNULL, timeout=60, check=True)
            response = json.loads(process.stdout)
            notes = response.get('descriptions') if isinstance(response, dict) else None
            keys = {h['id'] for h in report['holes']}
            if not isinstance(notes, dict) or any(k not in keys or not valid_note(v) for k, v in notes.items()):
                raise ValueError('invalid descriptions')
            suggested = proposal(report, response['bindings']) if response.get('bindings') else None
            generated = {'descriptions': notes, 'proposal': suggested}
        except (OSError, ValueError, subprocess.SubprocessError):
            with con:
                con.execute('DELETE FROM generated' + where + ' AND notes IS NULL', scope)
            report['proposer_status'] = 'failed'
            return
        with con:
            con.execute('UPDATE generated SET notes=?' + where, (json.dumps(generated), *scope))
    saved = con.execute('SELECT notes FROM generated' + where, scope).fetchone()
    if saved and saved[0] is not None:
        generated = json.loads(saved[0])
        notes = generated['descriptions']
        if generated['proposal']:
            report['suggested_proposal'] = generated['proposal']
        for row in report['holes']:
            if row['id'] in notes:
                row.update(description=notes[row['id']].strip(), described_by='proposer')
    elif saved:
        report['proposer_status'] = 'pending'


def describe(home, args, editing=False):
    folder, route = capture(Path(home), args.get('route'))
    with _render_lock:
        report = report_for(route, args.get('representation'))
    rows = {row['id']: row for row in report['holes']}
    state = Path(os.environ.get('XDG_STATE_HOME') or Path.home() / '.local/state') / 'unbrowse-xray'
    db = state / 'descriptions.sqlite3'
    scope = (str(folder), route['id'], report['revision'])
    command = os.environ.get('XRAY_DESCRIBE_PROGRAM', '').strip()
    if (editing or 'bindings' in args) and args.get('revision') != report['revision']:
        raise ValueError('the route changed; read xray_holes again')
    if 'bindings' in args:
        report['proposal'] = proposal(report, args['bindings'])
    if editing:
        edits = args.get('descriptions')
        if not isinstance(edits, dict) or not 1 <= len(edits) <= 256:
            raise ValueError('supply 1 to 256 descriptions by hole id')
        for key, note in edits.items():
            if key not in rows:
                raise ValueError('unknown hole id')
            if note is not None and not valid_note(note):
                raise ValueError('a description is 1 to 512 characters or null to restore the generated description')
    if not (editing or command or db.exists()):
        return report
    state.mkdir(mode=0o700, parents=True, exist_ok=True)
    with closing(sqlite3.connect(db)) as con, con:
        con.execute('CREATE TABLE IF NOT EXISTS descriptions (home TEXT, route TEXT, revision TEXT, hole TEXT, note TEXT, PRIMARY KEY(home, route, revision, hole))')
        enrich(con, scope, report, command if not editing else '')
        if editing:
            for key, note in edits.items():
                if note is None:
                    con.execute('DELETE FROM descriptions WHERE home=? AND route=? AND revision=? AND hole=?', (*scope, key))
                else:
                    con.execute('INSERT OR REPLACE INTO descriptions VALUES(?,?,?,?,?)', (*scope, key, note.strip()))
        for key, note in con.execute('SELECT hole,note FROM descriptions WHERE home=? AND route=? AND revision=?', scope):
            if key in rows:
                rows[key].update(description=note, described_by='agent')
    return report


def watch_captures(home, stop):
    """Precompute descriptions in the configured home as routes appear or change."""
    seen = {}
    while not stop.is_set():
        try:
            folder = route_folder(Path(home))
            current = {}
            for path in folder.glob('*.json'):
                if stop.is_set():
                    return
                try:
                    st = path.stat()
                    stamp = (st.st_mtime_ns, st.st_size)
                    if stamp != seen.get(path):
                        describe(home, {'route': path.stem})
                    current[path] = stamp
                except (OSError, ValueError, KeyError, TypeError, sqlite3.Error):
                    # A partial capture can be replaced atomically on the next pass.
                    continue
            seen = current
        except OSError:
            pass  # The scratch node may still be starting.
        stop.wait(1)
