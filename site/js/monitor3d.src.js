// The hero's 3D monitor, built from three.js geometry and two small shaders (no downloaded models).
// It renders on demand only: once at mount, then when the level changes or the stage resizes.
// So the page uses no CPU while nothing changes, like the app it shows.
import {
  WebGLRenderer, Scene, PerspectiveCamera, Color, Fog, Shape, ExtrudeGeometry, Mesh, MeshStandardMaterial,
  PlaneGeometry, CylinderGeometry, MeshBasicMaterial, BoxGeometry, ShaderMaterial, AdditiveBlending, HemisphereLight, PointLight,
  Group, Vector3, Box3, SRGBColorSpace, BufferGeometry, Float32BufferAttribute, Points, DoubleSide,
} from '../vendor/three-0.171.0/three.module.min.js';

const BG = 0x0f1f10;

function roundedRect(w, h, r) {
  const s = new Shape(), x = -w / 2, y = -h / 2;
  s.moveTo(x + r, y); s.lineTo(x + w - r, y); s.quadraticCurveTo(x + w, y, x + w, y + r);
  s.lineTo(x + w, y + h - r); s.quadraticCurveTo(x + w, y + h, x + w - r, y + h);
  s.lineTo(x + r, y + h); s.quadraticCurveTo(x, y + h, x, y + h - r);
  s.lineTo(x, y + r); s.quadraticCurveTo(x, y, x + r, y);
  return s;
}

// the screen: a wallpaper of oxide crystals (Voronoi facets), the backlight (uB) and the SDR level (uS)
const screenFrag = /* glsl */`
  uniform float uB; uniform float uS; varying vec2 vUv;
  vec2 hash2(vec2 p) { p = vec2(dot(p, vec2(127.1, 311.7)), dot(p, vec2(269.5, 183.3))); return fract(sin(p) * 43758.5453); }
  void main() {
    vec2 uv = vUv; vec2 p = uv * vec2(11.0, 4.7);
    vec2 ip = floor(p), fp = fract(p);
    float d1 = 8.0, d2 = 8.0; vec2 cell = vec2(0.0);
    for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) {
      vec2 g = vec2(float(x), float(y)); vec2 o = hash2(ip + g);
      vec2 r = g + o - fp; float d = dot(r, r);
      if (d < d1) { d2 = d1; d1 = d; cell = ip + g; } else if (d < d2) { d2 = d; }
    }
    float edge = smoothstep(0.0, 0.08, sqrt(d2) - sqrt(d1));
    float tone = hash2(cell).x;
    vec3 deep = vec3(0.03, 0.09, 0.05), mid = vec3(0.16, 0.42, 0.20), lime = vec3(0.78, 0.95, 0.62), rust = vec3(0.86, 0.46, 0.20);
    vec3 col = mix(deep, mid, tone);
    col = mix(col, lime, smoothstep(0.78, 1.0, tone) * 0.9);
    col = mix(col, rust, smoothstep(0.93, 1.0, hash2(cell + 3.1).y) * 0.8);
    float facet = 0.55 + 0.45 * dot(normalize(vec2(fp.x - 0.5, fp.y - 0.5) + 0.001), normalize(vec2(-0.6, 0.8)));
    col *= mix(0.75, 1.15, facet);
    col = mix(col * 1.6, col, edge);                                     // lit crystal edges
    col *= 0.55 + 0.75 * (1.0 - length((uv - vec2(0.35, 0.55)) * vec2(1.0, 1.6)));
    col *= mix(0.35, 1.25, uS);                                          // the SDR white level
    float bar = step(uv.y, 0.055);                                       // the taskbar
    col = mix(col, vec3(0.05, 0.08, 0.05) + lime * 0.04 * step(abs(uv.x - 0.88), 0.008), bar);
    col = pow(col, vec3(0.9)) * 1.35;
    gl_FragColor = vec4(col * (0.05 + uB * 1.1), 1.0);
  }`;
const vert = /* glsl */`varying vec2 vUv; void main() { vUv = uv; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }`;

// a soft additive glow (the bias light behind the monitor, the pool on the desk, the rays)
const glowFrag = /* glsl */`
  uniform float uI; uniform vec3 uC; uniform float uRay; varying vec2 vUv;
  void main() {
    float a;
    if (uRay > 0.5) { a = (1.0 - vUv.y) * smoothstep(0.5, 0.0, abs(vUv.x - 0.5)); a = a * a; }
    else { vec2 q = (vUv - 0.5) * 2.0; a = max(0.0, 1.0 - dot(q, q)); a = a * a * a; }
    gl_FragColor = vec4(uC * a * uI, 1.0);
  }`;
