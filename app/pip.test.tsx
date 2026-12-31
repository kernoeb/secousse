// The small window over the other apps, on real lives. Run as live.test.tsx.
import { expect, open, test } from "nsh/test";

const isLogin = (t: string) => /^[A-Za-z0-9_]{3,25}$/.test(t);
const isCount = (t: string) => /^\d[\d.,]*[\s\u00a0]?(k|K|M|mil)?$/.test(t);

test("goes to the small window and back", async () => {
  const app = await open(".", { width: 1440, height: 900 });
  await app.waitUntil(() => app.texts().filter((t, i, all) => isLogin(t) && isCount(all[i + 2] ?? "")).length > 1, { timeout: 30000 });
  const texts = app.texts();
  const [first, second] = texts.filter((t, i) => isCount(texts[i + 2] ?? "") && isLogin(t)).map((n) => n.toLowerCase());
  const toPip = async (login: string) => {
    await app.waitFor(`id:video-${login}`);
    await app.wait(4000);
    await app.hover(`id:player-${login}`);
    await app.press("id:pip");
    await app.waitUntil(() => app.windowIds().includes("pip"), { timeout: 5000 });
  };

  // One player only: the tile gives its stream away.
  await app.press(`id:row-${first}`);
  await toPip(first);
  await app.waitFor("id:pip-away");
  expect(app.count(`id:video-${first}`)).toBe(1);
  await app.wait(4000);
  await app.hover("id:pip-drag");
  await app.waitFor("id:pip-back");
  await app.window("pip").screenshot("shots/pip.png");
  await app.screenshot("shots/pip-away.png");

  // Another channel in the main window leaves it alone.
  await app.press(`id:row-${second}`);
  await app.waitFor(`id:video-${second}`);
  expect(app.windowIds().includes("pip")).toBe(true);
  expect(app.count(`id:video-${first}`)).toBe(1);

  // Back: the main window plays it, in place of the one it showed.
  await app.hover("id:pip-drag");
  await app.press("id:pip-back");
  await app.waitUntil(() => !app.windowIds().includes("pip"), { timeout: 5000 });
  await app.waitFor(`id:video-${first}`);
  expect(app.shows("id:pip-away")).toBe(false);

  // A rewind goes on in the small window. Not every channel records one.
  await app.wait(3000);
  await app.hover(`id:player-${first}`);
  if (app.shows("id:timeline")) {
    await app.keyboard.press("left");
    await app.waitFor("id:back-to-live", { timeout: 10000 });
    await toPip(first);
    await app.hover("id:pip-drag");
    await app.waitFor("id:back-to-live");
    await app.press("id:pip-back");
    await app.waitFor(`id:video-${first}`);
    await app.hover(`id:player-${first}`);
    await app.waitFor("id:back-to-live");
    // It plays, and how far behind stays still. A narrow player leaves that
    // out: CI's screen is 1024 px wide.
    if (app.shows("id:chat-close")) await app.press("id:chat-close");
    await app.hover(`id:player-${first}`);
    const loading = () => app.texts().some((t) => ["Loading stream...", "Chargement du stream...", "Cargando directo..."].includes(t));
    await app.waitUntil(() => !loading(), { timeout: 15000 });
    await app.wait(3000);
    const behind = new Set<string>();
    for (let i = 0; i < 25; i++) {
      for (const t of app.texts().filter((t) => /^-\d+:\d\d:\d\d$/.test(t))) behind.add(t);
      await app.wait(200);
    }
    console.log("rewind kept", [...behind]);
    expect(behind.size).toBe(1);
  }

  // Closed: nothing plays until a click on its tile.
  await toPip(first);
  await app.hover("id:pip-drag");
  await app.press("id:pip-close");
  await app.waitUntil(() => !app.windowIds().includes("pip"), { timeout: 5000 });
  expect(app.count(`id:video-${first}`)).toBe(0);
  await app.press("id:pip-away");
  await app.waitFor(`id:video-${first}`);
}, 90000);

test("keeps the sound settings and the other streams", async () => {
  const app = await open(".", { width: 1440, height: 900 });
  await app.waitUntil(() => app.texts().filter((t, i, all) => isLogin(t) && isCount(all[i + 2] ?? "")).length > 2, { timeout: 30000 });
  const texts = app.texts();
  const [a, b, d] = texts.filter((t, i) => isCount(texts[i + 2] ?? "") && isLogin(t)).map((n) => n.toLowerCase());
  const muted = () => app.texts().some((t) => ["Muted", "Son coupé", "Silenciado"].includes(t));
  const toPip = async (login: string) => {
    await app.waitFor(`id:video-${login}`);
    await app.wait(2000);
    await app.hover(`id:player-${login}`);
    await app.press("id:pip");
    await app.waitUntil(() => app.windowIds().includes("pip"), { timeout: 5000 });
  };

  // Muted in the small window: still muted once back.
  await app.press(`id:row-${a}`);
  await toPip(a);
  await app.hover("id:pip-drag");
  await app.hover("id:mute");
  expect(muted()).toBe(false);
  await app.press("id:mute");
  await app.waitUntil(muted, { timeout: 3000 });
  await app.press("id:pip-back");
  await app.waitFor(`id:video-${a}`);
  await app.hover(`id:player-${a}`);
  await app.hover("id:mute");
  expect(muted()).toBe(true);
  await app.press("id:mute");

  // Closed while another channel shows: it plays at once the next time.
  await toPip(a);
  await app.press(`id:row-${b}`);
  await app.waitFor(`id:video-${b}`);
  await app.hover("id:pip-drag");
  await app.press("id:pip-close");
  await app.waitUntil(() => !app.windowIds().includes("pip"), { timeout: 5000 });
  await app.press(`id:row-${a}`);
  await app.waitFor(`id:video-${a}`);

  // Back over a grid of two: a third tile, not the only one.
  await toPip(a);
  await app.press(`id:row-${b}`);
  await app.press(`id:add-${d}`);
  await app.waitFor(`id:video-${d}`);
  await app.hover("id:pip-drag");
  await app.press("id:pip-back");
  await app.waitFor(`id:video-${a}`);
  for (const ch of [b, d]) expect(app.count(`id:video-${ch}`)).toBe(1);
}, 90000);

