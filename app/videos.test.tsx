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
}, 90000);
