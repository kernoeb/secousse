// Four lives at once, then a pop-out with its chat, in real Windows windows.
// Run with `--target windows` and the variables of live.test.tsx.
import { expect, open, test } from "nsh/test";

const isLogin = (t: string) => /^[A-Za-z0-9_]{3,25}$/.test(t);
const isCount = (t: string) => /^\d[\d.,]*[\s\u00a0]?(k|K|M|mil)?$/.test(t);

test("four lives and a pop-out", async () => {
  const app = await open(".", { width: 1440, height: 900 });
  await app.waitUntil(() => app.texts().some((t, i, all) => isLogin(t) && isCount(all[i + 2] ?? "")), { timeout: 30000 });
  const texts = app.texts();
  const names = texts.filter((t, i) => isCount(texts[i + 2] ?? "") && isLogin(t)).map((n) => n.toLowerCase());
  const [first, ...others] = names.slice(0, 4);
  await app.press(`id:row-${first}`);
  await app.waitFor(`id:video-${first}`);
  for (const ch of others) {
    await app.keyboard.down("shift");
    await app.press(`id:row-${ch}`);
    await app.keyboard.up("shift");
    await app.waitFor(`id:video-${ch}`);
  }
  await app.wait(15000);
  await app.screenshot("shots/grid.png");

  // A click on a video makes its tile the active one: the others are muted.
  await app.press(`id:video-layer-${first}`);
  await app.wait(1000);
  await app.screenshot("shots/grid-focus.png");

  const popped = names[4];
  await app.press(`id:pop-${popped}`);
  await app.waitUntil(() => app.windowIds().includes(`popout-${popped}`), { timeout: 10000 });
  await app.wait(5000);
  await app.press("id:popout-chat");
  await app.wait(5000);
  await app.window(`popout-${popped}`).screenshot("shots/popout.png");
  await app.window(`popout-${popped}`).pressClose();
  await app.waitUntil(() => !app.windowIds().includes(`popout-${popped}`), { timeout: 10000 });
  expect(app.shows(`id:video-${first}`)).toBe(true);
}, 180000);
