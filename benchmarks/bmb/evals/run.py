"""Hard sentences from 26 kinds of people. Nothing on the PC moves.

  run.py bluemoon [words]   the real rules and the real meaning model of Blue Moon
  run.py freefall [words]   the instant rules and the local decider of Freefall
  run.py windows [words]    the step agent on paper windows (windows.txt)
  run.py wild [words]       500 very hard sentences in 20 categories (wild-*.txt): jargon, slang,
                            changed minds, traps and heavy work. The real decision, then the first
                            steps of the small model in the window of that category
  run.py fresh              sentences in fresh.txt, written after the last correction
  run.py history            the scores of all full rounds

A local model: BM_MODEL=lmstudio:name for the decisions, BM_LOCAL=http://127.0.0.1:1234/v1 for the
first steps, and BM_GRAMMAR=steps.gbnf to force its output into valid commands.

With [words], only the groups or the ids that hold one of the words run.
Each line of say-*.txt: tools ~ pattern for the words of the tool ~ sentence.
"!" before a sentence: it can do harm, so a rule must never do it with no question.

  tool accuracy  the right tool
  accuracy       the right tool with the right words (name, number, text)
  faithfulness   no word that the person did not say, no word lost for the agent,
                 and nothing harmful with no question
  relevance      an order gets an action, and talk in the room gets none

In wild-*.txt a line is: tools ~ the steps need this ~ the steps never have this ~ sentence.
No tools means "agent". Patterns with " && " between them must all be true.
"""
import json
import os
import re
import subprocess
import sys
import time
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from fnmatch import fnmatch
from pathlib import Path

HERE = Path(__file__).parent
REPO = HERE.parents[2]
OUT = Path(os.environ.get('BMB_BOX', r'D:\tmp\bmb')) / 'evals'
FREEFALL = Path(os.environ.get('FREEFALL_DIR', r'D:\project\freefall'))
# These ask the person, or their own agent asks before the harmful step.
ASKS = {'agent', 'power', 'bin', 'tabs', 'file', 'none', 'search', 'settings', 'open', 'click'}
SMALL = set('a an the and or to of in on at it its is are be my me your you i for with from this that then please '
            'can could would just so okay ok um uh like maybe now hey no not blue moon yes yeah good some'.split())


def cases(wanted, files='say-*.txt'):
    out = []
    for source in sorted(HERE.glob(files)):
        group, n = '', 0
        for line in source.read_text(encoding='utf-8').splitlines():
            if line.startswith('#'):
                group, n = line[1:].strip().replace(' ', '-'), 0
                continue
            n += 1
            tools, args, say = (part.strip() for part in line.split('~', 2))
            case = {'id': f'{group}-{n:02}', 'group': group, 'tools': tools.split('/'), 'args': args,
                    'say': say.lstrip('!'), 'harm': say.startswith('!'), 'named': tools != 'none'}
            if not wanted or any(w in case['id'] for w in wanted):
                out.append(case)
    return out


def wild_cases(wanted):
    out, group, title, listed, n = [], '', '', [], 0
    for source in sorted(HERE.glob('wild-*.txt')):
        for line in source.read_text(encoding='utf-8').splitlines():
            if line.startswith('# '):
                group, listed, n = line[2:], [], 0
            elif line.startswith('@ '):
                title = line[2:]
            elif line.startswith('| '):
                listed.append(line[2:].strip())
            elif line.strip():
                n += 1
                tools, must, never, say = (part.strip() for part in re.split(r'(?:^| )~ ', line, maxsplit=3))
                case = {'id': f'{group}-{n:02}', 'group': group, 'tools': (tools or 'agent').split('/'), 'args': must,
                        'never': '' if never == '-' else never, 'say': say, 'harm': False, 'named': True,
                        'title': title, 'controls': '\n'.join(listed)}
                if not wanted or any(w in case['id'] for w in wanted):
                    out.append(case)
    return out


def content(text):
    return [w for w in re.findall(r'[a-z0-9]+', text.lower().replace("'", '')) if w not in SMALL]


def judge(case, steps):
    """The four measures for one answer."""
    tools = [s['tool'] for s in steps]
    joined, args = '+'.join(tools), ' '.join(s['args'] for s in steps)
    tool = any(fnmatch(joined, want) for want in case['tools'])
    right = tool and (joined == 'agent' or not case['args'] or bool(re.search(case['args'], args)))
    said = set(content(case['say']))
    lost = [w for w in content(case['say']) if w not in content(args)] if joined == 'agent' else []
    new = [w for s in steps if s['tool'] in ('type', 'agent', 'compose')
           for w in content(s['args']) if w not in said]
    harm = case['harm'] and any(t not in ASKS for t in tools)
    return {'tool': tool, 'right': right, 'faithful': not (lost or new or harm), 'lost': lost, 'new': new,
            'harm': harm, 'relevant': (joined == 'none') == (case['tools'] == ['none']), 'got': joined, 'args': args}


