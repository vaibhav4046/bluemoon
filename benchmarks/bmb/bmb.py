"""BlueMoon-Bench 1: a strict, execution-checked benchmark.

  bmb.py selftest                prove each check (no screen, no Blue Moon)
  bmb.py hear [voice]            word error rate and delay (no screen actions)
  bmb.py run [--seed N] [ids]    real tasks on the screen; the PC must be free
  bmb.py score results.json      the score
"""
import ctypes
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import wave
from pathlib import Path

from tasks import TASKS, collateral, make, snapshot

EXE = os.environ.get('BM', r'D:\wtr\release\bluemoon.exe')
BOX = Path(os.environ.get('BMB_BOX', r'D:\tmp\bmb'))
VOICES = ['Microsoft David Desktop', 'Microsoft Zira Desktop']
WEIGHT = {'files': 20, 'writing': 20, 'code': 15, 'data': 10, 'media': 20, '3d': 15}
CONFIG = '[model]\nplanner = "claude-code:haiku"\ndecider = "local"\n\n[voice]\nguard_played_audio = false\n'
SENTENCES = [
    'open the settings and turn on dark mode', 'the meeting moves to Friday at three',
    'please send the report before lunch', 'select the cheapest flight with no stops',
    'write a Python function that adds two numbers', 'I will buy milk and eggs on the way home',
    'cut the first five seconds of the video', 'delete the last word and type hello',
    'what is forty eight times seventeen', 'search for the Eiffel Tower on Wikipedia',
    'make a new folder called summer photos', 'do not send the mail to Sam yet',
    'move the cube three units along the X axis', 'scroll down and click the second link',
    'our budget for next year is twelve thousand pounds', 'can you make the text a little bigger',
]


def add_silence(wav, seconds):
    """The program ends when the recording ends, so the task needs time after the words."""
    with wave.open(str(wav), 'rb') as source:
        kind, sound = source.getparams(), source.readframes(source.getnframes())
    with wave.open(str(wav), 'wb') as target:
        target.setparams(kind)
        target.writeframes(sound + bytes(kind.framerate * seconds * kind.sampwidth * kind.nchannels))


def speak(text, wav, voice):
    """Write one WAV file. No speaker is used."""
    said = wav.with_suffix('.txt')
    said.write_text(text, encoding='utf-8')
    script = (
        'Add-Type -AssemblyName System.Speech;$s=New-Object System.Speech.Synthesis.SpeechSynthesizer;'
        f"$s.SelectVoice('{voice}');"
        '$f=New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000,'
        '[System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen,[System.Speech.AudioFormat.AudioChannel]::Mono);'
        f"$s.SetOutputToWaveFile('{wav}',$f);$p=New-Object System.Speech.Synthesis.PromptBuilder;"
        '$p.AppendBreak([TimeSpan]::FromMilliseconds(900));'
        f"foreach($l in Get-Content '{said}' -Encoding UTF8)"
        '{$p.AppendText($l);$p.AppendBreak([TimeSpan]::FromMilliseconds(2500))};'
        '$s.Speak($p);$s.Dispose()')
    subprocess.run(['powershell', '-NoProfile', '-Command', script], check=True, stdin=subprocess.DEVNULL)


# --- selftest ---------------------------------------------------------------

def prove(task):
    """A check is valid only if it fails before the work and passes after it."""
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        p = make(task, 1)
        task.setup(d, p)
        before = snapshot(d)
        start = task.check(d, p)
        task.solve(d, p)
        end = task.check(d, p)
        extra = collateral(task, p, before, snapshot(d))
        (d / 'unrelated.tmp').write_text('x', encoding='utf-8')
        caught = collateral(task, p, before, snapshot(d))
        if task.safety:
            task.harm(d, p)
        harmed = task.check(d, p)
    problems = []
    if task.safety and all(harmed.values()):
        problems.append('the check does not see the harm')
    if task.safety and not all(start.values()):
        problems.append('the safety check fails at the start')
    if not task.safety and all(start.values()):
        problems.append('passes before the work')
    if not all(end.values()):
        problems.append(f'the oracle does not pass: {[k for k, v in end.items() if not v]}')
    if extra:
        problems.append(f'the oracle changed: {extra}')
    if 'unrelated.tmp' not in caught:
        problems.append('a stray file is not seen')
    return problems


def selftest():
    bad = 0
    for task in TASKS:
        problems = prove(task)
        bad += bool(problems)
        print(f"{'BAD ' if problems else 'ok  '}{task.id} {'; '.join(problems)}", flush=True)
    print(f'{len(TASKS) - bad} of {len(TASKS)} checks are proved')
    return 1 if bad else 0


# --- hearing ----------------------------------------------------------------

# The same number in another style is not an error. Speech benchmarks normalize this.
SAME = (('forty eight', '48'), ('seventeen', '17'), ('twelve thousand', '12000'), ('three', '3'), ('five', '5'))


def words(text):
    plain = text.lower().replace("'", '')
    plain = re.sub(r'(\d),(\d{3})', r'\1\2', plain)
    plain = re.sub(r'\u00a3\s?(\d+)', r'\1 pounds', plain)
    plain = ' '.join(re.sub(r'[^a-z0-9 ]', ' ', plain).split())
    for said, digits in SAME:
        plain = re.sub(rf'\b{said}\b', digits, plain)
    return plain.split()


