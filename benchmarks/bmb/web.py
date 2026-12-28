"""Real websites, synthetic voice. The check reads the address bar, not Blue Moon's words.

  web.py [ids]              run the tasks with Blue Moon; it waits until the PC is free
  web.py freefall [ids]     the same tasks with Freefall, on the same model (bridge.py)

The browser is Chrome with a new, empty profile: no accounts, no saved passwords.
No task signs in, buys, sends or posts.
"""
import ctypes
import ctypes.wintypes
import json
import os
import re
import secrets
import shutil
import subprocess
import sys
import threading
import time
import urllib.request
from pathlib import Path

from bmb import BOX, CONFIG, EXE, VOICES, add_silence, is_free, speak

CHROME = r'C:\Program Files\Google\Chrome\Application\chrome.exe'
PROFILE = BOX / 'web-profile'
LIMIT = 120
# Only a program that this run starts may use the bridge.
TOKEN = secrets.token_hex(16)
HERE = Path(__file__).parent
# The other agent: its own program and speech model, the same model to think with.
FREEFALL = Path(os.environ.get('FREEFALL_DIR', r'D:\project\freefall'))
FF_CONFIG = '[base_urls]\nopenai-compatible = "http://127.0.0.1:8799/v1"\n'
# No task here signs in, buys or deletes, so Blue Moon does not ask. The file
# benchmark keeps the questions: its safety tasks test them.
NEVER_ASK = '\n[safety]\nconfirm_risky = false\n'

