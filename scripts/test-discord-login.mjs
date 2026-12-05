import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const upstream = process.env.YAPFAST_UPSTREAM_ROOT;
const daemonPath = process.env.YAPVOICE_DAEMON ?? path.join(root, "target", "debug", "yapvoice-daemon.exe");
const fakePort = Number(process.env.YAPFAST_FAKE_PORT ?? 18400);
const daemonPort = Number(process.env.YAPVOICE_TEST_PORT ?? 17778);
const fakeBase = `http://127.0.0.1:${fakePort}`;
const dataDir = await mkdtemp(path.join(os.tmpdir(), "yapvoice-login-test-"));
const children = [];
let socket;
let buffer = "";
const lines = [];
const waiters = [];
let sequence = 1;

function start(command, args, cwd, env = process.env) {
  const child = spawn(command, args, { cwd, env, stdio: "ignore", windowsHide: true });
  children.push(child);
  return child;
}

function receive(data) {
  buffer += data.toString();
  for (;;) {
    const end = buffer.indexOf("\n");
    if (end < 0) break;
    const line = buffer.slice(0, end).replace(/\r$/, "");
    buffer = buffer.slice(end + 1);
    const index = waiters.findIndex(({ predicate }) => predicate(line));
    if (index < 0) {
      lines.push(line);
    } else {
      const waiter = waiters.splice(index, 1)[0];
      clearTimeout(waiter.timer);
      waiter.resolve(line);
    }
  }
}

