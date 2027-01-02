// Past broadcasts: an offline channel lists its VODs, one of them plays with
// its own timeline and chat, and leaving it brings the list back. Run headless
// with SECOUSSE_DATA_DIR set to a scratch folder (see README.md) whose
// prefs.json has CHANNEL alone in gridChannels: one that is offline and keeps
// its VODs, open to everyone.
import { expect, open, test } from "nsh/test";

const CHANNEL = "shroud";

const isReplay = (t: string) => /^(CHAT REPLAY|REDIFFUSION DU CHAT|REPETICIÓN DEL CHAT)$/i.test(t);
const isProgress = (t: string) => /^\d+:\d\d:\d\d \/ \d+:\d\d:\d\d$/.test(t);

test("plays a past broadcast of an offline channel", async () => {
  const app = await open(".", { width: 1440, height: 900, platform: "macos" });
  await app.waitFor("id:vod-0", { timeout: 20000 });
  await app.screenshot("shots/videos-offline.png").catch(() => {});

  const props = () => app.nativeProps(`id:video-${CHANNEL}`)?.props as { recorded: boolean; rewind: { at: number; seq: number } | null };
  const emit = (data: object) => app.nativeEvent(`id:video-${CHANNEL}`, "vod", { seq: props().rewind?.seq, ...data });

  await app.press("id:vod-0");
  await app.waitFor(`id:video-${CHANNEL}`);
  expect(props().recorded).toBe(true);
  await app.waitUntil(() => props().rewind != null, { timeout: 15000 });
  expect(props().rewind?.at).toBe(0);
  await app.waitUntil(() => app.texts().some(isReplay), { timeout: 5000 });
  await emit({ position: 3, edge: 1000, started: true });
  await app.hover(`id:player-${CHANNEL}`);
  await app.waitFor("id:timeline");
  await app.waitFor("id:video-badge");
  expect(app.texts().find(isProgress)).toBe("0:00:03 / 0:16:40");

  // The arrows, then the end: play starts it again.
  await app.keyboard.press("right");
  await app.waitUntil(() => props().rewind?.at === 13, { timeout: 5000 });
  await emit({ position: 1000, edge: 1000, started: true, finished: true });
  await app.waitUntil(() => (app.nativeProps(`id:video-${CHANNEL}`)?.props as any).paused === true, { timeout: 5000 });
  await app.press("id:play");
  await app.waitUntil(() => props().rewind?.at === 0, { timeout: 5000 });
  expect((app.nativeProps(`id:video-${CHANNEL}`)?.props as any).paused).toBe(false);

  // Ended again, picking it in the list does the same.
  await emit({ position: 1000, edge: 1000, started: true, finished: true });
  await app.waitUntil(() => (app.nativeProps(`id:video-${CHANNEL}`)?.props as any).paused === true, { timeout: 5000 });
  const ended = props().rewind?.seq ?? 0;
  await app.press("id:videos");
  await app.waitFor("id:vod-0", { timeout: 15000 });
  await app.press("id:vod-0");
  await app.waitUntil(() => (props().rewind?.seq ?? 0) > ended, { timeout: 5000 });
  expect(props().rewind?.at).toBe(0);
  expect((app.nativeProps(`id:video-${CHANNEL}`)?.props as any).paused).toBe(false);

  // Another one, from the button under the player.
  await app.press("id:videos");
  await app.waitFor("id:vod-1", { timeout: 15000 });
  await app.screenshot("shots/videos-menu.png").catch(() => {});
  await app.press("id:vod-1");
  await app.waitUntil(() => props().rewind?.at === 0, { timeout: 15000 });

  // Refused by Twitch: it says so, and the way out is the list.
  await app.nativeEvent(`id:video-${CHANNEL}`, "vodError", { status: 403 });
  await app.waitFor("id:video-failed");
  await app.press("id:video-leave");
  await app.waitFor("id:vod-0", { timeout: 15000 });
  expect(app.count(`id:video-${CHANNEL}`)).toBe(0);
  expect(app.texts().some(isReplay)).toBe(false);

  // Watched for a while, for the next test.
  await app.press("id:vod-0");
  await app.waitUntil(() => props()?.rewind?.at === 0, { timeout: 15000 });
  await emit({ position: 500, edge: 1000, started: true });
}, 90000);

// The app starts again, with what the test above left on disk.
test("goes on from where a past broadcast was left", async () => {
  const app = await open(".", { width: 1440, height: 900, platform: "macos" });
  await app.waitFor("id:vod-0", { timeout: 20000 });
  const length = (app.texts().find((t: string) => /^\d+:\d\d:\d\d$/.test(t)) ?? "").split(":").reduce((s: number, n: string) => s * 60 + Number(n), 0);
  expect(length).toBeGreaterThan(600);

  const props = () => app.nativeProps(`id:video-${CHANNEL}`)?.props as { rewind: { at: number; seq: number } | null } | undefined;
  const emit = (data: object) => app.nativeEvent(`id:video-${CHANNEL}`, "vod", { seq: props()?.rewind?.seq, edge: length, started: true, ...data });
  const playsFrom = (at: number) => app.waitUntil(() => props()?.rewind?.at === at, { timeout: 15000 });
  const leave = async () => {
    await app.hover(`id:player-${CHANNEL}`);
    await app.press("id:leave-video");
    await app.waitFor("id:vod-0", { timeout: 15000 });
  };

  // Only the one watched has a bar.
  await app.waitFor("id:vod-watched-0");
  expect(app.count("id:vod-watched-1")).toBe(0);
  await app.screenshot("shots/videos-watched.png").catch(() => {});
  await app.press("id:vod-0");
  await playsFrom(500);

  // Left further on, less than the time between two saves later.
  await emit({ position: 510 });
  await emit({ position: 520 });
  await leave();
  await app.press("id:vod-0");
  await playsFrom(520);

  // Picked while it plays, it plays on.
  const seq = props()?.rewind?.seq;
  await app.press("id:videos");
  await app.waitFor("id:vod-0", { timeout: 15000 });
  await app.press("id:vod-0");
  await app.waitUntil(() => app.count("id:vod-0") === 0, { timeout: 5000 });
  expect(props()?.rewind?.seq).toBe(seq);

  // Left almost at its end, it starts again, and its bar is still there.
  await emit({ position: length - 20 });
  await leave();
  await app.waitFor("id:vod-watched-0");
  await app.press("id:vod-0");
  await playsFrom(0);

  // Left at its start, it was not watched.
  await emit({ position: 2 });
  await leave();
  expect(app.count("id:vod-watched-0")).toBe(0);
}, 90000);