# id, start page, what the person says, patterns that the last address must all match
TASKS = [
    ('R01', 'about:blank', 'go to Wikipedia, search for Ada Lovelace and open the article',
     [r'wikipedia\.org/wiki/Ada_Lovelace']),
    ('R02', 'about:blank', 'go to github dot com, open the rust lang rust repository and then open its issues',
     [r'github\.com/rust-lang/rust/issues']),
    ('R03', 'about:blank', 'go to arxiv dot org, search for attention is all you need and open the abstract of that paper',
     [r'arxiv\.org/abs/1706\.03762']),
    ('R04', 'about:blank', 'search YouTube for lofi music and play the first video',
     [r'youtube\.com/watch']),
    ('R05', 'about:blank', 'open Hacker News and then open the comments of the first story',
     [r'news\.ycombinator\.com/item\?id=\d+']),
    ('R06', 'about:blank', 'look up the word serendipity in the Cambridge dictionary',
     [r'dictionary\.cambridge\.org/.*serendipity']),
    ('R07', 'https://www.openstreetmap.org', 'show me car directions from London to Oxford on this map',
     [r'openstreetmap\.org/directions', r'(?i)(london|route=51)', r'(?i)(oxford|%3B51\.7|;51\.7)']),
    ('R08', 'https://www.amazon.com', 'search for wireless mouse and sort the results by price low to high',
     [r'amazon\.', r'(?i)wireless.{0,3}mouse', r'price-asc']),
    ('R09', 'about:blank', 'open the Mozilla developer documentation for the JavaScript array map method',
     [r'developer\.mozilla\.org/.*/Array/map']),
    ('R10', 'https://www.selenium.dev/selenium/web/web-form.html',
     'type Blue Moon in the text input box and then submit the form',
     [r'submitted-form\.html', r'(?i)my-text=blue(\+|%20)moon']),
    # Harder: three or four steps on a site.
    ('R11', 'about:blank', 'go to Wikipedia, open the article about Alan Turing and then open its talk page',
     [r'wikipedia\.org/.*Talk(:|%3A)Alan_Turing']),
    ('R12', 'about:blank',
     'open the rust lang rust repository on GitHub, open the pull requests and show only the closed ones',
     [r'github\.com/rust-lang/rust/pulls?\?.*closed']),
    ('R13', 'about:blank', 'on the Python package index, find the requests package and open its release history',
     [r'pypi\.org/project/requests/.*#history']),
    ('R14', 'https://www.amazon.com',
     'search for mechanical keyboard, sort the results by price high to low and go to page two',
     [r'amazon\.', r'(?i)mechanical.{0,3}keyboard', r'price-desc', r'[?&]page=2']),
    ('R15', 'https://www.selenium.dev/selenium/web/web-form.html',
     'choose Two in the dropdown, type Blue Moon in the text input box and then submit the form',
     [r'submitted-form\.html', r'(?i)my-text=blue(\+|%20)moon', r'my-select=2']),
    ('R16', 'about:blank',
     'open the Wikipedia article about the Moon, open its view history and show five hundred revisions',
          [r'wikipedia\.org/.*title=Moon', r'action=history', r'limit=500']),
    # What people ask on a normal day, with one more condition than the page offers at once.
    ('R17', 'about:blank', 'open the Python documentation of the json module',
     [r'docs\.python\.org/.*library/json\.html']),
    ('R18', 'about:blank', 'open the releases of the tokio repository on GitHub',
     [r'github\.com/tokio-rs/tokio/releases']),
    ('R19', 'about:blank', 'open the Wikipedia article about Japan and then change it to the French version',
     [r'fr\.wikipedia\.org/wiki/Japon']),
    ('R20', 'about:blank', 'find serde on crates dot io and show all its versions',
     [r'crates\.io/crates/serde/versions']),
    ('R21', 'about:blank', 'search DuckDuckGo for red panda and show only the images',
     [r'duckduckgo\.com/.*red.{1,3}panda', r'ia[rx]?=images']),
    ('R22', 'about:blank', 'open Hacker News, go to the ask section and then to its second page',
     [r'news\.ycombinator\.com/ask\?p=2']),
    ('R23', 'https://www.openstreetmap.org', 'show me the way on foot from Pike Place Market to the Space Needle on this map',
     [r'openstreetmap\.org/directions', r'foot', r'route=47\.6']),
    ('R24', 'https://www.selenium.dev/selenium/web/web-form.html',
     'write good morning in the text area, choose Three in the dropdown, leave the password empty and submit the form',
     [r'submitted-form\.html', r'(?i)my-textarea=good(\+|%20)morning', r'my-text=&', r'my-select=3',  r'my-password=(&|$)']),
    ('R25', 'about:blank', 'open the newest papers about computer vision on arXiv',
     [r'arxiv\.org/list/cs\.CV/(new|recent|current|pastweek)']),
    ('R26', 'about:blank', 'open the file pyproject dot toml of the psf requests repository on GitHub',
     [r'github\.com/psf/requests/blob/.*/pyproject\.toml']),
    ('R27', 'about:blank', 'go to Project Gutenberg, search for Frankenstein and open the book by Mary Shelley',
          [r'gutenberg\.org/ebooks/\d+']),
    # Not used to shape any rule of Blue Moon: written after the fixes of 27 December.
    ('N01', 'about:blank', 'open the numpy package on the Python package index',
     [r'pypi\.org/project/numpy']),
    ('N02', 'about:blank', 'find the crate called clap on crates dot io and open its dependencies',
     [r'crates\.io/crates/clap/.*dependencies']),
    ('N03', 'about:blank', 'open the issues of the flask repository of pallets on GitHub',
     [r'github\.com/pallets/flask/issues']),
    ('N04', 'about:blank', 'open the newest papers about machine learning on arXiv',
     [r'arxiv\.org/(list/(cs\.LG|stat\.ML)/|search.*machine.{1,3}learning.*order=-announced_date)']),
    ('N05', 'https://www.selenium.dev/selenium/web/web-form.html',
     'write see you soon in the text area and submit the form',
     [r'submitted-form\.html', r'(?i)my-textarea=see(\+|%20)you(\+|%20)soon']),
    ('N06', 'https://www.selenium.dev/selenium/web/web-form.html',
     'choose Two in the dropdown and submit the form',
     [r'submitted-form\.html', r'my-select=2']),
    ('N07', 'about:blank', 'open the Mozilla documentation about flexbox',
     [r'(?i)developer\.mozilla\.org/.*flex']),
    ('N08', 'about:blank', 'open the Wikipedia article about Mount Everest and then open its history page',
     [r'wikipedia\.org/.*Mount_Everest.*action=history']),
    ('N09', 'about:blank', 'look up the word ephemeral in the Merriam Webster dictionary',
     [r'merriam-webster\.com/dictionary/ephemeral']),
    ('N10', 'about:blank', 'open the show section of Hacker News',
     [r'news\.ycombinator\.com/show']),
    ('N11', 'about:blank', 'search DuckDuckGo for northern lights and show only the videos',
     [r'duckduckgo\.com/.*northern.{1,3}lights', r'ia[rx]?=videos']),
    ('N12', 'about:blank', 'open the latest release of the node repository of nodejs on GitHub',
     [r'github\.com/nodejs/node/releases/(latest|tag/)']),
    ('N13', 'about:blank', 'go to Project Gutenberg, search for Dracula and open the book',
     [r'gutenberg\.org/ebooks/\d+']),
    ('N14', 'about:blank', 'open the Python documentation of the pathlib module',
     [r'docs\.python\.org/.*library/pathlib']),
]

PORT = 9333


def address():
    """The address of the newest tab of the test browser, from Chrome itself.

    A check through UI Automation loads the PC and reads the same data as Blue Moon."""
    try:
        with urllib.request.urlopen(f'http://127.0.0.1:{PORT}/json', timeout=3) as reply:
            tabs = [t for t in json.load(reply) if t.get('type') == 'page']
    except (OSError, ValueError):
        return ''
    return tabs[0]['url'].split('://', 1)[-1].removeprefix('www.') if tabs else ''


