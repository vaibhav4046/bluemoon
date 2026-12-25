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
from pathlib import Path

from bmb import BOX, CONFIG, EXE, VOICES, add_silence, idle, speak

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
]

ADDRESS = r'''
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
Add-Type 'using System;using System.Runtime.InteropServices;public class W{[DllImport("user32.dll")]public static extern IntPtr GetForegroundWindow();}'
$a=[System.Windows.Automation.AutomationElement]
$root=$a::FromHandle([W]::GetForegroundWindow())
# The first match only: a search of every box on a large page can take over 30 s.
$bar=New-Object System.Windows.Automation.PropertyCondition($a::NameProperty,'Address and search bar')
$e=$root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$bar)
if($e){$e.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value}
'''


def address():
    """The address of the browser in front. Empty if the front window is not a browser."""
    try:
        out = subprocess.run(['powershell', '-NoProfile', '-Command', ADDRESS], capture_output=True, text=True,
                             stdin=subprocess.DEVNULL, check=False, timeout=30)
    except subprocess.TimeoutExpired:
        return ''  # A busy PC: look again on the next turn.
    return out.stdout.strip()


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
            u.keybd_event(0x12, 0, 0, 0)  # A tap of Alt lets this program move a window to the front.
            u.keybd_event(0x12, 0, 2, 0)
            u.ShowWindow(ctypes.c_void_p(h), 3)
            u.SetForegroundWindow(ctypes.c_void_p(h))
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
        no_questions = ['--no-confirm'] if os.environ.get('FREEFALL_NO_CONFIRM') == '1' else []
        return [str(FREEFALL / '.venv' / 'Scripts' / 'freefall.exe'), 'run', '--config', str(cfg),
                '--provider', 'openai-compatible:claude-haiku', '--decider', 'local', '--text', say,
                '--live', '--yes-live', *no_questions, '--max-turns', '30',
                '--runs-dir', str(BOX / 'freefall-runs')]
    cfg = BOX / 'bmb.toml'
    cfg.write_text(CONFIG + NEVER_ASK, encoding='utf-8')
    speak('Blue Moon, ' + say, wav, voice)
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
    open_browser = [CHROME, f'--user-data-dir={PROFILE}', '--no-first-run', '--hide-crash-restore-bubble',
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
                    spoke = re.search(r'(\d+) ms after the last word', row_of_log)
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
                if 'gives up:' in said or 'stopped:' in said:
                    break
            if flow.poll() is None:
                flow.kill()
            if not took:  # An agent that ended on its own can leave the page still loading.
                time.sleep(3)
                seen = address()
                if seen and all(re.search(p, seen) for p in patterns):
                    took = round(time.time() - began)
            reader.join(timeout=10)
        if 'You took over' in log.read_text(encoding='utf-8', errors='replace'):
            return dict(row, result='not run', why='the person used the PC')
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
    while idle() < 45:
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
