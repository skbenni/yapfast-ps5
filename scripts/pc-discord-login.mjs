import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const daemonPath = process.env.YAPVOICE_DAEMON ?? path.join(root, "target", "debug", "yapvoice-daemon.exe");
const daemonPort = Number(process.env.YAPVOICE_TEST_PORT ?? 17779);
const dataDir = await mkdtemp(path.join(os.tmpdir(), "yapvoice-live-login-"));
const daemonEnv = { ...process.env, YAPVOICE_DIR: dataDir, YAPVOICE_PORT: String(daemonPort) };
delete daemonEnv.YAPFAST_DISCORD_TEST_SERVER;
const daemon = spawn(daemonPath, [], { cwd: root, env: daemonEnv, stdio: "ignore", windowsHide: true });
let socket;
let buffer = "";
const lines = [];
const waiters = [];
let seq = 1;

function receive(data) {
  buffer += data.toString();
  for (;;) {
    const end = buffer.indexOf("\n");
    if (end < 0) break;
    const line = buffer.slice(0, end).replace(/\r$/, "");
    buffer = buffer.slice(end + 1);
    const index = waiters.findIndex(({ predicate }) => predicate(line));
    if (index < 0) lines.push(line);
    else {
      const waiter = waiters.splice(index, 1)[0];
      clearTimeout(waiter.timer);
      waiter.resolve(line);
    }
  }
}

function waitForLine(predicate, label, timeoutMs = 120000) {
  const index = lines.findIndex(predicate);
  if (index >= 0) return Promise.resolve(lines.splice(index, 1)[0]);
  return new Promise((resolve, reject) => {
    const waiter = {
      predicate,
      resolve,
      timer: setTimeout(() => {
        const index = waiters.indexOf(waiter);
        if (index >= 0) waiters.splice(index, 1);
        reject(new Error(`Timed out waiting for ${label}`));
      }, timeoutMs),
    };
    waiters.push(waiter);
  });
}

function unescape(value) {
  return decodeURIComponent(value.replace(/%(?![0-9A-Fa-f]{2})/g, "%25"));
}

function fields(line) {
  return line.split(" ");
}

function statusValue(line) {
  const values = fields(line);
  return values[0] === "S" && values[1] === "0" && values[2] === "auth_status"
    ? unescape(values[3] ?? "")
    : null;
}

function isQrLine(line) {
  const values = fields(line);
  return values[0] === "S" && values[1] === "0" && values[2] === "auth_qr" && Number(values[3]) > 0;
}

function openBrowser(url) {
  const result = spawnSync("powershell.exe", [
    "-NoProfile",
    "-Command",
    `Start-Process -FilePath '${url.replaceAll("'", "''")}'`,
  ], { stdio: "ignore", windowsHide: true });
  if (result.status !== 0) throw new Error("Could not open the local browser");
}

function makeQrHtml(width, bits) {
  const quiet = 4;
  const cells = [];
  for (let index = 0; index < width * width; index++) {
    if (bits[index] === "1") {
      cells.push(`<rect x="${index % width + quiet}" y="${Math.floor(index / width) + quiet}" width="1" height="1"/>`);
    }
  }
  const side = width + quiet * 2;
  return `<!doctype html><meta charset="utf-8"><title>Discord QR login</title><style>body{margin:0;background:#17181d;color:#eee;font:20px system-ui;display:grid;place-items:center;height:100vh}main{text-align:center}svg{width:min(72vh,72vw);height:auto;background:white;padding:20px;border-radius:12px}p{color:#aaa}</style><main><svg viewBox="0 0 ${side} ${side}" shape-rendering="crispEdges"><rect width="${side}" height="${side}" fill="white"/><g fill="#111">${cells.join("")}</g></svg><p>Scan with Discord mobile</p></main>`;
}

async function captchaUrl() {
  const log = await readFile(path.join(dataDir, "yapvoice.log"), "utf8");
  const urls = [...log.matchAll(/auth: captcha page at (\S+)/g)];
  if (!urls.length) throw new Error("Captcha status arrived before its local page was logged");
  return urls.at(-1)[1];
}

async function connectDaemon() {
  const deadline = Date.now() + 20000;
  while (Date.now() < deadline) {
    const connection = net.createConnection({ host: "127.0.0.1", port: daemonPort });
    connection.setEncoding("utf8");
    connection.on("data", receive);
    try {
      await once(connection, "connect");
      return connection;
    } catch {
      connection.destroy();
      await new Promise((resolve) => setTimeout(resolve, 250));
    }
  }
  throw new Error("Daemon did not start listening");
}

try {
  socket = await connectDaemon();
  const ipcToken = (await readFile(path.join(dataDir, "token"), "utf8")).trim();
  socket.write(`C ${seq++} hello 1 ${ipcToken} pc-live-test\n`);
  await waitForLine((line) => line.startsWith("S 1 ok "), "daemon hello");
  socket.write(`C ${seq++} auth_start\n`);
  await waitForLine((line) => line.startsWith("S 2 ok"), "QR-login acknowledgement");

  const qr = await waitForLine((line) => {
    return isQrLine(line);
  }, "Discord QR code");
  const qrFields = fields(qr);
  const qrFile = path.join(dataDir, "discord-login.html");
  await writeFile(qrFile, makeQrHtml(Number(qrFields[3]), unescape(qrFields[4] ?? "")));
  console.log("A Discord QR code opened in the PC browser. Scan it with the Discord mobile app.");
  openBrowser(qrFile);
  await waitForLine((line) => statusValue(line) === "SCAN WITH DISCORD MOBILE", "QR ready status");

  let captchaCount = 0;
  for (;;) {
    const line = await waitForLine((value) => statusValue(value) !== null || value.includes(" auth_error "), "Discord login result", 600000);
    const status = statusValue(line);
    if (status === "SCAN WITH DISCORD MOBILE") {
      const newQr = await waitForLine(isQrLine, "replacement Discord QR code");
      const newQrFields = fields(newQr);
      await writeFile(qrFile, makeQrHtml(Number(newQrFields[3]), unescape(newQrFields[4] ?? "")));
      console.log("Discord issued a fresh QR after the captcha. Scan the replacement code.");
      openBrowser(qrFile);
    } else if (status === "SOLVE CAPTCHA ON PHONE") {
      await waitForLine(isQrLine, "captcha page QR code");
      const url = await captchaUrl();
      captchaCount++;
      console.log(`Opening captcha ${captchaCount} in the PC browser.`);
      openBrowser(url);
    } else if (status === "LINKED") {
      console.log(`Real Discord QR login succeeded on the PC after ${captchaCount} captcha(s).`);
      break;
    } else if (line.includes(" auth_error ")) {
      console.error(`Real Discord login failed: ${unescape(fields(line).slice(3).join(" "))}`);
      process.exitCode = 1;
      break;
    }
  }
} finally {
  socket?.destroy();
  daemon.kill();
  try {
    const log = await readFile(path.join(dataDir, "yapvoice.log"), "utf8");
    const trace = log
      .split(/\r?\n/)
      .filter((line) => /auth: (login POST returned|Discord asked for hCaptcha|captcha solution received|link failed|link completed)/.test(line));
    if (trace.length) console.log(`Discord login trace:\n${trace.join("\n")}`);
  } catch {}
  await rm(dataDir, { recursive: true, force: true });
}
