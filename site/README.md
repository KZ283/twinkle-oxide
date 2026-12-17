# Twinkle Oxide website

A static showcase page for Twinkle Oxide, the unofficial Rust and Tauri 2 port of
[Twinkle Tray](https://github.com/xanderfrangos/twinkle-tray) by Xander Frangos (MIT).

## Open the site locally

Serve the folder over HTTP. Do not open `index.html` from `file://`, because the browser blocks the ES modules there.

```
python -m http.server 8417 --bind 127.0.0.1 --directory site
```

Then open http://localhost:8417 in a browser. The site works offline: it loads nothing from other hosts.

## When the app changes, update `site/index.html`

All text and figures of the page are in `site/index.html`. Update the section that holds the fact:

| Fact in the app repository | Section in `index.html` |
|---|---|
| Version, exe size, what the app is (README intro) | `<head>` description, hero (`#top`), `#size` |
| Settings pages | `#settings` |
| Overlay, time adjustments, idle dimming, profiles | `#features` |
| Brightness methods (DDC/CI, WMI, SDR level, USB HID) | `#displays` |
| Command line, pipe, tray scroll, UDP server | `#control` |
| `bench/README.md` and the README "Performance" section | `#speed` (figures and the table), `#size` |
| README "Security" section | `#security` |
| Differences from the original | `#faq` |

Use only facts from `README.md`, `bench/README.md` and `docs/` on `main`.

## Files

- `index.html`: the page.
- `css/tokens.css`: the fonts and the colour and type tokens. `css/site.css`: the page CSS.
- `js/boot.js`: marks in the head that scripts run. `js/hero.js`: the hero sliders. It loads the 3D monitor when the browser is idle and WebGL works. Else it keeps the CSS still.
- `js/monitor3d.src.js`: the source of the 3D monitor. `js/monitor3d.js`: the bundle that the page loads (see below).
- `vendor/three-0.171.0/`: three.js 0.171.0, unchanged, with its MIT license. The bundle is built from it.
- `fonts/`: Funnel Display, Funnel Sans and DM Mono (Latin subsets from Fontsource 5.3.1), with their SIL Open Font License files.
- `assets/`: the design kit (layout, motion, diagrams, moments, scene and icons).
- `share.jpg`: the share image for the `og:image` tag.
- `_headers`: the security headers for the host (see below).

## Build the 3D bundle

Do this step only after a change to `js/monitor3d.src.js`. The bundle keeps only the parts of three.js that the monitor uses.

```
npx esbuild@0.24.2 site/js/monitor3d.src.js --bundle --minify --format=esm --target=es2020 --legal-comments=eof --outfile=site/js/monitor3d.js
```

## Version tags

GitHub Pages lets browsers keep files for 10 minutes. The 3D script loads late, so a hard reload does not always fetch it again.
When you change `js/hero.js`, `js/monitor3d.js` or `css/site.css`, raise the `?v=` number on their URLs:
in `index.html` (`css/site.css?v=`, `js/hero.js?v=`) and in `js/hero.js` (`./monitor3d.js?v=`).

## Security

- The page has a strict Content Security Policy in a `<meta http-equiv>` tag: `default-src 'none'`, and scripts, styles, fonts and images from the site only. There is no inline script, no inline `style` attribute and no inline event handler.
- All libraries and fonts are in this folder with a pinned version and their license. Nothing loads from a CDN, and there are no analytics, trackers or cookies. The page does not use `localStorage`.
- Links to other sites have `rel="noopener noreferrer"`. The referrer policy is `strict-origin-when-cross-origin`.
- Scripts build text with `textContent`. The kit sets `innerHTML` only with fixed icon markup and with SVG files from this site.
- `_headers` gives the same CSP plus `frame-ancestors 'none'`, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy`, `Cross-Origin-Opener-Policy` and a `Permissions-Policy` that turns off the camera, microphone, geolocation, USB, HID, serial and payment. Netlify and Cloudflare Pages read this file. On another host, set the same headers in its configuration. A `<meta>` tag cannot set `frame-ancestors`, so only the header stops other sites from framing the page.
- When you change the CSP, change it in both `index.html` and `_headers`.
