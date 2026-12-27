// Isolated renderer benchmark. Serve only the built UI to a fresh context per sample.
import { chromium } from "playwright-core";
import { readFile } from "node:fs/promises";
import { extname, resolve, sep } from "node:path";

const roots = process.argv.slice(2).map((path) => resolve(path));
if (!roots.length) roots.push(resolve("dist"));
const browser = await chromium.launch({ channel: "msedge", headless: true });
const times = new Map();
const cases = [["main", "最近播放"], ["tray", "打开 Sonora"], ["perf", "CPU 占用"]];
const runs = Number(process.env.SAMPLES || 20);
try {
  for (let i = 0; i < runs; i++) {
    for (const dir of i % 2 ? [...roots].reverse() : roots) {
      for (const [role, label] of cases) {
        const page = await browser.newPage({ viewport: { width: 1240, height: 820 } });
        const scripts = new Map();
        await page.route("**/*", async (route) => {
          const url = new URL(route.request().url());
          const path = resolve(dir, "." + url.pathname);
          if (url.hostname !== "sonora.test" || !path.startsWith(dir + sep)) return route.abort();
          const body = await readFile(path).catch(() => null);
          if (!body) return route.fulfill({ status: 404 });
          const ext = extname(path);
          if (ext === ".js") scripts.set(path, body.length);
          const contentType = { ".css": "text/css", ".html": "text/html", ".js": "text/javascript" }[ext];
          return route.fulfill({ body, contentType });
        });
        await page.addInitScript((label) => {
          const observer = new MutationObserver(() => {
            if (!document.body?.textContent.includes(label)) return;
            observer.disconnect();
            requestAnimationFrame(() => { window.firstControl = performance.now(); });
          });
          observer.observe(document, { childList: true, subtree: true });
        }, label);
        await page.goto("https://sonora.test/index.html#" + role);
        await page.waitForFunction(() => window.firstControl, null, { timeout: 7000 });
        const key = dir + ":" + role;
        const series = times.get(key) || { ms: [], bytes: 0 };
        series.ms.push(await page.evaluate(() => window.firstControl));
        series.bytes = [...scripts.values()].reduce((sum, n) => sum + n, 0);
        times.set(key, series);
        await page.close();
      }
    }
  }
  for (const [key, { ms, bytes }] of times) {
    ms.sort((a, b) => a - b);
    const quantile = (p) => Number(ms[Math.ceil(runs * p) - 1].toFixed(1));
    console.log(JSON.stringify({ key, bytes, runs, median: quantile(0.5), p95: quantile(0.95), browser: browser.version() }));
  }
} finally {
  await browser.close();
}
