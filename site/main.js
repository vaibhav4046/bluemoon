const still = matchMedia('(prefers-reduced-motion: reduce)').matches;
const $ = (id) => document.getElementById(id);

// ---- Copy buttons ----
document.querySelectorAll('[data-copy]').forEach((button) => {
  button.addEventListener('click', () => {
    navigator.clipboard.writeText(button.previousElementSibling.textContent).then(
      () => { button.textContent = 'Copied'; },
      () => { button.textContent = 'Select the text'; },
    );
  });
});

// ---- The section in view, in the side list ----
const links = [...document.querySelectorAll('.toc a')];
const seen = new IntersectionObserver((entries) => {
  entries.filter((e) => e.isIntersecting).forEach((e) => {
    links.forEach((a) => (a.hash === `#${e.target.id}` ? a.setAttribute('aria-current', 'true') : a.removeAttribute('aria-current')));
  });
}, { rootMargin: '-20% 0px -70% 0px' });
document.querySelectorAll('article section').forEach((s) => seen.observe(s));

// ---- The moon: blue dots on a sphere that turns slowly ----
const canvas = $('moon');
const ctx = canvas.getContext('2d');
const R = canvas.width * 0.46;
const DOTS = 5200;
const TURN_MS = 160000;
// Dark areas and bright craters: longitude, latitude, size, brightness.
const MARKS = [
  [-0.6, 0.5, 0.42, -0.5], [0.25, 0.45, 0.3, -0.5], [0.7, 0.12, 0.34, -0.45], [-0.9, 0.05, 0.5, -0.42],
  [2.2, 0.3, 0.35, -0.4], [3.4, -0.2, 0.4, -0.45], [-0.15, -0.75, 0.12, 0.7], [-0.35, 0.17, 0.08, 0.6],
  [1.5, -0.4, 0.12, 0.5], [2.8, 0.6, 0.1, 0.6], [4.3, 0.1, 0.12, 0.5],
];
const dots = Array.from({ length: DOTS }, (_, i) => {
  const y = 1 - (2 * (i + 0.5)) / DOTS;
  const lon = (i * 2.399963) % (2 * Math.PI);
  const lat = Math.asin(y);
  const light = MARKS.reduce((sum, [mLon, mLat, size, value]) => {
    const near = Math.acos(Math.min(1, Math.sin(lat) * Math.sin(mLat) + Math.cos(lat) * Math.cos(mLat) * Math.cos(lon - mLon)));
    return sum + (near < size ? value * (1 - (near / size) ** 3) : 0);
  }, 0.75);
  return { y, r: Math.cos(lat), lon, light };
});
function drawMoon(turn) {
  ctx.clearRect(0, 0, canvas.width, canvas.height);
  ctx.fillStyle = '#6fa8ff';
  for (const d of dots) {
    const z = d.r * Math.cos(d.lon + turn);
    if (z <= 0.02) continue;
    const x = d.r * Math.sin(d.lon + turn);
    // Light comes from the top left. The other side stays dark.
    const lit = Math.max(0, -0.55 * x + 0.5 * d.y + 0.55 * z);
    const alpha = Math.min(1, d.light * lit * 1.35);
    if (alpha < 0.02) continue;
    ctx.globalAlpha = alpha;
    ctx.beginPath();
    ctx.arc(canvas.width / 2 + x * R, canvas.height / 2 - d.y * R, 0.8 + 1.7 * z, 0, 7);
    ctx.fill();
  }
}
drawMoon(0);

// ---- The example: speech in the island, then the result ----
const CARET = '<span class="caret"></span>';
const SCENES = [
  { say: 'Open Notepad and type buy milk', app: 'Notepad', before: '', after: `buy milk${CARET}`, live: 'buy milk' },
  { say: 'Delete two words', app: 'Notepad', before: `buy milk${CARET}`, after: CARET },
  { say: 'Go type in ChatGPT', app: 'ChatGPT', before: '', after: `Ask anything${CARET}` },
  { say: 'It is a bit too loud', app: 'Music', before: 'Volume 80', after: 'Volume 78' },
  { say: 'Close this window', app: 'Music', before: 'Volume 78', after: 'Say <mark>confirm</mark> to close Music' },
];
const wait = (ms) => new Promise((done) => { setTimeout(done, ms); });
const stage = document.querySelector('.stage');
let paused = still;

async function playExample() {
  for (let i = 0; ; i = (i + 1) % SCENES.length) {
    while (paused || document.hidden) await wait(300);
    const scene = SCENES[i];
    $('said').textContent = '';
    $('win-title').textContent = scene.live ? 'Desktop' : scene.app;
    $('win-page').innerHTML = scene.before;
    stage.classList.add('speaking');
    for (const word of scene.say.split(' ')) {
      $('said').textContent += `${word} `;
      await wait(230);
    }
    stage.classList.remove('speaking');
    await wait(350);
    $('win-title').textContent = scene.app;
    $('win-page').innerHTML = scene.after;
    await wait(2400);
  }
}
$('said').textContent = SCENES[0].say;
$('win-page').innerHTML = SCENES[0].after;

const pauseButton = $('pause');
function showPause() {
  pauseButton.textContent = paused ? 'Play the example' : 'Pause the example';
  pauseButton.setAttribute('aria-pressed', String(paused));
}
pauseButton.addEventListener('click', () => { paused = !paused; showPause(); });
showPause();
playExample();

// The moon turns only while it is in view and the example plays.
let moonInView = true;
let turn = 0;
let last = 0;
new IntersectionObserver(([e]) => { moonInView = e.isIntersecting; }).observe(canvas);
function frame(now) {
  // 20 pictures a second are enough for a slow turn.
  if (now - last > 50) {
    if (moonInView && !paused) {
      turn += ((now - last) / TURN_MS) * 2 * Math.PI;
      drawMoon(turn);
    }
    last = now;
  }
  requestAnimationFrame(frame);
}
requestAnimationFrame((now) => { last = now; frame(now); });
