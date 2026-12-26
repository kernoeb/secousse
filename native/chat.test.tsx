// `nsh test --target macos chat.test.tsx` opens a live channel offscreen
// and saves screenshots of its chat to shots/. Run it with SECOUSSE_DATA_DIR
// set to a scratch folder (see README.md), and SECOUSSE_SPAM=20 so a quiet
// chat still fills the list enough to scroll.
import { expect, open, test } from "nsh/test";

// A row is one text: its time, then the rest.
const isTime = (t: string) => /^\d\d:\d\d/.test(t);
// The UI follows the system's language.
const isViewers = (t: string) => / (viewers|spectateurs|espectadores)$/.test(t);

test("shows a live channel's chat", async () => {
  const app = await open(".", { width: 1440, height: 900, platform: "macos" });
  await app.waitUntil(() => app.texts().some(isViewers), { timeout: 20000 });
  const viewers = app.texts().find(isViewers);
  await app.press(`text:${viewers}`);
  await app.waitUntil(() => app.texts().filter(isTime).length >= 5, { timeout: 30000 });
  await app.wait(3000);
  await app.screenshot("shots/chat.png");
  // Emotes are drawn: a remote image without a width is laid out at none,
  // which counts as not on screen.
  expect(app.count("id:emote")).toBeGreaterThan(5);

  await app.scroll("id:chat-list", -400);
  await app.waitUntil(() => app.shows("id:chat-scroll-bottom"), { timeout: 5000 });
  const frozen = app.texts().filter(isTime).join("|");
  await app.wait(3000);
  expect(app.texts().filter(isTime).join("|")).toBe(frozen);
  await app.screenshot("shots/chat-scrolled.png");

  await app.press("id:chat-scroll-bottom");
  await app.waitUntil(() => !app.shows("id:chat-scroll-bottom"), { timeout: 5000 });
  await app.wait(1500);
  await app.screenshot("shots/chat-back.png");

  await app.press("id:chat-close");
  await app.wait(500);
  await app.screenshot("shots/chat-closed.png");
  // The open button shows while the pointer moves.
  await app.hover("id:stage");
  await app.press("id:chat-open");
  await app.wait(500);
  expect(app.shows("id:chat-list")).toBe(true);
}, 120000);
