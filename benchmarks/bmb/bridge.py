"""An OpenAI-style server on this PC, backed by the Claude CLI.

  bridge.py [port]

It lets another agent use the same model as Blue Moon (claude-code:haiku), with
the same CLI flags and one warm process, so a comparison is fair. It listens on
127.0.0.1 only, serves only chat completions, and needs the key in BRIDGE_TOKEN.
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MODEL = 'haiku'
ARGS = ['-p', '--model', MODEL, '--input-format', 'stream-json', '--output-format', 'stream-json',
        '--verbose', '--include-partial-messages', '--tools', '', '--strict-mcp-config',
        '--setting-sources', '', '--safe-mode', '--no-session-persistence',
        '--system-prompt', 'Follow the instructions in the message. Reply with the requested text only.']
BINARY = shutil.which('claude.cmd') or shutil.which('claude')
SPARE = []
LOCK = threading.Lock()


def start():
    # The same as Blue Moon (claude_code.rs), so that both agents get the same model.
    env = dict(os.environ, CLAUDE_CODE_EFFORT_LEVEL='low')
    env.pop('MAX_THINKING_TOKENS', None)
    return subprocess.Popen([BINARY, *ARGS], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, cwd=tempfile.gettempdir(), text=True, encoding='utf-8',
                            env=env)


def take():
    with LOCK:
        process = SPARE.pop() if SPARE else start()
        SPARE.append(start())  # The next request starts warm.
    return process


def blocks(messages):
    """OpenAI messages as one Claude message: the text in order, and each picture."""
    out = []
    for message in messages:
        content = message.get('content') or ''
        parts = [{'type': 'text', 'text': content}] if isinstance(content, str) else content
        out.append({'type': 'text', 'text': f"[{message.get('role', 'user')}]"})
        for part in parts:
            if part.get('type') == 'image_url':
                head, data = part['image_url']['url'].split(',', 1)
                kind = head.removeprefix('data:').split(';')[0]
                out.append({'type': 'image', 'source': {'type': 'base64', 'media_type': kind, 'data': data}})
            elif part.get('text'):
                out.append({'type': 'text', 'text': part['text']})
    return out


def reply(messages):
    """Yield the answer as it arrives."""
    process = take()
    try:
        line = {'type': 'user', 'message': {'role': 'user', 'content': blocks(messages)}}
        process.stdin.write(json.dumps(line) + '\n')
        process.stdin.flush()
        for raw in process.stdout:
            event = json.loads(raw)
            if event.get('type') == 'stream_event':
                delta = event['event'].get('delta') or {}
                if delta.get('type') == 'text_delta':
                    yield delta['text']
                elif event['event'].get('type') == 'message_stop':
                    return  # The result line comes about 2 s later.
            elif event.get('type') == 'result':
                return
    finally:
        process.kill()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if not self.path.endswith('/chat/completions'):
            return self.send_error(404)
        # A local program or a web page must not spend the account of the person.
        if self.headers.get('authorization') != f"Bearer {os.environ['BRIDGE_TOKEN']}":
            return self.send_error(403)
        body = json.loads(self.rfile.read(int(self.headers['content-length'])))
        self.send_response(200)
        self.send_header('content-type', 'text/event-stream')
        self.end_headers()
        for text in reply(body['messages']):
            self.send_chunk({'choices': [{'index': 0, 'delta': {'content': text}}]})
        self.send_chunk({'choices': [{'index': 0, 'delta': {}, 'finish_reason': 'stop'}]})
        self.wfile.write(b'data: [DONE]\n\n')

    def send_chunk(self, chunk):
        self.wfile.write(f'data: {json.dumps(chunk)}\n\n'.encode())
        self.wfile.flush()


if __name__ == '__main__':
    if not os.environ.get('BRIDGE_TOKEN'):
        sys.exit('Set BRIDGE_TOKEN first.')
    with LOCK:
        SPARE.append(start())
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 8799
    ThreadingHTTPServer(('127.0.0.1', port), Handler).serve_forever()
