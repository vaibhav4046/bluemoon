// "Connect your AI". The page never gets a stored key back.
const $ = (s, root = document) => root.querySelector(s);
const token = new URLSearchParams(location.hash.slice(1)).get('token')
  || $('meta[name="wf-token"]')?.content || '';
history.replaceState(null, '', location.pathname);

const POLL_MS = 3000;
const POLL_FOR_MS = 5 * 60 * 1000;
let planner = '';

async function api(path, body) {
  const answer = await fetch(path, {
    method: body ? 'POST' : 'GET',
    headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
    body: body && JSON.stringify(body),
  });
  const data = await answer.json().catch(() => ({}));
  if (!answer.ok) throw new Error(data.error || `Error ${answer.status}`);
  return data;
}

function button(text, act, kind = '') {
  const b = document.createElement('button');
  b.type = 'button';
  b.textContent = text;
  b.className = kind;
  b.addEventListener('click', act);
  return b;
}

function link(text, url) {
  const a = document.createElement('a');
  a.className = 'button';
  a.textContent = text;
  a.href = url;
  a.target = '_blank';
  a.rel = 'noreferrer';
  return a;
}

function row(name, logo, state) {
  const li = $('#row').content.cloneNode(true).firstElementChild;
  $('strong', li).textContent = name;
  $('.state', li).textContent = state;
  $('.logo', li).style.setProperty('--logo', `url("/assets/logos/${logo}.svg")`);
  return li;
}

function say(li, text, bad = false) {
  const p = $('.said', li);
  p.textContent = text;
  p.classList.toggle('bad', bad);
}

// Run one action of a row: buttons rest, errors show in the row.
async function during(li, text, work) {
  const buttons = [...li.querySelectorAll('button')];
  buttons.forEach((b) => { b.disabled = true; });
  say(li, text);
  try {
    await work();
  } catch (e) {
    say(li, e.message, true);
  } finally {
    buttons.forEach((b) => { b.disabled = false; });
  }
}

function use(li, body) {
  return during(li, 'Testing the model...', async () => {
    const done = await api('/api/accounts/use', body);
    planner = done.planner;
    await draw();
    showNow(`It answered in ${(done.ms / 1000).toFixed(1)} s.`);
  });
}

function showNow(extra = '') {
  const name = planner.replace(/^own-\w+-(.+)-(\d+):/, '$1:$2 / ');
  $('#now').textContent = planner ? `Blue Moon uses ${name}. ${extra}` : 'No model is connected yet.';
}

function isActive(id) {
  return planner === id || planner.startsWith(`${id}:`);
}

function waitForSignIn(li, id) {
  const end = Date.now() + POLL_FOR_MS;
  const look = async () => {
    if (Date.now() > end) return say(li, 'No sign-in yet. Click Sign in to try again.');
    const { sign_ins: all } = await api('/api/accounts').catch(() => ({ sign_ins: [] }));
    const found = all.find((a) => a.id === id);
    if (found?.ready) return use(li, { spec: found.spec });
    return setTimeout(look, POLL_MS);
  };
  setTimeout(look, POLL_MS);
}

function signInRow(a) {
  const active = isActive(a.spec.split(':')[0]);
  const state = active ? 'In use' : a.ready ? 'Signed in' : a.installed ? 'Not signed in' : 'Its program is not installed';
  const li = row(a.name, a.logo, state);
  li.classList.toggle('active', active);
  li.title = a.note;
  if (a.problem) say(li, a.problem, true);
  const signIn = () => during(li, '', async () => {
    await api('/api/accounts/signin', { id: a.id });
    say(li, 'Finish the sign-in in the window that opened. This page continues by itself.');
    waitForSignIn(li, a.id);
  });
  if (!a.installed) $('.do', li).append(link('Get it', a.get));
  else if (!a.ready) $('.do', li).append(button('Sign in', signIn, 'main'));
  else $('.do', li).append(button(active ? 'Test' : 'Use', () => use(li, { spec: a.spec }), active ? '' : 'main'));
  return li;
}

function chooseModel(li, id, models) {
  const more = $('.more', li);
  const select = document.createElement('select');
  select.setAttribute('aria-label', 'Model');
  select.append(...models.slice(0, 60).map((m) => new Option(m, m)));
  more.replaceChildren(select, button('Use this model', () => use(li, { spec: `${id}:${select.value}` }), 'main'));
  more.hidden = false;
  say(li, 'The key works. The first model is a quick one.');
}

function askForKey(li, a) {
  const more = $('.more', li);
  const input = document.createElement('input');
  input.type = 'password';
  input.autocomplete = 'off';
  input.placeholder = 'Paste the key';
  input.setAttribute('aria-label', `Key for ${a.name}`);
  const save = () => during(li, 'Checking the key...', async () => {
    const { models } = await api('/api/accounts/key', { id: a.id, key: input.value });
    input.value = '';
    chooseModel(li, a.id, models);
  });
  input.addEventListener('keydown', (e) => { if (e.key === 'Enter') save(); });
  more.replaceChildren(input, button('Save', save, 'main'));
  more.hidden = false;
  say(li, '');
  input.focus();
}

function keyRow(a) {
  const active = isActive(a.id);
  const li = row(a.name, a.logo, active ? 'In use' : a.stored ? 'Key saved' : a.ready ? 'Key found in Windows' : 'No key');
  li.classList.toggle('active', active);
  const models = () => during(li, 'Reading the models...', async () => {
    chooseModel(li, a.id, (await api('/api/accounts/models', { id: a.id })).models);
  });
  const remove = () => during(li, '', async () => {
    await api('/api/accounts/remove', { id: a.id });
    await draw();
  });
  if (a.ready) $('.do', li).append(button('Choose model', models), button('New key', () => askForKey(li, a)), ...(a.stored ? [button('Remove', remove, 'plain')] : []));
  else $('.do', li).append(link('Get a key', a.get), button('Paste key', () => askForKey(li, a), 'main'));
  return li;
}

function localRow(m) {
  const { spec } = m;
  const li = row(m.model, spec.startsWith('lmstudio') ? 'lmstudio' : 'ollama', 'On this PC');
  $('.do', li).append(button('Use', () => use(li, { spec })));
  return li;
}

function clientRow(c) {
  const logos = { opencode: 'opencode', openclaw: 'openclaw', hermes: 'hermesagent', codex: 'openai', gemini: 'gemini' };
  const logo = Object.keys(logos).find((k) => c.id.includes(k));
  const li = row(c.display_name, logo ? logos[logo] : 'claude', c.connected ? 'Connected' : 'Installed');
  if (!logo && !c.id.includes('claude')) $('.logo', li).style.visibility = 'hidden';
  const connect = () => during(li, '', async () => {
    const { outcome } = await api('/api/connect', { client: c.id });
    await draw();
    $('#now').textContent = outcome?.message || 'Connected.';
  });
  if (!c.connected) $('.do', li).append(button('Connect', connect));
  return li;
}

async function draw() {
  const data = await api('/api/accounts');
  planner = data.planner || '';
  $('#sign-ins').replaceChildren(...data.sign_ins.map(signInRow));
  $('#keys').replaceChildren(...data.keys.map(keyRow));
  $('#local').replaceChildren(...(data.local || []).slice(0, 12).map(localRow));
  $('#clients').replaceChildren(...data.clients.filter((c) => c.detected).map(clientRow));
  showNow();
}

$('#own').addEventListener('submit', (e) => {
  e.preventDefault();
  const form = e.currentTarget;
  use(form, Object.fromEntries(new FormData(form)));
});

draw().catch((e) => { $('#now').textContent = e.message; });