test("one stream takes the place of another in the small window", async () => {
  const app = await open(".", { width: 1440, height: 900 });
  await app.waitUntil(() => app.texts().filter((t, i, all) => isLogin(t) && isCount(all[i + 2] ?? "")).length > 1, { timeout: 30000 });
  const texts = app.texts();
  const [a, b] = texts.filter((t, i) => isCount(texts[i + 2] ?? "") && isLogin(t)).map((n) => n.toLowerCase());
  await app.press(`id:row-${a}`);
  await app.press(`id:add-${b}`);
  for (const ch of [a, b]) await app.waitFor(`id:video-${ch}`);
  await app.wait(4000);
  await app.hover(`id:player-${a}`);
  // The first tile, rewound: it goes back to its tile from the same place.
  const rewinds = app.shows("id:timeline");
  if (rewinds) {
    await app.press(`id:video-layer-${a}`);
    await app.keyboard.press("left");
    await app.waitFor("id:back-to-live", { timeout: 10000 });
  }
  await app.press("id:pip");
  await app.waitUntil(() => app.windowIds().includes("pip"), { timeout: 5000 });
  await app.wait(2000);
  await app.hover(`id:player-${b}`);
  await app.press("id:pip");
  await app.waitUntil(() => app.count(`id:player-${a}`) === 1 && app.count(`id:player-${b}`) === 1, { timeout: 5000 });
  await app.waitFor("id:pip-away");
  await app.wait(2000);
  if (rewinds) {
    await app.hover(`id:player-${a}`);
    await app.waitFor("id:back-to-live");
  }
  await app.screenshot("shots/pip-replaced.png");

  // Closed there, a stream waits for a click, whatever goes to the small window next.
  await app.hover("id:pip-drag");
  await app.press("id:pip-close");
  await app.waitUntil(() => !app.windowIds().includes("pip"), { timeout: 5000 });
  await app.hover(`id:player-${a}`);
  await app.press("id:pip");
  await app.waitUntil(() => app.windowIds().includes("pip"), { timeout: 5000 });
  await app.wait(1000);
  expect(app.count(`id:video-${b}`)).toBe(0);
}, 60000);

test("keeps the quality picked for each stream", async () => {
  const app = await open(".", { width: 1440, height: 900 });
  await app.waitUntil(() => app.texts().filter((t, i, all) => isLogin(t) && isCount(all[i + 2] ?? "")).length > 1, { timeout: 30000 });
  const texts = app.texts();
  const [a, b] = texts.filter((t, i) => isCount(texts[i + 2] ?? "") && isLogin(t)).map((n) => n.toLowerCase());
  // The controls name the quality picked.
  const plays = async (login: string, name: string) => {
    await app.hover(`id:player-${login}`);
    await app.waitFor(`id:player-${login} >> id:quality`);
    expect(app.count(`id:player-${login} >> text:${name}`)).toBe(1);
  };
  // Some channels name it `480p`, others `480p30`.
  const pick = async (login: string, height: string) => {
    await app.hover(`id:player-${login}`);
    await app.press(`id:player-${login} >> id:quality`);
    await app.waitFor("id:quality-menu");
    const name = app.texts().find((t) => t.startsWith(height)) ?? height;
    await app.press(`id:quality-menu >> ${name}`);
    await plays(login, name);
    return name;
  };
  await app.press(`id:row-${a}`);
  await app.press(`id:add-${b}`);
  for (const ch of [a, b]) await app.waitFor(`id:video-${ch}`);
  await app.wait(5000);
  // The last pick is the one saved.
  const kept = await pick(a, "480p");
  await pick(b, "360p");

  await app.hover(`id:player-${a}`);
  await app.press(`id:player-${a} >> id:pip`);
  await app.waitUntil(() => app.windowIds().includes("pip"), { timeout: 5000 });
  await app.wait(1000);
  await plays(a, kept);
  const picked = await pick(b, "160p");
  await app.hover("id:pip-drag");
  await app.press("id:pip-back");
  await app.waitUntil(() => !app.windowIds().includes("pip"), { timeout: 5000 });
  await app.waitFor(`id:video-${a}`);
  await app.wait(1000);
  await plays(a, kept);
  await plays(b, picked);
  // CI takes 15 s a pick.
}, 180000);