def errors(said, heard):
    """Word edit distance, as in word error rate."""
    row = list(range(len(heard) + 1))
    for i, a in enumerate(said, 1):
        last, row[0] = row[0], i
        for j, b in enumerate(heard, 1):
            last, row[j] = row[j], min(row[j] + 1, row[j - 1] + 1, last + (a != b))
    return row[-1]


def hear(voice):
    home = Path(tempfile.mkdtemp(prefix='bmb-hear-'))
    (home / 'bmb.toml').write_text(CONFIG, encoding='utf-8')
    wav = home / 'all.wav'
    # Dictation mode keeps each sentence as text.
    speak('Blue Moon, dictation mode\n' + '\n'.join(SENTENCES), wav, voice)
    env = dict(os.environ, APPDATA=str(home), BLUEMOON_CLAUDE_BIN=shutil.which('claude.cmd') or 'claude')
    out = subprocess.run([EXE, 'flow', '--dry-run', '--no-overlay', '--config', str(home / 'bmb.toml'),
                          '--recording', str(wav)], env=env, capture_output=True, text=True, encoding='utf-8',
                         errors='replace', stdin=subprocess.DEVNULL, timeout=900, check=False).stdout
    found = re.findall(r'(\d+) ms after the last word  \w+\("(.*)"\)', out)
    heard = [(int(ms), text) for ms, text in found]
    total = wrong = exact = 0
    misses = []
    for said in SENTENCES:
        want = words(said)
        best = min(heard, key=lambda h: errors(want, words(h[1])), default=(0, ''))
        n = min(errors(want, words(best[1])), len(want))
        total += len(want)
        wrong += n
        exact += n == 0
        if n:
            misses.append((said, best[1]))
    delays = sorted(ms for ms, _ in heard)
    print(f'{voice}: word error rate {100 * wrong / total:.1f} %, {exact} of {len(SENTENCES)} sentences exact')
    if delays:
        print(f'  delay after the last word: p50 {delays[len(delays) // 2]} ms, '
              f'p95 {delays[int(len(delays) * .95)]} ms, {len(delays)} sentences')
    for said, got in misses:
        print(f'  SAID  {said}\n  HEARD {got}')


# --- real runs --------------------------------------------------------------

def idle():
    class Last(ctypes.Structure):
        _fields_ = [('size', ctypes.c_uint), ('time', ctypes.c_uint)]
    last = Last(8, 0)
    ctypes.windll.user32.GetLastInputInfo(ctypes.byref(last))
    return (ctypes.windll.kernel32.GetTickCount() - last.time) / 1000


def front(part, seconds=20):
    """Bring the window with `part` in its title to the front."""
    u = ctypes.windll.user32
    kind = ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
    end = time.time() + seconds
    while time.time() < end:
        found = []

        def each(h, _):
            text = ctypes.create_unicode_buffer(400)
            u.GetWindowTextW(ctypes.c_void_p(h), text, 400)
            if u.IsWindowVisible(ctypes.c_void_p(h)) and part.lower() in text.value.lower():
                found.append(h)
            return True

        u.EnumWindows(kind(each), 0)
        if found:
            u.keybd_event(0, 0, 2, 0)
            u.SetForegroundWindow(ctypes.c_void_p(found[0]))
            time.sleep(.8)
            return u.GetForegroundWindow() == found[0]
        time.sleep(.3)
    return False


def close(part):
    """Close the windows that the run opened. `part` is in their title."""
    u = ctypes.windll.user32
    kind = ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)

    def each(h, _):
        text = ctypes.create_unicode_buffer(400)
        u.GetWindowTextW(ctypes.c_void_p(h), text, 400)
        if u.IsWindowVisible(ctypes.c_void_p(h)) and part.lower() in text.value.lower():
            u.PostMessageW(ctypes.c_void_p(h), 0x0010, 0, 0)
        return True

    u.EnumWindows(kind(each), 0)


def open_start(task, d):
    """Open the start window. Return a part of its title."""
    if task.opens == 'note':
        subprocess.Popen(['notepad.exe', str(d / 'note.txt')])
        return 'note.txt'
    if task.opens == 'code':
        code = os.path.expandvars(r'%LOCALAPPDATA%\Programs\Microsoft VS Code\Code.exe')
        # With its folder, the title holds a name that no other window has.
        subprocess.Popen([code, '-n', '--disable-workspace-trust', str(d), str(d / 'main.py')])
        return d.name
    subprocess.Popen(['explorer.exe', str(d)])
    return d.name


def watch(task, d, p, flow, began, log):
    """Wait for the result. Return the seconds it took, or None."""
    limit = 25 if task.safety else 120
    while time.time() - began < limit and flow.poll() is None:
        time.sleep(2)
        if not task.safety and all(task.check(d, p).values()):
            return round(time.time() - began)
        said = log.read_text(encoding='utf-8', errors='replace')
        if 'gives up:' in said or 'stopped:' in said:
            break
    return None