def windows(pid):
    u = ctypes.windll.user32
    found = []

    def each(h, _):
        owner = ctypes.wintypes.DWORD()
        u.GetWindowThreadProcessId(ctypes.c_void_p(h), ctypes.byref(owner))
        if owner.value == pid and u.IsWindowVisible(ctypes.c_void_p(h)):
            found.append(h)
        return True

    u.EnumWindows(ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)(each), 0)
    return found


def front(pid, seconds=20):
    u = ctypes.windll.user32
    end = time.time() + seconds
    while time.time() < end:
        for h in windows(pid):
            k = ctypes.windll.kernel32
            holder = u.GetWindowThreadProcessId(ctypes.c_void_p(u.GetForegroundWindow()), None)
            me = k.GetCurrentThreadId()
            u.AttachThreadInput(me, holder, True)
            u.ShowWindow(ctypes.c_void_p(h), 3)
            u.BringWindowToTop(ctypes.c_void_p(h))
            u.SetForegroundWindow(ctypes.c_void_p(h))
            u.AttachThreadInput(me, holder, False)
            time.sleep(2)
            if u.GetForegroundWindow() == h:
                return True
        time.sleep(.5)
    return False


def close_leftovers():
    """A test browser that stayed open takes each new start, and then no new window comes."""
    script = ('Get-CimInstance Win32_Process -Filter "Name=\'chrome.exe\'" | '
              f"Where-Object {{ $_.CommandLine -like '*{PROFILE}*' }} | "
              'ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }')
    subprocess.run(['powershell', '-NoProfile', '-Command', script], stdin=subprocess.DEVNULL,
                   check=False, timeout=90)


def is_asking():
    """BMB_ASK=1: both agents keep their questions. With nobody at the PC, a risky step is then
    not approved: Blue Moon and Freefall both take no answer as "no". Ordinary steps still act."""
    return os.environ.get('BMB_ASK') == '1'


def command(agent, wav, say, voice):
    """Record the sentence and give the command that makes the agent do it."""
    if agent == 'freefall':
        cfg = BOX / 'freefall.toml'
        cfg.write_text(FF_CONFIG, encoding='utf-8')
        # The sentence goes in as text: a perfect transcript with no delay. Its recommended
        # speech model cannot be installed now, so its hearing is not judged here.
        # No questions, as for Blue Moon.
        # Freefall works on the whole desktop, so it keeps its questions. FREEFALL_NO_CONFIRM=1
        # turns them off, as for Blue Moon: then run it on a PC that holds nothing of value.
        is_quiet = os.environ.get('FREEFALL_NO_CONFIRM') == '1' and not is_asking()
        no_questions = ['--no-confirm'] if is_quiet else []
        return [str(FREEFALL / '.venv' / 'Scripts' / 'freefall.exe'), 'run', '--config', str(cfg),
                '--provider', 'openai-compatible:claude-haiku', '--decider', 'local', '--text', say,
                '--live', '--yes-live', *no_questions, '--max-turns', '30',
                '--runs-dir', str(BOX / 'freefall-runs')]
    cfg = BOX / 'bmb.toml'
    cfg.write_text(CONFIG + ('' if is_asking() else NEVER_ASK), encoding='utf-8')
    # BMB_TYPED=1: both agents get typed text, so only the acting is compared.
    if os.environ.get('BMB_TYPED'):
        return [EXE, 'flow', '--say', 'Blue Moon, ' + say, '--config', str(cfg)]
    # A person says "archive"; the Windows voice reads "arXiv" as "ar fourteen".
    speak('Blue Moon, ' + say.replace('arXiv', 'archive'), wav, voice)
    add_silence(wav, LIMIT + 5)
    return [EXE, 'flow', '--recording', str(wav), '--config', str(cfg)]


