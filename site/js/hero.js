// The hero: the flyout's sliders drive the monitor's backlight (3D when WebGL works, else the CSS still).
const stage = document.getElementById('stage');
const frame = stage && stage.querySelector('.mon-stage');
const glHost = stage && stage.querySelector('[data-gl]');
const form = stage && stage.querySelector('.flyout');
const reduced = matchMedia('(prefers-reduced-motion: reduce)').matches;

if (stage && frame && glHost && form) {
  const bIn = form.querySelector('#fly-b'), sIn = form.querySelector('#fly-s');
  const bOut = form.querySelector('#fly-b-v'), sOut = form.querySelector('#fly-s-v');
  let gl = null;
  let level = { b: +bIn.value / 100, s: +sIn.value / 100 };

  form.addEventListener('submit', e => e.preventDefault());

  const paint = (lv) => {
    stage.style.setProperty('--b', lv.b.toFixed(3));
    stage.style.setProperty('--sdr', lv.s.toFixed(3));
    if (gl) gl.set(lv);
  };
  const read = () => {
    bIn.style.setProperty('--v', bIn.value + '%'); sIn.style.setProperty('--v', sIn.value + '%');
    bOut.value = bIn.value; sOut.value = sIn.value;
    level = { b: +bIn.value / 100, s: +sIn.value / 100 };
    paint(level);
  };
  bIn.addEventListener('input', () => { entering = false; read(); });
  sIn.addEventListener('input', () => { entering = false; read(); });
  read();

  // the entrance: the monitor wakes from dark to the slider's level once, then holds
  let entering = !reduced;
  const wake = () => {
    if (!entering) return;
    const t0 = performance.now(), dur = 1700, from = 0.04;
    const step = (now) => {
      if (!entering) return;
      const k = Math.min(1, (now - t0) / dur), e = 1 - Math.pow(1 - k, 3);
      paint({ b: from + (level.b - from) * e, s: level.s });
      if (k < 1) requestAnimationFrame(step); else entering = false;
    };
    requestAnimationFrame(step);
  };

  const canGL = (() => {
    try { const c = document.createElement('canvas'); return !!(c.getContext('webgl2') || c.getContext('webgl')); } catch { return false; }
  })();

  const load = () => import('./monitor3d.js?v=3').then(m => {
    gl = m.mount(glHost, entering ? { b: 0.04, s: level.s } : level);
    frame.classList.add('is-gl');
    const still = frame.querySelector('.mon-css');
    if (still) setTimeout(() => { still.hidden = true; }, 650);
    wake();
  }).catch(() => { wake(); });

  if (canGL) {
    const idle = window.requestIdleCallback || ((f) => setTimeout(f, 200));
    idle(load, { timeout: 800 });
  } else {
    wake();
  }
}
