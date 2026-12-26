// Plays real lives through the system's player: play, rewind, switch channel.
// Run with `--target`, SECOUSSE_MUTE=1, SECOUSSE_KEEP_CONTROLS=1 (a slow
// machine takes longer between two steps than they stay), RUST_LOG=warn,secousse_nsh=debug and
// SECOUSSE_DATA_DIR set to a scratch folder (see README.md): the player's
// numbers are the `stats` lines of its log.
import { open, test } from "nsh/test";

const isLogin = (t: string) => /^[A-Za-z0-9_]{3,25}$/.test(t);
const isCount = (t: string) => /^\d[\d.,]*[\s\u00a0]?(k|K|M|mil)?$/.test(t);

test("plays, rewinds and switches channel", async () => {
  const app = await open(".", { width: 1440, height: 900 });
  await app.waitUntil(() => app.texts().some((t, i, all) => isLogin(t) && isCount(all[i + 2] ?? "")), { timeout: 30000 });
  const texts = app.texts();
  const names = texts.filter((t, i) => isCount(texts[i + 2] ?? "") && isLogin(t)).map((n) => n.toLowerCase());
  const [first, second] = names;
  await app.press(`id:row-${first}`);
  await app.waitFor(`id:video-${first}`);
  await app.wait(20000);
  // The controls and their menu, over the picture.
  await app.hover(`id:player-${first}`);
  await app.waitFor("id:quality");
  await app.press("id:quality");
  await app.wait(500);
  await app.screenshot("shots/live.png");
  await app.press("id:quality");
  await app.keyboard.press("left");
  await app.wait(10000);
  await app.screenshot("shots/live-rewound.png");
  await app.press(`id:row-${second}`);
  await app.waitFor(`id:video-${second}`);
  await app.wait(10000);
  await app.screenshot("shots/live-switched.png");
}, 120000);
