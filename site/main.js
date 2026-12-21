/* Blue Moon landing page behavior.
 * No network requests, no external libraries. Canopy Glass tokens drive every state.
 */
(function () {
  'use strict';

  var root = document.documentElement;
  var reduceMotion = window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  var THEME_KEY = 'bluemoon-site-theme';

  /* ---------- Theme ---------- */
  var themeMeta = document.querySelector('meta[name="theme-color"]');
  var themeToggle = document.getElementById('themeToggle');

  function applyTheme(theme, persist) {
    var next = theme === 'light' ? 'light' : 'dark';
    root.dataset.theme = next;
    if (themeMeta) {
      themeMeta.setAttribute('content', next === 'light' ? '#ECEFF4' : '#0D1016');
    }
    if (themeToggle) {
      var label = next === 'light' ? 'Switch to dark theme' : 'Switch to light theme';
      themeToggle.setAttribute('aria-label', label);
      themeToggle.setAttribute('title', label);
      themeToggle.setAttribute('aria-pressed', next === 'light' ? 'true' : 'false');
    }
    if (persist) {
      try {
        localStorage.setItem(THEME_KEY, next);
      } catch (e) {}
    }
  }

  applyTheme(root.dataset.theme, false);

  if (themeToggle) {
    themeToggle.addEventListener('click', function () {
      var next = root.dataset.theme === 'light' ? 'dark' : 'light';
      applyTheme(next, true);
      showToast(next === 'light' ? 'Light theme' : 'Dark theme');
    });
  }

  /* ---------- Toast ---------- */
  var toast = document.getElementById('toast');
  var toastTimer = null;

  function showToast(message) {
    if (!toast) return;
    toast.textContent = message;
    toast.classList.add('is-visible');
    window.clearTimeout(toastTimer);
    toastTimer = window.setTimeout(function () {
      toast.classList.remove('is-visible');
    }, 1900);
  }

  /* ---------- Header scroll state ---------- */
  var header = document.querySelector('.site-header');
  var scrollQueued = false;

  function syncHeader() {
    scrollQueued = false;
    if (!header) return;
    header.classList.toggle('is-scrolled', window.scrollY > 8);
  }

  window.addEventListener('scroll', function () {
    if (scrollQueued) return;
    scrollQueued = true;
    window.requestAnimationFrame(syncHeader);
  }, { passive: true });
  syncHeader();

  /* ---------- Scroll reveal ---------- */
  var revealNodes = Array.prototype.slice.call(document.querySelectorAll('.reveal'));

  if (reduceMotion || !('IntersectionObserver' in window)) {
    revealNodes.forEach(function (node) {
      node.classList.add('is-in');
    });
  } else {
    var revealObserver = new IntersectionObserver(function (entries) {
      entries.forEach(function (entry) {
        if (entry.isIntersecting) {
          entry.target.classList.add('is-in');
          revealObserver.unobserve(entry.target);
        }
      });
    }, { rootMargin: '0px 0px -8% 0px', threshold: 0.08 });

    revealNodes.forEach(function (node) {
      revealObserver.observe(node);
    });
  }

  /* ---------- Gallery ---------- */
  var galleryMain = document.getElementById('galleryMain');
  var galleryTitle = document.getElementById('galleryTitle');
  var galleryCaption = document.getElementById('galleryCaption');
  var thumbs = Array.prototype.slice.call(document.querySelectorAll('.thumb'));
  var swapTimer = null;

  function selectThumb(thumb, instant) {
    if (!galleryMain || !thumb) return;

    thumbs.forEach(function (item) {
      var active = item === thumb;
      item.classList.toggle('is-active', active);
      item.setAttribute('aria-pressed', active ? 'true' : 'false');
    });

    var src = thumb.getAttribute('data-src');
    var title = thumb.getAttribute('data-title') || '';
    var caption = thumb.getAttribute('data-caption') || '';
    var width = thumb.getAttribute('data-w');
    var height = thumb.getAttribute('data-h');

    function commit() {
      galleryMain.src = src;
      galleryMain.alt = title + ' screenshot';
      if (width) galleryMain.setAttribute('width', width);
      if (height) galleryMain.setAttribute('height', height);
      if (galleryTitle) galleryTitle.textContent = title;
      if (galleryCaption) galleryCaption.textContent = caption;
      galleryMain.classList.remove('is-swapping');
    }

    window.clearTimeout(swapTimer);

    if (instant || reduceMotion) {
      commit();
      return;
    }

    galleryMain.classList.add('is-swapping');
    swapTimer = window.setTimeout(commit, 170);
  }

  thumbs.forEach(function (thumb) {
    thumb.addEventListener('click', function () {
      selectThumb(thumb, false);
    });
  });

  /* Preload gallery sources so the first swap does not flash. */
  thumbs.forEach(function (thumb) {
    var src = thumb.getAttribute('data-src');
    if (!src) return;
    var img = new Image();
    img.decoding = 'async';
    img.src = src;
  });

  /* ---------- Instant commands cycling ---------- */
  var instItems = Array.prototype.slice.call(document.querySelectorAll('#instList .inst'));
  var instIndex = 0;
  var instTimer = null;

  function markInstant(index) {
    instItems.forEach(function (item, i) {
      item.classList.toggle('is-current', i === index);
    });
  }

  if (instItems.length) {
    markInstant(0);
    if (!reduceMotion) {
      instTimer = window.setInterval(function () {
        if (document.hidden) return;
        instIndex = (instIndex + 1) % instItems.length;
        markInstant(instIndex);
      }, 1700);
    }
  }

  /* ---------- Hero orb states ---------- */
  var orb = document.getElementById('heroOrb');
  var orbState = document.getElementById('orbState');
  var orbDetail = document.getElementById('orbDetail');
  var orbStates = [
    { state: 'listening', label: 'Listening', detail: 'Microphone open, native speech' },
    { state: 'thinking', label: 'Thinking', detail: 'Planner reading the frame' },
    { state: 'working', label: 'Working', detail: 'Command line running now' },
    { state: 'paused', label: 'Waiting for you', detail: 'Esc twice to stop' }
  ];
  var orbIndex = 0;

  function applyOrb(index) {
    var entry = orbStates[index];
    if (!entry || !orb) return;
    orb.setAttribute('data-state', entry.state);
    if (orbState) orbState.textContent = entry.label;
    if (orbDetail) orbDetail.textContent = entry.detail;
  }

  if (orb && orbState && orbDetail && !reduceMotion) {
    window.setInterval(function () {
      if (document.hidden) return;
      orbIndex = (orbIndex + 1) % orbStates.length;
      applyOrb(orbIndex);
    }, 2900);
  }

  /* ---------- Flight canvas: Drop along an upward quadratic Bezier ---------- */
  var canvas = document.getElementById('flightCanvas');
  var stage = document.getElementById('stage');

  if (canvas && stage && !reduceMotion && canvas.getContext) {
    var ctx = canvas.getContext('2d');
    var size = { w: 0, h: 0, dpr: 1 };
    var visible = true;
    var lastTime = 0;
    var flightClock = 0;
    var FLIGHT_MS = 5200;
    var PAUSE_MS = 1500;
    var CYCLE_MS = FLIGHT_MS + PAUSE_MS;
    var TRAIL_DOTS = 12;

    function resizeCanvas() {
      var rect = canvas.getBoundingClientRect();
      var dpr = Math.min(window.devicePixelRatio || 1, 2);
      size.w = rect.width;
      size.h = rect.height;
      size.dpr = dpr;
      canvas.width = Math.max(1, Math.round(rect.width * dpr));
      canvas.height = Math.max(1, Math.round(rect.height * dpr));
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    }

    function bezier(p0, p1, p2, t) {
      var inv = 1 - t;
      return {
        x: inv * inv * p0.x + 2 * inv * t * p1.x + t * t * p2.x,
        y: inv * inv * p0.y + 2 * inv * t * p1.y + t * t * p2.y
      };
    }

    function easeInOut(t) {
      return t < 0.5 ? 2 * t * t : 1 - Math.pow(-2 * t + 2, 2) / 2;
    }

    function coral(alpha, light) {
      return light
        ? 'rgba(200, 62, 18, ' + alpha + ')'
        : 'rgba(255, 114, 70, ' + alpha + ')';
    }

    function drawFlight(now) {
      var dt = lastTime ? Math.min(now - lastTime, 64) : 16;
      lastTime = now;
      flightClock = (flightClock + dt) % CYCLE_MS;

      var w = size.w;
      var h = size.h;
      var light = root.dataset.theme === 'light';
      ctx.clearRect(0, 0, w, h);

      var p0 = { x: w * 0.18, y: h * 0.83 };
      var p1 = { x: w * 0.46, y: h * 0.08 };
      var p2 = { x: w * 0.83, y: h * 0.24 };

      /* Faint static arc so the path reads even before the Drop flies. */
      ctx.save();
      ctx.beginPath();
      ctx.moveTo(p0.x, p0.y);
      ctx.quadraticCurveTo(p1.x, p1.y, p2.x, p2.y);
      ctx.setLineDash([3, 9]);
      ctx.lineWidth = 1;
      ctx.strokeStyle = light ? 'rgba(18, 22, 30, 0.12)' : 'rgba(255, 255, 255, 0.10)';
      ctx.stroke();
      ctx.restore();

      if (flightClock > FLIGHT_MS + 650) return;

      if (flightClock <= FLIGHT_MS) {
        var raw = flightClock / FLIGHT_MS;
        var t = easeInOut(raw);
        var pos = bezier(p0, p1, p2, t);

        for (var i = TRAIL_DOTS; i >= 1; i--) {
          var trailT = Math.max(0, t - i * 0.016);
          var trailPos = bezier(p0, p1, p2, trailT);
          var fade = 1 - i / (TRAIL_DOTS + 1);
          var radius = 2 + fade * 5.5;
          ctx.beginPath();
          ctx.arc(trailPos.x, trailPos.y, radius, 0, Math.PI * 2);
          ctx.fillStyle = coral(0.05 + fade * 0.2, light);
          ctx.fill();
        }

        /* Amber hold ring while the Drop is in flight. */
        ctx.beginPath();
        ctx.arc(pos.x, pos.y, 17 + Math.sin(raw * Math.PI) * 3, 0, Math.PI * 2);
        ctx.lineWidth = 1.25;
        ctx.strokeStyle = coral(0.28, light);
        ctx.stroke();

        var grad = ctx.createRadialGradient(
          pos.x - 5, pos.y - 6, 1.5,
          pos.x, pos.y, 15
        );
        if (light) {
          grad.addColorStop(0, '#FFD9C9');
          grad.addColorStop(0.45, '#E85A24');
          grad.addColorStop(1, '#A9300A');
        } else {
          grad.addColorStop(0, '#FFE1D5');
          grad.addColorStop(0.45, '#FF7246');
          grad.addColorStop(1, '#B83A14');
        }
        ctx.beginPath();
        ctx.arc(pos.x, pos.y, 14, 0, Math.PI * 2);
        ctx.fillStyle = grad;
        ctx.fill();

        ctx.beginPath();
        ctx.arc(pos.x - 4.2, pos.y - 4.6, 3.4, 0, Math.PI * 2);
        ctx.fillStyle = 'rgba(255, 255, 255, 0.62)';
        ctx.fill();
      } else {
        /* Landing ripple. */
        var ripple = (flightClock - FLIGHT_MS) / 650;
        for (var r = 0; r < 2; r++) {
          var rt = ripple - r * 0.22;
          if (rt <= 0 || rt >= 1) continue;
          ctx.beginPath();
          ctx.arc(p2.x, p2.y, 14 + rt * 46, 0, Math.PI * 2);
          ctx.lineWidth = 2 * (1 - rt);
          ctx.strokeStyle = coral((1 - rt) * 0.42, light);
          ctx.stroke();
        }
      }
    }

    function frame(now) {
      if (visible) drawFlight(now);
      else lastTime = now;
      window.requestAnimationFrame(frame);
    }

    resizeCanvas();
    if ('ResizeObserver' in window) {
      new ResizeObserver(resizeCanvas).observe(canvas);
    } else {
      window.addEventListener('resize', resizeCanvas);
    }
    if ('IntersectionObserver' in window) {
      new IntersectionObserver(function (entries) {
        visible = entries[0] ? entries[0].isIntersecting : true;
      }, { threshold: 0.02 }).observe(stage);
    }
    window.requestAnimationFrame(frame);
  }

  /* ---------- Copy buttons ---------- */
  function legacyCopy(text) {
    var area = document.createElement('textarea');
    area.value = text;
    area.setAttribute('readonly', '');
    area.style.position = 'fixed';
    area.style.top = '-1000px';
    area.style.opacity = '0';
    document.body.appendChild(area);
    area.select();
    var ok = false;
    try {
      ok = document.execCommand('copy');
    } catch (e) {
      ok = false;
    }
    document.body.removeChild(area);
    return ok;
  }

  function markCopied(button) {
    var original = button.getAttribute('data-label') || button.textContent;
    button.setAttribute('data-label', original);
    button.textContent = 'Copied';
    button.classList.add('is-copied');
    window.setTimeout(function () {
      button.textContent = original;
      button.classList.remove('is-copied');
    }, 1600);
  }

  document.addEventListener('click', function (event) {
    var button = event.target.closest ? event.target.closest('[data-copy]') : null;
    if (!button) return;
    var text = button.getAttribute('data-copy') || '';

    function done(ok) {
      if (ok) {
        markCopied(button);
        showToast('Copied to clipboard');
      } else {
        showToast('Could not copy. Select the text manually.');
      }
    }

    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(function () {
        done(true);
      }, function () {
        done(legacyCopy(text));
      });
    } else {
      done(legacyCopy(text));
    }
  });

  /* ---------- Deep-link helper: reveal a section when arriving via hash ---------- */
  window.addEventListener('hashchange', function () {
    var id = window.location.hash.slice(1);
    if (!id) return;
    var target = document.getElementById(id);
    if (target) target.classList.add('is-in');
  });
})();