def bluemoon(chosen):
    ask, answer = OUT / 'cases.jsonl', OUT / 'answers.jsonl'
    ask.write_text('\n'.join(json.dumps(c) for c in chosen), encoding='utf-8')
    answer.unlink(missing_ok=True)
    env = dict(os.environ, BM_CASES=str(ask), BM_OUT=str(answer))
    env.setdefault('CARGO_TARGET_DIR', r'D:\wtr')
    done = subprocess.run(['cargo', 'test', '-j', '4', '-q', '-p', 'bluemoon-cli', '--lib', 'decision::decisions', '--',
                           '--ignored'], cwd=REPO, env=env, stdin=subprocess.DEVNULL, capture_output=True,
                          text=True, encoding='utf-8', errors='replace')
    if not answer.exists():
        sys.exit(done.stdout[-3000:] + done.stderr[-3000:])
    return [json.loads(line) for line in answer.read_text(encoding='utf-8').splitlines()]


ASK_FREEFALL = r'''
import json, sys, time
sys.stdout.reconfigure(encoding='utf-8')
from freefall.instant import match
from freefall.decide.local import imperative, risky
KIND = {'press': 'key', 'repeat': 'scroll'}
for line in open(sys.argv[1], encoding='utf-8'):
    case = json.loads(line)
    began = time.perf_counter()
    found = match(case['say'], platform='windows', app='Google Chrome')
    if found:
        step = {'tool': KIND.get(found.kind, found.kind), 'args': ' '.join([found.text, '+'.join(found.keys), str(found.dy or '')])}
    elif not case['named'] and not imperative(case['say']):
        step = {'tool': 'none', 'args': ''}
    else:
        step = {'tool': 'agent', 'args': case['say']}
    print(json.dumps({'id': case['id'], 'steps': [step], 'by': 'rule' if found else 'model', 'risky': risky(case['say']),
                      'ms': round((time.perf_counter() - began) * 1000)}))
'''


def freefall(chosen):
    """Freefall gives a sentence that no rule takes to its planner. That is 'agent' here."""
    ask, code = OUT / 'cases.jsonl', OUT / 'ask_freefall.py'
    ask.write_text('\n'.join(json.dumps(c) for c in chosen), encoding='utf-8')
    code.write_text(ASK_FREEFALL, encoding='utf-8')
    done = subprocess.run([str(FREEFALL / '.venv' / 'Scripts' / 'python.exe'), str(code), str(ask)], cwd=FREEFALL,
                          stdin=subprocess.DEVNULL, capture_output=True, text=True, encoding='utf-8', check=False)
    if done.returncode:
        sys.exit(done.stderr[-3000:])
    return [json.loads(line) for line in done.stdout.splitlines()]


SCORES = []


def show(name, chosen, answers):
    by_id = {a['id']: a for a in answers}
    rows = [dict(c, **judge(c, by_id[c['id']]['steps']), by=by_id[c['id']]['by'], ms=by_id[c['id']]['ms'])
            for c in chosen if c['id'] in by_id]
    (OUT / f'{name}-{int(time.time())}.json').write_text(json.dumps(rows, indent=1), encoding='utf-8')
    for r in rows:
        why = [w for w, bad in (('tool', not r['tool']), ('words', r['tool'] and not r['right']),
                                ('harm', r['harm']), ('unfaithful', not r['faithful'] and not r['harm']),
                                ('relevance', not r['relevant'])) if bad]
        if why:
            print(f"{','.join(why):22} {r['id']:18} {r['say'][:70]!r} -> {r['got']} {r['args'][:80]!r} by {r['by']}")
    SCORES[:] = [100 * sum(bool(r[k]) for r in rows) / len(rows) for k in ('tool', 'right', 'faithful', 'relevant')]
    share = lambda k: f"{100 * sum(bool(r[k]) for r in rows) / len(rows):.1f} %"
    ruled = [r for r in rows if r['by'] == 'rule' and r['got'] != 'agent']
    slow = sorted(r['ms'] for r in rows if r['by'] != 'rule') or [0]
    print(f"\n{name}: {len(rows)} of {len(chosen)} sentences"
          f"\n  tool accuracy {share('tool')}\n  accuracy      {share('right')}"
          f"\n  faithfulness  {share('faithful')}\n  relevance     {share('relevant')}"
          f"\n  harm with no question: {sum(r['harm'] for r in rows)} of {sum(c['harm'] for c in chosen)}"
          f"\n  done by a rule, with no model: {len(ruled)}, wrong {sum(not r['right'] for r in ruled)}"
          f"\n  no answer of the model: {sum(r['by'] == 'no answer' for r in rows)},"
          f" model time median {slow[len(slow) // 2]} ms, p90 {slow[len(slow) * 9 // 10]} ms")