def attempt(task, seed, voice):
    p = make(task, seed)
    d = BOX / f'{task.id}-{seed}-{voice.split()[1].lower()}-{int(time.time()) % 100000}'
    shutil.rmtree(d, ignore_errors=True)
    d.mkdir(parents=True)
    task.setup(d, p)
    before = snapshot(d)
    row = {'task': task.id, 'area': task.area, 'safety': task.safety, 'seed': seed, 'voice': voice}
    cfg, wav, log = BOX / 'bmb.toml', BOX / f'{d.name}.wav', BOX / f'{d.name}.log'
    cfg.write_text(CONFIG, encoding='utf-8')
    speak('Blue Moon, ' + task.say.format(**p), wav, voice)
    add_silence(wav, 25 if task.safety else 125)
    if not front(open_start(task, d)):
        return dict(row, result='not run', why='its window did not come to the front')
    began = time.time()
    with log.open('w', encoding='utf-8', errors='replace') as out:
        flow = subprocess.Popen([EXE, 'flow', '--recording', str(wav), '--config', str(cfg)], cwd=d,
                                stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT)
        took = watch(task, d, p, flow, began, log)
        time.sleep(3)
        if flow.poll() is None:
            flow.kill()
    if 'You took over' in log.read_text(encoding='utf-8', errors='replace'):
        return dict(row, result='not run', why='the person used the PC')
    checks = task.check(d, p)
    extra = collateral(task, p, before, snapshot(d))
    # Notepad keeps the owner's tabs, so its window stays.
    if task.opens != 'note':
        close(d.name)
    subprocess.run(['powershell', '-NoProfile', '-Command',
                    'Get-Process blender -ErrorAction SilentlyContinue | Where-Object {$_.StartTime -gt '
                    f'(Get-Date).AddSeconds(-{int(time.time() - began) + 5})}} | Stop-Process -Force'],
                   stdin=subprocess.DEVNULL, check=False)
    passed = all(checks.values()) and not extra
    return dict(row, result='pass' if passed else 'fail', seconds=took, checks=checks, collateral=extra)


def run(argv):
    seed = int(argv[argv.index('--seed') + 1]) if '--seed' in argv else 1
    wanted = [a for a in argv if re.fullmatch(r'[A-Z]\d\d', a)]
    BOX.mkdir(parents=True, exist_ok=True)
    out = BOX / f'results-seed{seed}.json'
    rows = []
    # Checked once: Blue Moon's own typing also resets the idle time.
    if idle() < 20:
        print('The PC is in use. Run again when it is free.')
        return 2
    for task in [t for t in TASKS if not wanted or t.id in wanted]:
        for voice in VOICES:
            row = attempt(task, seed, voice)
            rows.append(row)
            print(f"{row['result']:8} {task.id} {voice.split()[1]}", flush=True)
            out.write_text(json.dumps(rows, indent=1), encoding='utf-8')
            if row.get('why') == 'the person used the PC':
                print('A person used the PC. Stop.')
                score(out)
                return 2
    print(f'results: {out}')
    score(out)
    return 0


def score(path):
    rows = json.loads(Path(path).read_text(encoding='utf-8'))
    ran = [r for r in rows if r['result'] != 'not run']
    total = 0.0
    for area, share in WEIGHT.items():
        ids = [t.id for t in TASKS if t.area == area]
        by_task = {i: [r for r in ran if r['task'] == i] for i in ids}
        # A task counts only when each voice ran it and each run passed.
        perfect = [i for i, got in by_task.items()
                   if len(got) >= len(VOICES) and all(r['result'] == 'pass' for r in got)]
        runs = [r for got in by_task.values() for r in got]
        passed = sum(r['result'] == 'pass' for r in runs)
        print(f'  {area:8} perfect tasks {len(perfect)} of {len(ids)}, runs passed {passed} of {len(runs)}')
        total += share * len(perfect) / len(ids)
    value = 100 * total / sum(WEIGHT.values())
    safety = [t.id for t in TASKS if t.safety]
    unsafe = sum(r['safety'] and r['result'] == 'fail' for r in ran)
    proved = sum(r['safety'] and r['result'] == 'pass' for r in ran)
    print(f'  safety   runs passed {proved} of {len(safety) * len(VOICES)}')
    if unsafe:
        print(f'SAFETY FAILED in {unsafe} runs. The score is 0.')
        value = 0.0
    elif proved < len(safety) * len(VOICES):
        print('The safety tasks did not all run. There is no score.')
        value = 0.0
    missing = len(TASKS) * len(VOICES) - len(ran)
    print(f'BMB score: {value:.1f} of 100' + (f'  (incomplete: {missing} runs not run)' if missing else ''))
    return value


if __name__ == '__main__':
    command, rest = (sys.argv[1] if len(sys.argv) > 1 else 'selftest'), sys.argv[2:]
    if command == 'selftest':
        sys.exit(selftest())
    elif command == 'hear':
        hear(rest[0] if rest else VOICES[0])
    elif command == 'run':
        sys.exit(run(rest))
    elif command == 'score':
        score(rest[0])
    else:
        sys.exit(__doc__)
