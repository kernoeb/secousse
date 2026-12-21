// The player's controls, the grid and a pop-out, on 2 live channels. Run with
// HOME pointing at a scratch folder whose prefs.json lists them in
// gridChannels (Library/Application Support/<app id>/prefs.json), so the
// user's own preferences stay as they are.
//
// The test hosts have no AVFoundation player. Headless, its events are played
// here and the texts checked; with `--target macos`, only screenshots.
import { expect, open, test } from "nsh/test";

const channels = ["yuyuta0702", "plaqueboymax"];

test("controls, grid and pop-out", async () => {
  const size = { width: 1440, height: 900, platform: "macos" } as const;
  // A manual clock keeps the controls' idle timer from running out during a step.
  const app = await open(".", { ...size, clock: {} }).catch(() => open(".", size));
  const shot = (name: string) => app.screenshot(`shots/${name}.png`).catch(() => {});
  await app.waitFor("Following");
  const [first, second] = channels;
  await shot("player-loading");
  const levels = { levels: [{ name: "1080p60", height: 1080 }, { name: "720p60", height: 720 }, { name: "480p", height: 480 }] };
  let headless = true;
  for (const ch of channels) {
    try {
      await app.nativeEvent(`id:video-${ch}`, "levels", levels);
      await app.nativeEvent(`id:video-${ch}`, "playing", { playing: true });
    } catch {
      headless = false;
    }
  }
  if (headless) expect(app.texts()).not.toContain("Loading stream...");

  await app.hover(`id:player-${first}`);
  await app.wait(300);
  expect(app.texts()).toContain("Auto");
  await shot("player-controls");
  await app.press("id:quality");
  await app.wait(300);
  expect(app.texts()).toContain("Quality");
  await shot("player-quality");
  if (headless) {
    await app.press("720p60");
    expect(app.nativeProps(`id:video-${first}`)?.props).toMatchObject({ quality: "720p60" });
    expect(app.texts()).toContain("720p60");
    await app.press("id:quality");
    await app.press("text:Auto");
    expect(app.nativeProps(`id:video-${first}`)?.props).toMatchObject({ quality: null });
    // The unfocused tile is muted.
    expect(app.nativeProps(`id:video-${second}`)?.props).toMatchObject({ muted: true });
    await app.press("id:play");
    expect(app.nativeProps(`id:video-${first}`)?.props).toMatchObject({ paused: true });
    await app.press("id:play");
  } else {
    await app.press("Auto >> nth=1");
  }
  await app.hover("id:mute");
  await app.wait(300);
  await shot("player-volume");
  await app.hover(`id:player-${second}`);
  await app.wait(300);
  await shot("grid-hover");
  await app.press(`id:popout-${second}`);
  await app.wait(3000);
  expect(app.windowIds()).toContain(`popout-${second}`);
  await app.window(`popout-${second}`).screenshot("shots/popout.png").catch(() => {});
});
