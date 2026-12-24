// A pop-out has the rewind controls, and its arrows seek its own player
// only. Run headless with SECOUSSE_DATA_DIR set to a scratch folder (see
// README.md), on live channels that keep their VODs. No SECOUSSE_SPAM: the app
// never settles under it, and the controls hide before the test reaches them.
import { expect, open, test } from "nsh/test";

const isLogin = (t: string) => /^[A-Za-z0-9_]{3,25}$/.test(t);
const isCount = (t: string) => /^\d[\d.,]*[\s\u00a0]?(k|K|M|mil)?$/.test(t);
// The sidebar's channels. A category such as "IRL" looks like a login, but has no row.
const channels = (app: Awaited<ReturnType<typeof open>>) => {
  const texts = app.texts();
  return texts.filter((t, i) => isLogin(t) && isCount(texts[i + 2] ?? "")).map((n) => n.toLowerCase()).filter((n) => app.count(`id:row-${n}`) > 0);
};

test("rewind in a pop-out", async () => {
  const app = await open(".", { width: 1440, height: 900, platform: "macos" });
  await app.waitUntil(() => channels(app).length > 1, { timeout: 20000 });
  const names = channels(app);
  const [main, ...others] = names;

  await app.press(`id:row-${main}`);
  await app.waitFor(`id:video-${main}`);

  // The rewind buttons show in the pop-out's control bar once its info has a
  // VOD. Some channels keep none: try the next one.
  let other = "";
  for (const ch of others.slice(0, 5)) {
    await app.press(`id:pop-${ch}`);
    await app.waitUntil(() => app.windowIds().includes(`popout-${ch}`), { timeout: 10000 });
    await app.waitFor(`id:video-${ch}`);
    await app.nativeEvent(`id:video-${ch}`, "playing", { playing: true });
    await app.wait(1500);
    await app.hover(`id:player-${ch}`);
    if (app.count(`id:player-${ch} >> id:rewind-30`) > 0) {
      other = ch;
      break;
    }
    await app.window(`popout-${ch}`).pressClose();
    await app.waitUntil(() => !app.windowIds().includes(`popout-${ch}`), { timeout: 5000 });
  }
  if (!other) throw new Error("no channel with a VOD");
  await app.press(`id:player-${other} >> id:rewind-30`);
  const rewind = (ch: string) => app.nativeProps(`id:video-${ch}`)?.props.rewind as { seq: number } | null;
  await app.waitUntil(() => rewind(other) != null, { timeout: 15000 });
  await app.waitFor("id:back-to-live");
  expect(rewind(main)).toBeNull();

  // The pop-out has the focus: its arrow seeks its own player, not the main one.
  const seq = rewind(other)?.seq ?? 0;
  await app.keyboard.press("left");
  await app.waitUntil(() => (rewind(other)?.seq ?? 0) > seq, { timeout: 5000 });
  expect(rewind(main)).toBeNull();
  await app.window(`popout-${other}`).screenshot("shots/popout-rewound.png").catch(() => {});

  await app.press("id:back-to-live");
  await app.waitUntil(() => rewind(other) == null, { timeout: 5000 });
}, 90000);

// The controls hide 2.5 s after the pointer rests: not under a held thumb.
test("a held timeline still seeks once released", async () => {
  const app = await open(".", { width: 1440, height: 900, platform: "macos" });
  await app.waitUntil(() => channels(app).length > 1, { timeout: 20000 });
  const names = channels(app);
  let ch = "";
  for (const n of names.slice(0, 6)) {
    await app.press(`id:row-${n}`);
    await app.waitFor(`id:video-${n}`);
    await app.nativeEvent(`id:video-${n}`, "playing", { playing: true });
    await app.hover(`id:player-${n}`);
    await app.wait(1500);
    if (app.count("id:timeline") > 0) {
      ch = n;
      break;
    }
  }
  if (!ch) throw new Error("no channel with a timeline");
  await app.hover(`id:player-${ch}`);
  await app.dragAndHold("id:timeline", { x: -1, y: 0 }, { hold: 4000 });
  await app.drop();
  await app.waitUntil(() => app.nativeProps(`id:video-${ch}`)?.props.rewind != null, { timeout: 15000 });
}, 90000);
