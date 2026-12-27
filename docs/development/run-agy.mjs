// Local, sequential Antigravity handoff. Only task IDs are taken from Markdown.
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { statSync, readdirSync } from "node:fs";
import { mkdirSync, readFileSync, existsSync, appendFileSync, openSync, closeSync, unlinkSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const root = fileURLToPath(new URL("../../", import.meta.url));
const dir = join(root, "target", "agy");
const lock = join(dir, "runner.pid");
const stop = join(dir, "STOP");
const batches = [
  "U01 P01 P02 P03", "P04 P05", "P06 P07", "A01 A02", "A03 A04 A05",
  "L01 L02 L03", "L04 L05", "L06 L07", "L08 L09 L10", "F01 F02 F03", "F04 F05 F06",
  "D01 D02 D03", "D04 D05", "D06 D07 D08", "S01 S02", "S03 S04 S05", "R01 R02", "R03 R04",
];
function pending() {
  const text = readFileSync(join(root, "docs/development/TASKS.md"), "utf8");
  const ids = [...text.matchAll(/^- \[([ xX])\] ([A-Z]\d\d) /gm)];
  if (ids.map(m => m[2]).join(" ") !== batches.join(" ")) throw Error("Check TASKS.md against runner batches");
  const open = new Set(ids.filter(m => m[1] === " ").map(m => m[2]));
  return batches.map(b => b.split(" ").filter(id => open.has(id)).join(" ")).filter(Boolean);
}
function log(msg) {
  const line = new Date().toISOString() + " " + msg;
  console.log(line);
  appendFileSync(join(dir, "run.log"), line + "\n");
}
async function runBatch(tasks, prompt, file) {
  const fd = openSync(join(dir, file), "a");
  let timer;
  try {
    const child = spawn("agy.exe", ["--mode", "auto", "--print", prompt], {
      cwd: root, windowsHide: true, shell: false, stdio: ["ignore", fd, fd],
    });
    const finished = once(child, "close");
    const started = Date.now();
    timer = setInterval(() => {
      const elapsed = Math.round((Date.now() - started) / 60000);
      log("running " + tasks + " agy PID " + child.pid + " elapsed " + elapsed + " min");
    }, 120000);
    const [code, signal] = await finished;
    if (signal) throw Error("CLI terminated by " + signal);
    return code;
  } finally {
    clearInterval(timer);
    closeSync(fd);
  }
}
const args = process.argv.slice(2);
function quotaReset(file) {
  if (!file) return 0;
  const path = join(dir, file);
  const output = readFileSync(path, "utf8");
  if (!output.includes("RESOURCE_EXHAUSTED")) return 0;
  const match = output.match(/Resets in (?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s)?/i);
  if (!match) return 0;
  const seconds = Number(match[1] || 0) * 3600 + Number(match[2] || 0) * 60 + Number(match[3] || 0);
  return seconds > 0 ? statSync(path).mtimeMs + (seconds + 90) * 1000 : 0;
}
async function waitUntil(reset) {
  if (reset <= Date.now()) return;
  log("quota wait until " + new Date(reset).toISOString() + " / local " + new Date(reset).toLocaleString("zh-CN"));
  while (!existsSync(stop) && Date.now() < reset) {
    await sleep(Math.min(30000, reset - Date.now()));
  }
}
if (!args.length || args[0] === "--plan") {
  console.log(pending().join("\n"));
  process.exit(0);
}
if (args.length !== 1 || args[0] !== "--run") throw Error("Use --plan or --run");
mkdirSync(dir, {recursive: true});
writeFileSync(lock, String(process.pid), {flag: "wx"});
try {
  const queue = pending();
  const lastBatchLog = readdirSync(dir).filter(f => /^[A-Z]\d\d(?:-[A-Z]\d\d)*-\d+\.log$/.test(f))
    .sort((a,b) => statSync(join(dir,b)).mtimeMs - statSync(join(dir,a)).mtimeMs)[0];
  if (queue.length) await waitUntil(quotaReset(lastBatchLog));
  for (const batch of queue) {
    for (let attempt = 0; attempt < 2; attempt++) {
      if (existsSync(stop)) break;
      const tasks = pending().find(b => b.split(" ").some(id => batch.split(" ").includes(id)));
      if (!tasks) break;
      const prompt = [
        "在当前 Sonora 本地仓库继续开发。先读 AGENTS.md 和 docs/development 下的 README、TASKS、PROGRESS 末尾及相关规范。",
        "本轮仅执行以下任务 " + tasks + "。先检查工作区和上次中断留下的部分修改，修复编译问题，完成代码和回归测试。不要只输出方案。",
        "逐项实做，按 VERIFY.md 验证，更新 TASKS.md 和 PROGRESS.md。未实测的部分写明，不虚报完成。外部条件受阻就记录并做本组其他任务。结束时确保能编译。",
        "本地工作区内开发。保留已有改动，不提交推送或发布，不访问真实用户数据、凭据，不修改系统、个人工具链或本脚本，不执行其他代理。不关闭用户应用。PowerShell 使用 npm.cmd。最后中文简报。",
      ].join(" ");
      const file = tasks.replaceAll(" ", "-") + "-" + Date.now() + ".log";
      log("start " + tasks + " -> " + file);
      const code = await runBatch(tasks, prompt, file);
      log("exit " + code + " " + tasks);
      if (code === 0) break;
      const reset = quotaReset(file);
      if (!attempt && reset > Date.now()) {
        await waitUntil(reset);
        continue;
      }
      const output = readFileSync(join(dir, file), "utf8");
      if (attempt || !/network|connection|ECONNRESET|EOF|timed? ?out/i.test(output)) {
        throw Error("CLI stopped. Check " + file);
      }
      log("transient connection failure, retry once in 60s");
      await sleep(60000);
    }
    if (existsSync(stop)) break;
    const checks = [
      ["npm.cmd", "--prefix apps/desktop/ui run build"],
      ["cargo", "test --workspace --locked"],
    ];
    for (const [command, params] of checks) {
      appendFileSync(join(dir, "verify.log"), "\n" + new Date().toISOString() + " " + batch + " " + command + " " + params + "\n");
      const fd = openSync(join(dir, "verify.log"), "a");
      const result = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command",
        command + " " + params + "; exit $LASTEXITCODE"], {
        cwd: root, windowsHide: true, stdio: ["ignore", fd, fd],
      });
      closeSync(fd);
      log("check " + batch + " " + command + " exit " + result.status);
      if (result.status !== 0) throw Error("Validation failed, see verify.log");
    }
  }
  log((existsSync(stop) ? "paused" : "finished pass") + ", remaining " + pending().join(" "));
} catch (e) {
  log("stopped: " + e.message);
  process.exitCode = 1;
} finally {
  unlinkSync(lock);
}
