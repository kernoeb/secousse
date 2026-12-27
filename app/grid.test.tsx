// Grid tiles are keyed by channel: adding or removing one keeps the other
// players as they are. Run headless with SECOUSSE_DATA_DIR set to a scratch
// folder (see README.md); the test plays the player's events itself.
import { expect, open, test } from "nsh/test";

// Names that are their login, so the test can build ids from them.
const isLogin = (t: string) => /^[A-Za-z0-9_]{3,25}$/.test(t);
const isCount = (t: string) => /^\d[\d.,]*[\s\u00a0]?(k|K|M|mil)?$/.test(t);
const levels = { levels: [{ name: "1080p60", height: 1080 }, { name: "720p60", height: 720 }, { name: "480p", height: 480 }] };

test("a tile keeps its player when another comes or goes", async () => {
  const app = await open(".", { width: 1440, height: 900, platform: "macos" });
  await app.waitUntil(() => app.texts().some((t, i, all) => isLogin(t) && isCount(all[i + 2] ?? "")), { timeout: 20000 });
  const texts = app.texts();
  const [a, b] = texts.filter((t, i) => isCount(texts[i + 2] ?? "") && isLogin(t)).map((n) => n.toLowerCase());

  await app.press(`id:row-${a}`);
  await app.waitFor(`id:video-${a}`);
  await app.nativeEvent(`id:video-${a}`, "levels", levels);
  await app.nativeEvent(`id:video-${a}`, "playing", { playing: true });
  await app.hover(`id:player-${a}`);
  await app.press("id:quality");
  await app.press("720p60");
  expect(app.nativeProps(`id:video-${a}`)?.props).toMatchObject({ quality: "720p60" });

  // A second tile: a rebuilt first player would load again and forget 720p60.
  await app.keyboard.down("shift");
  await app.press(`id:row-${b}`);
  await app.keyboard.up("shift");
  await app.waitFor(`id:video-${b}`);
  expect(app.nativeProps(`id:video-${a}`)?.props).toMatchObject({ quality: "720p60", muted: true });
  expect(app.count("text:Loading stream...")).toBe(1);
  await app.nativeEvent(`id:video-${b}`, "levels", levels);
  await app.nativeEvent(`id:video-${b}`, "playing", { playing: true });
  await app.hover(`id:player-${b}`);
  await app.press(`id:player-${b} >> id:quality`);
  await app.press("480p");
  expect(app.nativeProps(`id:video-${b}`)?.props).toMatchObject({ quality: "480p", muted: false });

  // Removing the first tile moves the second to index 0, with its player.
  await app.hover(`id:tile-${a}`);
  await app.press(`id:remove-${a}`);
  await app.waitUntil(() => !app.shows(`id:video-${a}`), { timeout: 5000 });
  expect(app.nativeProps(`id:video-${b}`)?.props).toMatchObject({ quality: "480p", muted: false });
  expect(app.count("text:Loading stream...")).toBe(0);

  // A stall after the first frame shows only the spinner, not the dim overlay.
  await app.nativeEvent(`id:video-${b}`, "playing", { playing: false });
  expect(app.count("text:Loading stream...")).toBe(0);
}, 60000);
