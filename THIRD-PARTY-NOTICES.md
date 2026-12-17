# Third-party notices

Twinkle Oxide is MIT licensed (see [LICENSE](LICENSE)). It contains or uses the parts below. Each
part keeps its own license.

## In the app

| Part | Where | License |
|---|---|---|
| Twinkle Tray 1.17.2 by Xander Frangos: behavior, CSS, the sun tray icons (`mdl2`, `fluent`), translations | `ui/`, `src-tauri/assets/tray-icons/*/{mdl2,fluent}.ico` | MIT, full text in [LICENSE](LICENSE) |
| Twinkle Oxide's own sparkle icon, logo and intro video (made by `tools/icon` and `tools/intro`) | `src-tauri/icons/`, `src-tauri/assets/tray-icons/*/icon.ico`, `ui/img/` | MIT, this project |
| SunCalc by Vladimir Agafonkin | `ui/js/suncalc.js`, `src-tauri/src/schedule.rs` | BSD-2-Clause, full text in [LICENSE](LICENSE) |
| studio-display-control by Justin Ridgewell (ported to Rust) | `src-tauri/src/backend/studio.rs` | MIT, full text in [LICENSE](LICENSE) |
| Rust crates (Tauri, windows, wmi, serde and others) | `src-tauri/Cargo.lock` | MIT, Apache-2.0, Unicode-3.0, MPL-2.0, BSD-3-Clause, Zlib; full texts in [THIRD-PARTY-RUST.md](THIRD-PARTY-RUST.md) |

## On the website (`site/`)

| Part | Where | License |
|---|---|---|
| three.js 0.171.0 | `site/vendor/three-0.171.0/`, bundled in `site/js/monitor3d.js` | MIT, `site/vendor/three-0.171.0/LICENSE` |
| Funnel Display, Funnel Sans, DM Mono (Fontsource 5.3.1) | `site/fonts/` | SIL Open Font License 1.1, the `OFL-*.txt` files |
| Lucide icons | `site/assets/icons/ui-*.svg` | ISC, `site/assets/icons/LICENSE-lucide.txt` |
| Rust and Tauri logos (from gilbarbara/logos, CC0 drawing) | `site/assets/icons/rust.svg`, `tauri.svg` | The marks belong to the Rust Foundation and the Tauri Programme. They are used only to say what the app is built with. |

## Trademarks

"Twinkle Tray" is the name of the original project by Xander Frangos. Twinkle Oxide is an
unofficial port. It is not affiliated with or endorsed by the Twinkle Tray project. Windows,
WebView2 and Microsoft Edge are trademarks of Microsoft. Apple and Studio Display are trademarks of
Apple. Acer is a trademark of Acer. Rust is a trademark of the Rust Foundation. These names appear
only to describe what the app works with.
