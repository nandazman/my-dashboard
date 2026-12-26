// Draws the soft flat cat as the PNG strips of a sprite pack: node export.js [folder, default app/sprites/calico]
const fs = require('fs'), path = require('path'), zlib = require('zlib');
const { chromium } = require('C:/Program Files/nodejs/node_modules/@playwright/cli/node_modules/playwright');
const out = path.resolve(process.argv[2] || path.join(__dirname, '../../../app/sprites/calico'));

// The cat is 96 px in the middle of the frame. The margin holds what sticks out: the hop, the outline, the shadow.
const SIZE = 96, MARGIN = 16, SCALE = 2, FRAME = SIZE + 2 * MARGIN;
const steps = (from, to, ms) => Array.from({ length: Math.round((to - from) / ms) }, (_, i) => ({ at: from + i * ms, ms }));
const hold = (at, ms) => ({ at, ms });
// Each state is one loop, so some times of cat.css are made to fit it. "once" plays before the loop.
const STATES = {
  idle: { loop: 5200, frames: [hold(0, 3220), ...steps(3220, 5200, 66)] },
  sleeping: { loop: 3600, frames: steps(0, 3600, 120) },
  working: { loop: 4000, css: '.c-lids, .c-tail { animation-duration: 4s !important; }', frames: [...steps(0, 2160, 80), hold(2160, 320), ...steps(2480, 4000, 80)] },
  asking: { loop: 3600, css: '.c-lids { animation-duration: 3.6s !important; }', frames: [hold(0, 1800), ...steps(1800, 3600, 66)] },
  finished: { loop: 1400, once: steps(0, 1050, 50), frames: steps(1050, 2450, 70) },
  dragged: { loop: 900, css: '.c-tail { animation-duration: 0.9s !important; }', frames: steps(0, 900, 60) },
  walking: { loop: 1440, frames: steps(0, 1440, 60) },
};

// The same picture, packed tighter than the browser does it: about half the size.
function squeeze(png) {
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type, 'latin1'), data]), all = Buffer.alloc(body.length + 8);
    all.writeUInt32BE(data.length); body.copy(all, 4); all.writeUInt32BE(zlib.crc32(body), body.length + 4);
    return all;
  };
  const packed = [];
  for (let at = 8, size; at < png.length; at += 12 + size) { size = png.readUInt32BE(at); if (png.toString('latin1', at + 4, at + 8) === 'IDAT') packed.push(png.subarray(at + 8, at + 8 + size)); }
  return Buffer.concat([png.subarray(0, 33), chunk('IDAT', zlib.deflateSync(zlib.inflateSync(Buffer.concat(packed)), { level: 9, memLevel: 9 })), chunk('IEND', Buffer.alloc(0))]);
}

(async () => {
  const browser = await chromium.launch({ channel: 'msedge' }), page = await browser.newPage({ deviceScaleFactor: SCALE });
  const pack = { name: 'Calico', frame: FRAME * SCALE, margin: MARGIN * SCALE, ms: {}, loop: {} };
  fs.mkdirSync(out, { recursive: true });
  for (const [state, { loop, css = '', once = [], frames }] of Object.entries(STATES)) {
    const all = [...once, ...frames];
    await page.setViewportSize({ width: FRAME * all.length, height: FRAME });
    await page.setContent(`<style>${fs.readFileSync(path.join(__dirname, 'cat.css'), 'utf8')}${css}
      body { margin: 0; display: flex; } div { flex: none; box-sizing: border-box; width: ${FRAME}px; height: ${FRAME}px; padding: ${MARGIN}px; overflow: hidden; }
      span { display: block; filter: drop-shadow(${state === 'dragged' ? '0 6px 8px #0006' : '0 3px 7px #0005'}); }</style>`);
    await page.addScriptTag({ path: path.join(__dirname, 'cat.js') });
    await page.evaluate(({ state, all, loop, first }) => {
      document.body.innerHTML = all.map(() => `<div><span>${catArt('flat', state)}</span></div>`).join('');
      [...document.body.children].forEach((box, i) => {
        // Some loops later, so that every delay is over. A motion that plays once starts at 0.
        for (const a of box.getAnimations({ subtree: true })) {
          a.pause();
          a.currentTime = all[i].at + (first || a.effect.getTiming().iterations !== Infinity ? 0 : loop * 10);
        }
      });
    }, { state, all, loop, first: once.length > 0 });
    const shot = await page.screenshot({ omitBackground: true });
    // The faint end of the shadow would still catch clicks. All alphas move a little, so that no edge shows.
    const png = squeeze(Buffer.from(await page.evaluate(async (data) => {
      const image = await createImageBitmap(await (await fetch(data)).blob()), canvas = new OffscreenCanvas(image.width, image.height), c = canvas.getContext('2d');
      c.drawImage(image, 0, 0);
      const pixels = c.getImageData(0, 0, image.width, image.height);
      for (let i = 3; i < pixels.data.length; i += 4) pixels.data[i] = Math.max(0, Math.round((pixels.data[i] - 10) * 255 / 245));
      c.putImageData(pixels, 0, 0);
      const bytes = new Uint8Array(await (await canvas.convertToBlob()).arrayBuffer());
      return Array.from(bytes);
    }, `data:image/png;base64,${shot.toString('base64')}`)));
    fs.writeFileSync(path.join(out, `${state}.png`), png);
    pack.ms[state] = all.map((f) => f.ms);
    if (once.length) pack.loop[state] = once.length;
    console.log(state, all.length, 'frames', Math.round(png.length / 1024), 'KB');
  }
  fs.writeFileSync(path.join(out, 'pack.json'), `${JSON.stringify(pack)}\n`);
  await browser.close();
})();