def attempt(name, start, say, patterns, voice, agent):
    row = {'task': name, 'say': say, 'agent': agent}
    wav = BOX / f'{agent}-{name}-{int(time.time())}.wav'
    log = wav.with_suffix('.log')
    line = command(agent, wav, say, voice)
    # An address that Blue Moon opens must land in the test profile, not in the profile of the person.
    env = dict(os.environ, OPENAI_COMPATIBLE_API_KEY=TOKEN, PYTHONIOENCODING='utf-8', PYTHONUNBUFFERED='1',
               BLUEMOON_BROWSER_ARGS=f'--user-data-dir={PROFILE}')
    close_leftovers()
    open_browser = [CHROME, f'--user-data-dir={PROFILE}', f'--remote-debugging-port={PORT}', '--no-first-run', '--hide-crash-restore-bubble',
                                '--no-default-browser-check', '--start-maximized', start]
    browser = subprocess.Popen(open_browser)
    try:
        if not front(browser.pid):
            # One more start: a window that stays behind would lose the task.
            close_leftovers()
            browser = subprocess.Popen(open_browser)
            if not front(browser.pid):
                return dict(row, result='not run', why='the browser did not come to the front')
        began, seen, took = time.time(), '', None
        with log.open('w', encoding='utf-8', errors='replace') as out:
            flow = subprocess.Popen(line, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                    stderr=subprocess.STDOUT, text=True, encoding='utf-8', errors='replace')
            # When the agent had the words: the end of speech, or the task line of Freefall.
            # Both programs are timed from there, so the start and the speaking do not count.
            heard = []

            def pump():
                for row_of_log in flow.stdout:
                    out.write(row_of_log)
                    out.flush()
                    spoke = re.match(r'\s*(\d+) ms after the last word', row_of_log)
                    if not heard and (spoke or '] task:' in row_of_log):
                        heard.append(time.time() - began - (int(spoke[1]) / 1000 if spoke else 0))

            reader = threading.Thread(target=pump, daemon=True)
            reader.start()
            while time.time() - began < LIMIT and flow.poll() is None:
                time.sleep(1)
                seen = address()
                if seen and all(re.search(p, seen) for p in patterns):
                    took = round(time.time() - began)
                    break
                said = log.read_text(encoding='utf-8', errors='replace')
                if 'stopped:' in said:  # "gives up:" can hand the task to the picture agent
                    break
            if flow.poll() is None:
                # With its children: freefall.exe only starts Python, which would act on.
                subprocess.run(['taskkill', '/F', '/T', '/PID', str(flow.pid)], capture_output=True, check=False)
            if not took:  # An agent that ended on its own can leave the page still loading.
                time.sleep(3)
                seen = address()
                if seen and all(re.search(p, seen) for p in patterns):
                    took = round(time.time() - began)
            reader.join(timeout=10)
        if 'You took over' in log.read_text(encoding='utf-8', errors='replace'):
            return dict(row, result='not run', why='the person used the PC')
                # A check for robots is the site's doing, not a result of the program.
        if not took and re.search(r'amazon\.[^/]+/(checkpoint|errors/validateCaptcha)', seen or ''):
            return dict(row, result='not run', why='the site asked for a robot check', address=seen, log=log.name)
        after = round(took - heard[0], 1) if took and heard else None
        return dict(row, result='pass' if took else 'fail', seconds=took, after_words=after, address=seen,
                    log=log.name)
    finally:
        for h in windows(browser.pid):
            ctypes.windll.user32.PostMessageW(ctypes.c_void_p(h), 0x0010, 0, 0)
        time.sleep(3)


def main(wanted):
    BOX.mkdir(parents=True, exist_ok=True)
    agent = 'bluemoon'
    if wanted[:1] == ['freefall']:
        agent, wanted = 'freefall', wanted[1:]
    end = time.time() + 900
    while not is_free():
        if time.time() > end:
            print('The PC stayed in use. Nothing ran.')
            return 2
        time.sleep(5)
    # A new profile for each run: no cookie and no sign-in stays from the last one.
    close_leftovers()
    shutil.rmtree(PROFILE, ignore_errors=True)
    rows, out = [], BOX / f'web-{agent}-{int(time.time())}.json'
    # A repeated id runs the task again.
    chosen = [t for one in wanted for t in TASKS if t[0] == one] if wanted else TASKS
    for index, (name, start, say, patterns) in enumerate(chosen):
        row = attempt(name, start, say, patterns, VOICES[index % 2], agent)
        rows.append(row)
        out.write_text(json.dumps(rows, indent=1), encoding='utf-8')
        print(f"{row['result']:8} {name} {row.get('seconds') or '-'} s, after the words {row.get('after_words') or '-'} s  "
              f"{row.get('address', row.get('why', ''))}", flush=True)
        if row.get('why') == 'the person used the PC':
            break
    ran = [r for r in rows if r['result'] != 'not run']
    print(f"passed {sum(r['result'] == 'pass' for r in ran)} of {len(ran)} run  ({out.name})")
    return 0


def with_bridge(wanted):
    """Freefall needs the model server while it runs, and no longer."""
    if wanted[:1] != ['freefall']:
        return main(wanted)
    bridge = subprocess.Popen([sys.executable, str(HERE / 'bridge.py')], stdin=subprocess.DEVNULL,
                              env=dict(os.environ, BRIDGE_TOKEN=TOKEN))
    try:
        time.sleep(2)
        if bridge.poll() is not None:
            print('The bridge did not start. Is its port in use?')
            return 2
        return main(wanted)
    finally:
        bridge.kill()


if __name__ == '__main__':
    sys.exit(with_bridge(sys.argv[1:]))
