// Production React build of the real queue + lyrics components. No remote resources.
import { build } from "vite";
import { chromium } from "playwright-core";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

process.chdir(fileURLToPath(new URL("..", import.meta.url)));
const input = resolve("scripts/fixture.jsx");
const { output } = await build({
  logLevel: "error",
  build: { write: false, rollupOptions: { input, output: { inlineDynamicImports: true } } },
});
const browser = await chromium.launch({ channel: "msedge" });
try {
  const page = await browser.newPage({ viewport: {width: 1240, height: 820} });
  await page.route("**/*", route => route.abort());
  page.on("pageerror", console.error);
  await page.setContent('<!doctype html><div id="root"></div>');
  await page.addStyleTag({content: output.find(x => x.fileName.endsWith(".css")).source});
  await page.addScriptTag({type:"module",content:output.find(x => x.type === "chunk").code});
  for (const stage of [false, true]) {
    if (stage) await page.evaluate(() => window.showStage());
    const selector = stage ? "text=Line 20" : "aside [draggable=true]";
    await page.locator(selector).first().waitFor({state: "attached", timeout: 5000});
    const data = await page.evaluate(async (stage) => {
      const scroll = document.querySelector("aside .overflow-y-auto");
      const samples = [];
      let last = 0, rows = 0;
      for (let i = 0; i <= 240; i++) {
        const time = await new Promise(requestAnimationFrame);
        if (last) samples.push(time - last);
        last = time;
        if (!stage) {
          scroll.scrollTop = (scroll.scrollHeight-scroll.clientHeight)*i/240;
          rows = Math.max(rows, document.querySelectorAll("aside [draggable=true]").length);
        }
      }
      samples.sort((a,b) => a-b);
      return { stage, rows, median: samples[119], p95: samples[227],
        fps: 240000 / samples.reduce((a,b) => a+b), over25ms: samples.filter(x=>x>25).length };
    },stage);
    console.log(JSON.stringify(data));
  }
} finally { await browser.close(); }
