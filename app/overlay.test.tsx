// Screenshots of the player's overlay: the control bar with the timeline,
// the LIVE badge while rewound, the thumb on hover. Run with `--target
// macos` and SECOUSSE_DATA_DIR set to a scratch folder (see README.md).
import { open, test } from "nsh/test";

const isLogin = (t: string) => /^[A-Za-z0-9_]{3,25}$/.test(t);
const isCount = (t: string) => /^\d[\d.,]*[\s\u00a0]?(k|K|M|mil)?$/.test(t);

test("player overlay", async () => {
  const app = await open(".", { width: 1440, height: 900, platform: "macos" });
  const shot = (name: string) => app.screenshot(`shots/${name}.png`).catch(() => {});
  await app.waitUntil(() => app.texts().some((t, i, all) => isLogin(t) && isCount(all[i + 2] ?? "")), { timeout: 20000 });
  await shot("overlay-loading");
  // The first channel whose timeline shows.
  const texts = app.texts();
  const names = texts.filter((t, i) => isCount(texts[i + 2] ?? "") && isLogin(t)).map((n) => n.toLowerCase());
  let ch = "";
  for (const n of names.slice(0, 6)) {
    await app.press(`id:row-${n}`);
    await app.waitFor(`id:player-${n}`);
    await app.hover(`id:player-${n}`);
    await app.wait(2500);
    if (app.count("id:rewind-30") > 0) {
      ch = n;
      break;
    }
  }
  if (!ch) throw new Error("no channel with a timeline");
  await app.hover(`id:player-${ch}`);
  await app.wait(300);
  await shot("overlay-controls");
  await app.press("id:rewind-30");
  await app.waitFor("id:back-to-live", { timeout: 15000 });
  await app.hover(`id:player-${ch}`);
  await app.wait(300);
  await shot("overlay-rewound");
  await app.wait(4000);
  await shot("overlay-idle");

  // A pop-out's header carries the traffic lights, as the main window's bar.
  const other = names.find((n) => n !== ch) ?? "";
  await app.press(`id:pop-${other}`);
  await app.waitUntil(() => app.windowIds().includes(`popout-${other}`), { timeout: 10000 });
  await app.wait(3000);
  await app.window(`popout-${other}`).screenshot("shots/popout-header.png").catch(() => {});
}, 120000);