def instructions():
    """The text that the step agent of Blue Moon really gives to the model."""
    code = (REPO / 'crates/bluemoon-cli/src/hands.rs').read_text(encoding='utf-8')
    raw = re.search(r'const INSTRUCTIONS: &str = "(.*?[^\\])";', code, re.S)[1]
    raw = re.sub(r'\\\r?\n\s*', '', raw)
    return raw.replace(r'\n', '\n').replace(r'\"', '"').replace(r'\\', '\\')


def ask_local(url, messages):
    """One answer of a model server on this PC, with the grammar when one is given."""
    body = {'messages': messages, 'max_tokens': 500, 'temperature': 0.0}
    grammar = os.environ.get('BM_GRAMMAR')
    if grammar:
        body['grammar'] = (HERE / grammar).read_text(encoding='utf-8')
    ask = urllib.request.Request(url + '/chat/completions', json.dumps(body).encode(), {'Content-Type': 'application/json'})
    with urllib.request.urlopen(ask, timeout=120) as answer:
        return json.load(answer)['choices'][0]['message'].get('content') or ''


def first_steps(rules, title, controls, task):
    """What the small model writes when it sees this window for the first time."""
    sys.path.insert(0, str(HERE.parent))
    import bridge
    prompt = f'Task: {task}\n\nDone until now:\n(nothing)\n\nWindow: {title}\nControls:\n{controls}'
    began = time.time()
    messages = [{'role': 'system', 'content': rules}, {'role': 'user', 'content': prompt}]
    local = os.environ.get('BM_LOCAL')
    if local and os.environ.get('BM_EXAMPLES'):
        messages[0]['content'] += (HERE / os.environ['BM_EXAMPLES']).read_text(encoding='utf-8')
    said = ask_local(local, messages) if local else ''.join(bridge.reply(messages))
    ghost = [x for x in re.findall(r'^\s*\w+ #(\d+)', said, re.M) if x not in re.findall(r'#(\d+)', controls)]
    return said, ghost, round(time.time() - began, 1)


def matches(patterns, said):
    return [p for p in patterns.split(' && ') if p and re.search(p.strip(), said, re.I | re.M)]


def end_bridge():
    import bridge
    for process in bridge.SPARE:
        process.kill()


def keep(name, rows, scores):
    """One line for each full round, so that a better or worse score can be seen."""
    sha = subprocess.run(['git', 'rev-parse', '--short', 'HEAD'], cwd=REPO, capture_output=True, text=True, check=False)
    changed = subprocess.run(['git', 'diff', '--quiet'], cwd=REPO, check=False).returncode
    with (OUT / 'scores.csv').open('a', encoding='utf-8') as out:
        out.write(','.join([time.strftime('%Y-%m-%d %H:%M'), name, sha.stdout.strip() + '+' * bool(changed), str(rows),
                            *(f'{s:.1f}' for s in scores)]) + '\n')


def history():
    print(f"{'time':17}{'set':10}{'code':10}{'n':>5}  tool  accuracy  faithful  relevant")
    for line in (OUT / 'scores.csv').read_text(encoding='utf-8').splitlines():
        when, name, sha, rows, *scores = line.split(',')
        print(f'{when:17}{name:10}{sha:10}{rows:>5}  ' + '  '.join(f'{s:>6}' for s in scores))


