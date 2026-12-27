// Escape leaves the main window's fullscreen only when pressed there, not
// from a pop-out. Headless (with --target the window would really go
// fullscreen), with SECOUSSE_DATA_DIR set to a scratch folder (see README.md).
import { expect, open, test } from "nsh/test";

const isLogin = (t: string) => /^[A-Za-z0-9_]{3,25}$/.test(t);
const isCount = (t: string) => /^\d[\d.,]*[\s\u00a0]?(k|K|M|mil)?$/.test(t);

test("Escape in a pop-out keeps the main window fullscreen", async () => {
  const app = await open(".", { width: 1440, height: 900, platform: "macos" });
  await app.waitUntil(() => app.texts().some((t, i, all) => isLogin(t) && isCount(all[i + 2] ?? "")), { timeout: 20000 });
  const texts = app.texts();
  const [main, other] = texts.filter((t, i) => isCount(texts[i + 2] ?? "") && isLogin(t)).map((n) => n.toLowerCase());

  await app.press(`id:row-${main}`);
  await app.waitFor(`id:video-${main}`);
  await app.press(`id:pop-${other}`);
  await app.waitUntil(() => app.windowIds().includes(`popout-${other}`), { timeout: 10000 });

  await app.hover(`id:player-${main}`);
  await app.press("id:fullscreen");
  await app.wait(300);
  expect(app.shows("id:home")).toBe(false);

  // A press in the pop-out gives it the keyboard.
  await app.press("id:popout-chat");
  await app.keyboard.press("escape");
  await app.wait(300);
  expect(app.shows("id:home")).toBe(false);

  await app.hover(`id:player-${main}`);
  await app.press(`id:player-${main} >> id:mute`);
  await app.keyboard.press("escape");
  await app.waitFor("id:home", { timeout: 3000 });
}, 60000);
