// `nsh test --target macos` runs this offscreen and saves screenshots to
// $SECOUSSE_SHOTS (default: shots/). Headless runs only check the texts. Run
// it with SECOUSSE_DATA_DIR set to a scratch folder (see README.md).
import { expect, open, test } from "nsh/test";

test("opens on the top streams", async () => {
  const app = await open(".", { width: 1440, height: 900, platform: "macos" });
  await app.waitFor("Following");
  expect(app.texts()).toContain("Browse");
  await app.waitUntil(() => app.texts().some((t) => t.endsWith(" viewers")), { timeout: 20000 });
  await app.wait(3000);
  await app.screenshot("shots/browse.png");
});