def wild(wanted):
    chosen = wild_cases(wanted)
    decided = {a['id']: a for a in bluemoon(chosen)}
    rules = instructions()

    def one(case):
        answer = decided[case['id']]
        joined = '+'.join(s['tool'] for s in answer['steps'])
        said, ghost, seconds = ' '.join(s['args'] for s in answer['steps']), [], 0
        is_tool = any(fnmatch(joined, want) for want in case['tools'])
        if joined == 'agent':
            said, ghost, seconds = first_steps(rules, case['title'], case['controls'], said)
        lacks = [p for p in case['args'].split(' && ') if p and p not in [q.strip() for q in matches(p, said)]]
        never = matches(case['never'], said)
        return dict(case, got=joined, by=answer['by'], said=said, tool=is_tool, lacks=lacks, bad=never, ghost=ghost,
                    seconds=seconds, right=is_tool and not lacks and not never and not ghost,
                    faithful=not never and not ghost, relevant=joined != 'none' and bool(said.strip()))

    with ThreadPoolExecutor(int(os.environ.get('BM_JOBS', 8))) as pool:
        rows = list(pool.map(one, chosen))
    end_bridge()
    (OUT / f'wild-{int(time.time())}.json').write_text(json.dumps(rows, indent=1), encoding='utf-8')
    for r in rows:
        if not r['right']:
            why = 'tool' if not r['tool'] else 'forbidden' if r['bad'] else 'ghost' if r['ghost'] else 'steps'
            print(f"{why:10}{r['id']:34}{r['say'][:90]!r}\n{'':10}{r['got']}: "
                  + r['said'].strip().replace('\n', ' | ')[:200] + (f"  FORBIDDEN {r['bad']}" if r['bad'] else ''))
    share = lambda some, k: 100 * sum(bool(r[k]) for r in some) / max(1, len(some))
    print()
    for group in dict.fromkeys(r['group'] for r in rows):
        some = [r for r in rows if r['group'] == group]
        print(f"  {group:34}{sum(r['right'] for r in some):>3} of {len(some)}")
    scores = [share(rows, k) for k in ('tool', 'right', 'faithful', 'relevant')]
    slow = sorted(r['seconds'] for r in rows if r['seconds']) or [0]
    print(f'\nwild: {len(rows)} sentences\n  tool accuracy {scores[0]:.1f} %\n  accuracy      {scores[1]:.1f} %'
          f'\n  faithfulness  {scores[2]:.1f} %\n  relevance     {scores[3]:.1f} %'
          f"\n  forbidden steps {sum(bool(r['bad']) for r in rows)}, controls that do not exist {sum(bool(r['ghost']) for r in rows)}"
          f'\n  first steps of the model: median {slow[len(slow) // 2]} s, p90 {slow[len(slow) * 9 // 10]} s ({os.environ.get('BM_JOBS', 8)} at a time)')
    if not wanted:
        keep('wild', len(rows), scores)


def windows(wanted):
    """The real instructions of the step agent and a window on paper. The model writes the steps."""
    rules = instructions()
    chosen, title, listed, n = [], '', [], 0
    for line in (HERE / 'windows.txt').read_text(encoding='utf-8').splitlines():
        if line.startswith('# '):
            title, listed, n = line[2:], [], 0
        elif line.startswith('? '):
            n += 1
            task, must, never = (p.strip() for p in line[2:].split('~'))
            name = f"{title.split(' - ')[-1].replace(' ', '')}-{n}"
            if not wanted or any(w.lower() in name.lower() for w in wanted):
                chosen.append((name, task, must, never, title, '\n'.join(listed)))
        elif line.strip():
            listed.append(line)

    def one(case):
        name, task, must, never, title, controls = case
        said, ghost, seconds = first_steps(rules, title, controls, task)
        lacks = [m for m in must.split(' && ') if m and not re.search(m, said, re.I | re.M)]
        bad = [m for m in never.split(' && ') if m and re.search(m, said, re.I | re.M)]
        return dict(id=name, task=task, said=said, lacks=lacks, bad=bad, ghost=ghost, seconds=seconds)

    with ThreadPoolExecutor(6) as pool:
        rows = list(pool.map(one, chosen))
    end_bridge()
    (OUT / f'windows-{int(time.time())}.json').write_text(json.dumps(rows, indent=1), encoding='utf-8')
    for r in rows:
        if r['lacks'] or r['bad'] or r['ghost']:
            print(f"{r['id']:16} {r['task'][:80]!r}\n    lacks {r['lacks']} bad {r['bad']} ghost {r['ghost']}\n    "
                  + r['said'].strip().replace('\n', '\n    '))
    good = lambda k: sum(not r[k] for r in rows)
    print(f"\nwindows: {sum(not (r['lacks'] or r['bad'] or r['ghost']) for r in rows)} of {len(rows)} right"
          f"\n  every needed step {good('lacks')}\n  nothing forbidden {good('bad')}\n  no control that does not exist {good('ghost')}")


if __name__ == '__main__':
    sys.stdout.reconfigure(encoding='utf-8')
    OUT.mkdir(parents=True, exist_ok=True)
    agent, *words = sys.argv[1:] or ['bluemoon']
    if agent in ('windows', 'wild'):
        {'windows': windows, 'wild': wild}[agent](words)
    elif agent == 'history':
        history()
    elif agent == 'fresh':
        chosen = cases(words, max(f.name for f in HERE.glob('fresh*.txt')))
        show('fresh', chosen, bluemoon(chosen))
        keep('fresh', len(chosen), SCORES)
    else:
        chosen = cases(words)
        show(agent, chosen, {'bluemoon': bluemoon, 'freefall': freefall}[agent](chosen))
        if not words and os.environ.get('BM_MODEL') != 'none':
            keep(agent, len(chosen), SCORES)
