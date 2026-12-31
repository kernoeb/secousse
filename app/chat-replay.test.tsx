// While a stream is rewound, its chat shows the VOD's messages as the video
// reaches them, and nothing can be sent. Run headless with SECOUSSE_DATA_DIR
// set to a scratch folder (see README.md): it needs a live channel with a VOD.
import { expect, open, test } from "nsh/test";

const isLogin = (t: string) => /^[A-Za-z0-9_]{3,25}$/.test(t);
const isCount = (t: string) => /^\d[\d.,]*[\s\u00a0]?(k|K|M|mil)?$/.test(t);
const isTime = (t: string) => /^\d\d:\d\d/.test(t);
const isReplay = (t: string) => /^(CHAT REPLAY|REDIFFUSION DU CHAT|REPETICIÓN DEL CHAT)$/.test(t);

test("the chat follows a rewound stream", async () => {
  const app = await open(".", { width: 1440, height: 900, platform: "macos" });
  const channels = () => {
    const texts = app.texts();
    return texts.filter((t, i) => isLogin(t) && isCount(texts[i + 2] ?? "")).map((n) => n.toLowerCase()).filter((n) => app.count(`id:row-${n}`) > 0);
  };
  await app.waitUntil(() => channels().length > 1, { timeout: 20000 });
  let ch = "";
  for (const n of channels().slice(0, 6)) {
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
  const lines = () => app.texts().filter(isTime);
  const rewind = () => app.nativeProps(`id:video-${ch}`)?.props.rewind as { at: number } | null;
  expect(app.texts().some(isReplay)).toBe(false);

  await app.hover(`id:player-${ch}`);
  await app.dragAndHold("id:timeline", { x: -200, y: 0 }, { hold: 100 });
  await app.drop();
  await app.waitUntil(() => rewind() != null, { timeout: 15000 });
  const at = rewind()?.at ?? 0;
  await app.waitUntil(() => app.texts().some(isReplay), { timeout: 5000 });
  await app.waitUntil(() => lines().length > 0, { timeout: 15000 });

  // Paused: the live chat goes on, this one does not.
  await app.wait(2000);
  const paused = lines().join("|");
  await app.wait(3000);
  expect(lines().join("|")).toBe(paused);
  await app.screenshot("shots/chat-replay.png").catch(() => {});

  // A position sent before the last seek changes nothing.
  await app.nativeEvent(`id:video-${ch}`, "vod", { position: at + 25, seq: 999, edge: at + 100000, started: true });
  await app.wait(500);
  expect(lines().join("|")).toBe(paused);

  // The video goes on: so does the chat.
  for (let s = 1; s <= 25; s++) {
    await app.nativeEvent(`id:video-${ch}`, "vod", { position: at + s, edge: at + 100000, started: true });
    await app.wait(100);
  }
  await app.waitUntil(() => lines().join("|") !== paused, { timeout: 5000 });

  await app.hover(`id:player-${ch}`);
  await app.press("id:back-to-live");
  await app.waitUntil(() => !app.texts().some(isReplay), { timeout: 5000 });
  expect(lines().join("|")).not.toBe(paused);
  expect(app.shows("id:chat-scroll-bottom")).toBe(false);
}, 90000);
