// A pop-out's own chat, and the main chat's open button, on live channels.
// Run with SECOUSSE_DATA_DIR set to a scratch folder (see README.md), and
// `--target macos` for screenshots in shots/.
import { expect, open, test } from "nsh/test";

const isViewers = (t: string) => / (viewers|spectateurs|espectadores)$/.test(t);
const isTime = (t: string) => /^\d\d:\d\d/.test(t);
// Names that are their login, so the test can build ids from them.
const isLogin = (t: string) => /^[A-Za-z0-9_]{3,25}$/.test(t);
// A sidebar row's viewers: "4.8K", "4,8\u00a0k".
const isCount = (t: string) => /^\d[\d.,]*[\s\u00a0]?(k|K|M|mil)?$/.test(t);

test("pop-out chat and the chat open button", async () => {
  const app = await open(".", { width: 1440, height: 900, platform: "macos" });
  const shot = (name: string) => app.screenshot(`shots/${name}.png`).catch(() => {});
  await app.waitUntil(() => app.texts().some(isViewers), { timeout: 20000 });
  // Sidebar rows read name, game, viewers. Two channels named by their login.
  const texts = app.texts();
  const names = texts.filter((t, i) => isCount(texts[i + 2] ?? "") && isLogin(t));
  expect(names.length).toBeGreaterThan(1);
  const [main, other] = names.map((n) => n.toLowerCase());

  await app.press(`id:row-${main}`);
  await app.waitUntil(() => app.texts().filter(isTime).length > 3, { timeout: 30000 });

  // The open button shows while the pointer moves, and hides once it rests.
  await app.press("id:chat-close");
  await app.wait(3500);
  expect(app.shows("id:chat-open")).toBe(false);
  await shot("chat-closed-idle");
  await app.hover(`id:player-${main}`);
  await app.wait(300);
  expect(app.shows("id:chat-open")).toBe(true);
  await shot("chat-closed-moving");
  await app.press("id:chat-open");
  await app.waitFor("id:chat-list");

  // Fullscreen keeps the chat, as the Tauri app. Headless only: with
  // --target the window would really go fullscreen.
  const headless = await app.nativeEvent(`id:video-${main}`, "playing", { playing: true }).then(() => true, () => false);
  if (headless) {
    await app.hover(`id:player-${main}`);
    await app.press("id:fullscreen");
    await app.wait(300);
    expect(app.shows("id:home")).toBe(false);
    expect(app.shows("id:chat-list")).toBe(true);
    await app.hover(`id:player-${main}`);
    await app.press("id:fullscreen");
    await app.waitFor("id:home");
  }

  // Another channel in its own window: its chat shows once toggled on.
  await app.press(`id:pop-${other}`);
  await app.waitUntil(() => app.windowIds().includes(`popout-${other}`), { timeout: 10000 });
  await app.wait(1000);
  expect(app.count("id:chat-list")).toBe(1);
  await app.press("id:popout-chat");
  await app.waitUntil(() => app.count("id:chat-list") === 2, { timeout: 10000 });
  await app.wait(8000);
  await app.window(`popout-${other}`).screenshot("shots/popout-chat.png").catch(() => {});
  await shot("main-with-popout");
  // Toggled off, its chat goes.
  await app.press("id:popout-chat");
  await app.waitUntil(() => app.count("id:chat-list") === 1, { timeout: 5000 });
  await app.press("id:popout-chat");
  await app.waitUntil(() => app.count("id:chat-list") === 2, { timeout: 5000 });

  // Closing the window drops its chat (the log says "chat: left #<other>").
  await app.window(`popout-${other}`).pressClose();
  await app.waitUntil(() => !app.windowIds().includes(`popout-${other}`), { timeout: 5000 });
  await app.wait(2000);
  expect(app.count("id:chat-list")).toBe(1);

  // The main window's channel in a pop-out shares its connection: closing
  // the pop-out leaves the main chat as it was.
  await app.press(`id:pop-${main}`);
  await app.waitUntil(() => app.windowIds().includes(`popout-${main}`), { timeout: 10000 });
  await app.press("id:popout-chat");
  await app.waitUntil(() => app.count("id:chat-list") === 2, { timeout: 10000 });
  await app.window(`popout-${main}`).pressClose();
  await app.waitUntil(() => !app.windowIds().includes(`popout-${main}`), { timeout: 5000 });
  // The newest line changes: the row count stops growing once the list is full.
  const newest = () => app.texts().filter(isTime).at(-1);
  const before = newest();
  expect(before).toBeDefined();
  await app.waitUntil(() => newest() !== before, { timeout: 15000 });
}, 180000);