function glow(w, h, color, ray = 0) {
  const m = new ShaderMaterial({
    uniforms: { uI: { value: 0 }, uC: { value: new Color(color) }, uRay: { value: ray } },
    vertexShader: vert, fragmentShader: glowFrag, transparent: true, depthWrite: false, blending: AdditiveBlending, side: DoubleSide,
  });
  return new Mesh(new PlaneGeometry(w, h), m);
}

export function mount(host, initial = { b: 0.72, s: 0.8 }) {
  const renderer = new WebGLRenderer({ antialias: true, alpha: false, powerPreference: 'low-power' });
  renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 1.5));
  renderer.outputColorSpace = SRGBColorSpace;
  renderer.setClearColor(BG, 1);   // opaque, the page's own ground: additive glows need a ground under them
  host.append(renderer.domElement);

  const scene = new Scene();
  scene.fog = new Fog(BG, 9, 17);
  const camera = new PerspectiveCamera(26, 2, 0.1, 60);

  // the monitor: 34 inch, 21:9, a thin front bezel and a deeper back shell
  const W = 3.4, H = W * 9 / 21, mon = new Group();
  const shell = new MeshStandardMaterial({ color: 0x101510, roughness: 0.42, metalness: 0.55 });
  const front = new Mesh(new ExtrudeGeometry(roundedRect(W + 0.08, H + 0.08, 0.05), { depth: 0.05, bevelEnabled: true, bevelSize: 0.012, bevelThickness: 0.012, bevelSegments: 3, curveSegments: 6 }), shell);
  front.position.z = -0.05;
  const back = new Mesh(new ExtrudeGeometry(roundedRect(W - 0.5, H - 0.25, 0.18), { depth: 0.16, bevelEnabled: true, bevelSize: 0.05, bevelThickness: 0.05, bevelSegments: 4, curveSegments: 8 }), shell);
  back.position.z = -0.28;
  const screenMat = new ShaderMaterial({ uniforms: { uB: { value: initial.b }, uS: { value: initial.s } }, vertexShader: vert, fragmentShader: screenFrag });
  const screen = new Mesh(new PlaneGeometry(W - 0.04, H - 0.04), screenMat);
  screen.position.z = 0.013;
  mon.add(front, back, screen);
  mon.position.y = 1.32;

  const metal = new MeshStandardMaterial({ color: 0x1b221b, roughness: 0.3, metalness: 0.8 });
  const neck = new Mesh(new BoxGeometry(0.2, 1.05, 0.07), metal);
  neck.position.set(0, 0.55, -0.36); neck.rotation.x = -0.08;
  const foot = new Mesh(new CylinderGeometry(0.62, 0.66, 0.045, 64), metal);
  foot.scale.z = 0.5; foot.position.set(0, 0.0225, -0.3);

  // the desk: the page's own green, lit by the screen; the fog takes its far edge into the page
  const desk = new Mesh(new PlaneGeometry(40, 20), new MeshBasicMaterial({ color: BG }));
  desk.rotation.x = -Math.PI / 2;

  const halo = glow(9, 5.2, 0xd8ffb8); halo.position.set(0, 1.4, -0.6);
  const pool = glow(5.6, 3.2, 0xe6ffd2); pool.rotation.x = -Math.PI / 2; pool.position.set(0, 0.004, 1.1);

  // light rays fanning out from behind the monitor
  const rays = new Group();
  const angles = [-1.25, -0.82, -0.42, 0.0, 0.38, 0.8, 1.2, 2.1, -2.1];
  angles.forEach((a, i) => {
    const len = 3.2 + (i % 3) * 0.9, r = glow(0.42 + (i % 2) * 0.25, len, 0xcff7a8, 1);
    r.geometry.translate(0, len / 2, 0); r.rotation.z = a; r.position.set(0, 1.35, -0.55 - i * 0.004);
    r.userData.k = 0.55 + (i % 3) * 0.2; rays.add(r);
  });

  // a few motes in the light, still
  const n = 140, pos = new Float32Array(n * 3);
  let seed = 7; const rnd = () => ((seed = (seed * 16807) % 2147483647) / 2147483647);
  for (let i = 0; i < n; i++) { pos[i * 3] = (rnd() - 0.5) * 5; pos[i * 3 + 1] = 0.2 + rnd() * 2.6; pos[i * 3 + 2] = 0.2 + rnd() * 2.4; }
  const pg = new BufferGeometry(); pg.setAttribute('position', new Float32BufferAttribute(pos, 3));
  const motes = new Points(pg, new ShaderMaterial({
    uniforms: { uI: { value: 0 } }, transparent: true, depthWrite: false, blending: AdditiveBlending,
    vertexShader: `uniform float uI; varying float vA; void main(){ vec4 mv = modelViewMatrix * vec4(position,1.0); gl_PointSize = 3.0 * (6.0 / -mv.z); vA = uI; gl_Position = projectionMatrix * mv; }`,
    fragmentShader: `varying float vA; void main(){ vec2 q = gl_PointCoord - 0.5; float a = smoothstep(0.5, 0.0, length(q)); gl_FragColor = vec4(vec3(0.85,1.0,0.75) * a * vA, 1.0); }`,
  }));

  const hemi = new HemisphereLight(0x9fbf9f, 0x0b140b, 0.35);
  const lamp = new PointLight(0xeaffd8, 0, 9, 1.6); lamp.position.set(0, 1.25, 0.9);
  const rim = new PointLight(0xd8ffb8, 0, 6, 2); rim.position.set(0, 1.5, -1.0);

  scene.add(rays, halo, mon, neck, foot, desk, pool, motes, hemi, lamp, rim);

  let b = initial.b, s = initial.s, raf = 0, dead = false;
  const target = new Vector3();
  function layout() {
    const w = host.clientWidth || 1, h = host.clientHeight || 1, asp = w / h;
    renderer.setSize(w, h, false);
    camera.aspect = asp;
    // wide stage: the monitor left of the flyout; narrow stage: the monitor centred, a little further away
    const wide = asp > 1.3;
    camera.fov = wide ? 24 : 34;
    camera.updateProjectionMatrix();
    if (wide) {
      // Start from the view that puts the monitor left of the flyout, then turn it left in small
      // steps until the whole monitor is inside the view with a margin (measured, not estimated).
      let tx = 1.25;
      for (;;) {
        place(tx + 0.95, 1.8, 8.4, tx, 1.0);
        const r = screenBox();
        if ((r.min > -0.84 && r.max < 0.84) || tx <= 0.05) break;
        tx = Math.max(0.05, tx - 0.05);
      }
    } else {
      // Centred; move back in small steps if the monitor would touch the sides of the view.
      let z = 9.6;
      for (;;) {
        place(0.9, 1.8, z, 0.05, 0.15);
        const r = screenBox();
        if ((r.min > -0.9 && r.max < 0.9) || z >= 30) break;
        z += 0.4;
      }
    }
  }
  function place(cx, cy, cz, tx, ty) {
    camera.position.set(cx, cy, cz);
    target.set(tx, ty, 0);
    camera.lookAt(target);
    camera.updateMatrixWorld();
  }
  // The left and right edges of the monitor and its foot on screen, from -1 (left edge of the view) to 1.
  const box = new Box3(), corner = new Vector3();
  function screenBox() {
    box.setFromObject(mon).union(new Box3().setFromObject(foot));
    let min = Infinity, max = -Infinity;
    for (let i = 0; i < 8; i++) {
      corner.set(i & 1 ? box.max.x : box.min.x, i & 2 ? box.max.y : box.min.y, i & 4 ? box.max.z : box.min.z).project(camera);
      min = Math.min(min, corner.x); max = Math.max(max, corner.x);
    }
    return { min, max };
  }
  function draw() {
    raf = 0; if (dead) return;
    screenMat.uniforms.uB.value = b; screenMat.uniforms.uS.value = s;
    const g = b * b;
    halo.material.uniforms.uI.value = 0.85 * g;
    pool.material.uniforms.uI.value = 0.6 * g;
    rays.children.forEach(r => { r.material.uniforms.uI.value = 0.11 * g * r.userData.k; });
    motes.material.uniforms.uI.value = 0.5 * g;
    lamp.intensity = 6 * b; rim.intensity = 4 * g;
    renderer.render(scene, camera);
  }
  const request = () => { if (!raf) raf = requestAnimationFrame(draw); };
  const ro = new ResizeObserver(() => { layout(); request(); });
  ro.observe(host);
  layout(); draw();

  return {
    set(next) { if (next.b != null) b = next.b; if (next.s != null) s = next.s; request(); },
    destroy() {
      dead = true; ro.disconnect(); cancelAnimationFrame(raf);
      scene.traverse(o => { o.geometry && o.geometry.dispose(); o.material && o.material.dispose(); });
      renderer.dispose(); renderer.domElement.remove();
    },
  };
}
