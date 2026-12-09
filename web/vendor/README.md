# Bundled third-party code

## QR decoder

jsQR 1.4.0, unchanged from `jsqr@1.4.0` on npm.
Upstream: https://github.com/cozmo/jsQR
License: Apache-2.0; see jsQR-LICENSE.txt.
SHA-256 of jsQR-1.4.0.js: `bc40c8a15196236b2314db0856f72ca0b49980cd5413b8c852a7349f5fee0859`.

Loaded only when the operator selects Scan QR code. Camera frames are decoded
locally and are never uploaded. No external CDN or QR service is used.

## Terminal emulator

xterm.js 6.0.0 (`@xterm/xterm@6.0.0` on npm: `lib/xterm.js` as `xterm-6.0.0.js`, `css/xterm.css`
as `xterm-6.0.0.css`) and its fit addon 0.11.0 (`@xterm/addon-fit@0.11.0`, `lib/addon-fit.js` as
`addon-fit-0.11.0.js`), unchanged except that the trailing `sourceMappingURL` line is removed.
Upstream: https://github.com/xtermjs/xterm.js
License: MIT; see xterm-LICENSE.txt.
SHA-256: xterm-6.0.0.js `98d0973151aff2991d335b1adbbdac2e14da26341abe329d677d4c0034402bdf`,
addon-fit-0.11.0.js `4df3789fa7bff5d545ba38462a8cd2f7460ba971021bce3f81c2870f937a201e`,
xterm-6.0.0.css `854a7c0fb70e8b1a083c16797ab827299fb18744f5ad34f227b48337e33293c6`.

Loaded only when the operator opens a node's Terminal tab and selects Open terminal.