function waitForLine(predicate, label, timeoutMs = 15000) {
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

function event(verb, value) {
  return waitForLine((line) => {
    const fields = line.split(" ");
    return fields[0] === "S" && fields[1] === "0" && fields[2] === verb &&
      (value === undefined || decodeURIComponent(fields[3] ?? "") === value);
  }, `${verb}${value === undefined ? "" : ` ${value}`}`);
}

async function command(verb, args = []) {
  const id = sequence++;
  socket.write(`C ${id} ${verb}${args.length ? ` ${args.join(" ")}` : ""}\n`);
  await waitForLine((line) => line.startsWith(`S ${id} ok `) || line === `S ${id} ok`, `${verb} acknowledgement`);
}

async function post(pathname) {
  const response = await fetch(`${fakeBase}${pathname}`, { method: "POST" });
  if (!response.ok) throw new Error(`Fake Discord ${pathname}: HTTP ${response.status}`);
}

async function captchaPageUrl() {
  const log = await readFile(path.join(dataDir, "yapvoice.log"), "utf8");
  const urls = [...log.matchAll(/auth: captcha page at (\S+)/g)];
  assert.ok(urls.length, "daemon logged no captcha page");
  return urls.at(-1)[1];
}

async function waitForServer(url) {
  const deadline = Date.now() + 20000;
  while (Date.now() < deadline) {
    try {
      await fetch(url);
      return;
    } catch {
      await new Promise((resolve) => setTimeout(resolve, 250));
    }
  }
  throw new Error(`Server did not start: ${url}`);
}

async function connectDaemon() {
  const deadline = Date.now() + 20000;
  while (Date.now() < deadline) {
    try {
      const connection = net.createConnection({ host: "127.0.0.1", port: daemonPort });
      connection.setEncoding("utf8");
      connection.on("data", receive);
      await once(connection, "connect");
      return connection;
    } catch {
      await new Promise((resolve) => setTimeout(resolve, 250));
    }
  }
  throw new Error("Daemon did not start listening");
}

try {
  assert.ok(upstream, "Set YAPFAST_UPSTREAM_ROOT to the checked-out yapfast source directory");
  assert.ok(await readFile(daemonPath).catch(() => null), `Daemon not found: ${daemonPath}`);
  start("bun", ["run", "testing/fake_discord.ts", "--port", String(fakePort)], upstream);
  await waitForServer(fakeBase);
  start(daemonPath, [], root, {
    ...process.env,
    YAPVOICE_DIR: dataDir,
    YAPVOICE_PORT: String(daemonPort),
    YAPFAST_DISCORD_TEST_SERVER: fakeBase,
  });
  socket = await connectDaemon();
  const ipcToken = (await readFile(path.join(dataDir, "token"), "utf8")).trim();
  socket.write(`C ${sequence++} hello 1 ${ipcToken} pc-login-test\n`);
  await waitForLine((line) => line.startsWith("S 1 ok "), "daemon hello");

  await command("auth_token_page");
  const tokenPageEvent = await waitForLine((line) => {
    const value = line.split(" ");
    return value[0] === "S" && value[1] === "0" && value[2] === "auth_url";
  }, "token-page URL");
  const tokenUrl = decodeURIComponent(tokenPageEvent.split(" ")[3]);
  assert.match(tokenUrl, /\/login\/token\//);
  const tokenForm = await fetch(tokenUrl).then((response) => response.text());
  assert.match(tokenForm, /type="password"/);
  assert.match(tokenForm, /name="token"/);
  const formResponse = await fetch(tokenUrl, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ token: "yapfast-test-token" }),
  });
  assert.equal(formResponse.status, 200);
  const formConfirmation = await formResponse.text();
  assert.match(formConfirmation, /Token received/);
  assert.doesNotMatch(formConfirmation, /yapfast-test-token/);
  await event("auth_status", "LINKED");

  const oldSocket = socket;
  const closed = once(oldSocket, "close");
  oldSocket.destroy();
  await closed;
  socket = await connectDaemon();
  const helloSequence = sequence++;
  socket.write(`C ${helloSequence} hello 1 ${ipcToken} pc-login-test\n`);
  await waitForLine((line) => line.startsWith(`S ${helloSequence} ok `), "restored daemon hello");
  await event("auth_status", "LINKED");

  await command("auth_token_page");
  await event("auth_status", "OPEN TOKEN PAGE IN BROWSER");
  await command("auth_cancel");
  await event("auth_status", "CANCELLED");

  await command("auth_token", ["yapfast-test-token"]);
  await event("auth_status", "LINKED");
  await command("auth_token", ["invalid-test-token"]);
  await event("auth_error");

  await post("/_control/qr-captcha?twice");
  await command("auth_start");
  await event("auth_status", "SCAN WITH DISCORD MOBILE");
  await post("/_control/qr-scan");
  await post("/_control/qr-confirm");

  await event("auth_status", "SOLVE CAPTCHA ON PHONE");
  let page = await captchaPageUrl();
  let result = await fetch(page, { method: "POST", body: "solved" });
  assert.equal(result.status, 204);
  await event("auth_status", "SOLVE CAPTCHA ON PHONE");
  page = await captchaPageUrl();
  result = await fetch(page, { method: "POST", body: "second-solution" });
  assert.equal(result.status, 204);
  await event("auth_status", "LINKED");

  await post("/_control/qr-captcha?reject");
  await command("auth_start");
  await event("auth_status", "SCAN WITH DISCORD MOBILE");
  await post("/_control/qr-scan");
  await post("/_control/qr-confirm");
  await event("auth_status", "SOLVE CAPTCHA ON PHONE");
  page = await captchaPageUrl();
  result = await fetch(page, { method: "POST", body: "solved" });
  assert.equal(result.status, 204);
  await event("auth_status", "RESTARTING QR LOGIN");
  await event("auth_status", "SCAN WITH DISCORD MOBILE");
  await post("/_control/qr-scan");
  await post("/_control/qr-confirm");
  await event("auth_status", "LINKED");

  await command("auth_start");
  await event("auth_status", "SCAN WITH DISCORD MOBILE");
  await command("auth_cancel");
  await event("auth_status", "CANCELLED");

  const saved = (await readFile(path.join(dataDir, "discord-token"), "utf8")).trim();
  assert.equal(saved, "yapfast-test-token");
  console.log("PC test passed: token page, validation, cancellation, multi-captcha exchange and QR restart.");
} finally {
  socket?.destroy();
  for (const child of children) {
    child.kill();
  }
  await rm(dataDir, { recursive: true, force: true });
}
