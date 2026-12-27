// What the hand expects of the player's bar, the arrows and the sidebar, as in
// the Tauri app. Run headless with SECOUSSE_DATA_DIR set to a scratch folder
// whose prefs.json has one live channel that keeps its VODs in gridChannels
// (see README.md), and its name in CHANNEL below.
import { expect, open, test } from "nsh/test";

const CHANNEL = "jinnytty";
const app = () => open(".", { width: 1440, height: 900, platform: "macos", clock: {} });
type App = Awaited<ReturnType<typeof app>>;
const rows = (a: App) =>
  a.texts().filter((t) => /^[A-Za-z0-9_]{3,25}$/.test(t)).map((n) => n.toLowerCase()).filter((n) => a.count(`id:row-${n}`) > 0);
const playing = async () => {
  const a = await app();
  await a.waitFor(`id:video-${CHANNEL}`);
  await a.nativeEvent(`id:video-${CHANNEL}`, "playing", { playing: true });
  // The controls hide while the test waits for the channel's VOD: move again.
  for (let i = 0; i < 20 && a.count("id:rewind-10") === 0; i++) {
    await a.hover("id:sidebar-toggle");
    await a.hover(`id:player-${CHANNEL}`);
    await a.waitFor("id:rewind-10", { timeout: 500 }).catch(() => {});
  }
  expect(a.count("id:rewind-10")).toBe(1);
  return a;
};

test("a refresh leaves the sidebar where it was scrolled", async () => {
  const a = await app();
  await a.waitUntil(() => rows(a).length > 10, { timeout: 10000 });
  const first = rows(a)[0];
  const top = () => a.layout(`id:row-${first}`)?.y ?? NaN;
  const list = () => rows(a).map((n) => a.texts(`id:row-${n}`)).join("|");
  await a.scroll(`id:row-${first}`, 300);
  const scrolled = top();
  const before = list();
  // The refresh of each minute, until one brings other viewer counts.
  for (let i = 0; i < 8 && list() === before; i++) {
    await a.wait(61000);
    await a.waitUntil(() => list() !== before, { timeout: 2000 }).catch(() => {});
  }
  expect(list() === before).toBe(false);
  expect({ first, top: top() }).toEqual({ first, top: scrolled });
});

test("the volume follows a drag that leaves the slider", async () => {
  const a = await playing();
  const volume = () => (a.nativeProps(`id:video-${CHANNEL}`)?.props as { volume: number }).volume;
  await a.hover("id:mute");
  await a.dragAndHold("id:volume-slider", { x: -20, y: -120 });
  const dragged = volume();
  expect({ dragged, ok: dragged > 0.1 && dragged < 0.4 }).toEqual({ dragged, ok: true });
  expect(a.count("id:volume-slider")).toBe(1);
  await a.drop();
  await a.hover("id:sidebar-toggle");
  expect(a.count("id:volume-slider")).toBe(0);
});

test("the timeline follows a drag that leaves it", async () => {
  const a = await playing();
  const [h, m, sec] = (a.texts().find((t) => /^\d+:\d\d:\d\d$/.test(t)) ?? "").split(":").map(Number);
  const middle = (h * 3600 + m * 60 + sec) / 2;
  await a.dragAndHold("id:timeline", { x: -200, y: -150 });
  expect(a.count("id:timeline")).toBe(1);
  await a.drop();
  const rewind = () => (a.nativeProps(`id:video-${CHANNEL}`)?.props as { rewind: { at: number } | null }).rewind;
  await a.waitUntil(() => rewind() !== null, { timeout: 10000 });
  // From the middle, 200 points to the left of a bar about 800 wide.
  const at = rewind()!.at / middle;
  expect({ at, ok: at > 0.3 && at < 0.8 }).toEqual({ at, ok: true });
});

test("the arrows show the controls, which hide again", async () => {
  const a = await playing();
  await a.hover("id:sidebar-toggle");
  await a.wait(4000);
  expect(a.count("id:play")).toBe(0);
  await a.keyboard.press("left");
  expect(a.count("id:play")).toBe(1);
  await a.wait(4000);
  expect(a.count("id:play")).toBe(0);
});
