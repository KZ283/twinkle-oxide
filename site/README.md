# Twinkle Oxide website

A static showcase page for Twinkle Oxide, the unofficial Rust and Tauri 2 port of
[Twinkle Tray](https://github.com/xanderfrangos/twinkle-tray) by Xander Frangos (MIT).

## Open the site locally

Serve the folder over HTTP. Do not open `index.html` from `file://`, because the browser blocks the ES modules there.

```
python -m http.server 8417 --bind 127.0.0.1 --directory site
```

Then open http://localhost:8417 in a browser.

## Files

- `index.html`: the page. It has a strict Content Security Policy and makes no requests to other hosts, except Google Fonts.
- `css/site.css`: the page CSS.
- `js/hero.js`: the hero sliders. It loads the 3D monitor when the browser is idle and WebGL works. Else it keeps the CSS still.
- `js/monitor3d.src.js`: the source of the 3D monitor (three.js geometry and two small shaders).
- `js/monitor3d.js`: the bundle that the page loads. It is built from `monitor3d.src.js` (see below).
- `vendor/three-0.171.0/`: three.js 0.171.0, unchanged, with its MIT license.
- `assets/`: the design kit (layout, motion, diagrams, moments, scene and icons).
- `share.jpg`: the share image for the `og:image` tag.

## Build the 3D bundle

Do this step only after a change to `js/monitor3d.src.js`. The bundle keeps only the parts of three.js that the monitor uses.

```
npx esbuild@0.24.2 site/js/monitor3d.src.js --bundle --minify --format=esm --target=es2020 --legal-comments=eof --outfile=site/js/monitor3d.js
```

## Facts on the page

All figures come from the repository's `README.md`, `bench/README.md` and `docs/PHASE2-PLAN.md`.
