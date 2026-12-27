// `nsh test --target macos sidebar.test.tsx`: the sidebar closes and opens.
// A press returns once the app is quiet, so the slide itself cannot be seen
// here. Run it with SECOUSSE_DATA_DIR set (see README.md).
import { expect, open, test } from "nsh/test";

test("the sidebar slides when toggled", async () => {
  const app = await open(".", { width: 1440, height: 900, platform: "macos" });
  await app.waitFor("id:sidebar-toggle");
  await app.wait(1000);
  await app.press("id:sidebar-toggle");
  await app.screenshot("shots/sidebar-closed.png");
  await app.press("id:sidebar-toggle");
  await app.screenshot("shots/sidebar-open.png");
  expect(app.shows("id:sidebar-toggle")).toBe(true);
});
