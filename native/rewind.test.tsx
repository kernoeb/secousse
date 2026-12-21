// A pop-out has the rewind controls, and its arrows seek its own player
// only. Run headless with SECOUSSE_DATA_DIR set to a scratch folder (see
// README.md), on live channels that keep their VODs.
import { expect, open, test } from "nsh/test";

const isLogin = (t: string) => /^[A-Za-z0-9_]{3,25}$/.test(t);
const isCount = (t: string) => /^\d[\d.,]*[\s\u00a0]?(k|K|M|mil)?$/.test(t);

test("rewind in a pop-out", async () => {
  const app = await open(".", { width: 1440, height: 900, platform: "macos" });
  await app.waitUntil(() => app.texts().some((t, i, all) => isLogin(t) && isCount(all[i + 2] ?? "")), { timeout: 20000 });
  const texts = app.texts();
  const names = texts.filter((t, i) => isCount(texts[i + 2] ?? "") && isLogin(t)).map((n) => n.toLowerCase());
  const [main, other] = names;

  await app.press(`id:row-${main}`);
  await app.waitFor(`id:video-${main}`);
  await app.press(`id:pop-${other}`);
  await app.waitUntil(() => app.windowIds().includes(`popout-${other}`), { timeout: 10000 });
  await app.waitFor(`id:video-${other}`);
  await app.nativeEvent(`id:video-${other}`, "playing", { playing: true });

  // The rewind buttons show in the pop-out's control bar once its info has a VOD.
  await app.hover(`id:player-${other}`);
  await app.waitUntil(() => app.count("id:rewind-30") >= 1, { timeout: 15000 });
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
