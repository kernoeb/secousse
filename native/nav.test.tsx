// The top bar, the sidebar and the browse page, logged out. With
// `--target macos` it saves screenshots to shots/; headless it checks texts.
// Run it with SECOUSSE_DATA_DIR set to a scratch folder (see README.md).
import { expect, open, test } from "nsh/test";

const viewers = (app: { texts(): string[] }) => app.texts().some((t) => t.endsWith(" viewers"));

/** A screenshot on a real platform; false headless, which draws nothing (nor hints). */
async function shot(app: { screenshot(p: string): Promise<unknown> }, path: string): Promise<boolean> {
  try {
    await app.screenshot(path);
    return true;
  } catch (e) {
    if (!String(e).includes("needs a real platform")) throw e;
    return false;
  }
}

async function start() {
  const app = await open(".", { width: 1440, height: 900, platform: "macos", locale: "en-US" });
  // A real Mac shows the system's language: the test reads English.
  await app.waitFor("id:language");
  if (!app.texts().includes("Following")) {
    await app.press("id:language");
    await app.press("English");
  }
  await app.waitFor("Following");
  await app.waitUntil(() => viewers(app), { timeout: 20000 });
  await app.wait(2000);
  return app;
}

test("logged out: the following tab asks to log in", async () => {
  const app = await start();
  await app.press("Following");
  await app.waitFor("Log in to see followed channels");
  expect(app.texts()).toContain("FOLLOWED");
  await shot(app, "shots/following-logged-out.png");
  await app.press("Browse");
  await app.waitFor("TOP STREAMS");
});

/** A channel of the sidebar whose login is its display name in lower case. */
function sidebarLogin(app: any): string {
  const texts: string[] = app.texts();
  const from = texts.indexOf("TOP STREAMS");
  for (const t of texts.slice(from + 1)) {
    if (/^[A-Za-z0-9_]+$/.test(t) && app.count(`id:row-${t.toLowerCase()}`) > 0) return t;
  }
  throw new Error("no sidebar row found");
}

test("hovering a card shows its buttons and hint", async () => {
  const app = await start();
  const name = sidebarLogin(app);
  await app.hover(`id:card-${name.toLowerCase()}`);
  await app.wait(1000);
  if (await shot(app, "shots/browse-hover.png")) {
    expect(app.texts()).toContain("Click to play • Shift+click to add to grid");
  }
});

test("hovering a row shows its card, open and collapsed", async () => {
  const app = await start();
  const name = sidebarLogin(app);
  const id = `id:row-${name.toLowerCase()}`;
  await app.hover(id);
  await app.wait(1000);
  if (await shot(app, "shots/row-hover.png")) {
    expect(app.texts()).toContain("Click to play • Shift+click to add to grid");
  }
  await app.press("id:sidebar-toggle");
  await app.hover("Top Live Streams");
  await app.hover(id);
  await app.wait(1000);
  if (await shot(app, "shots/row-hover-collapsed.png")) {
    expect(app.texts().some((t: string) => t.startsWith(`${name} • `))).toBe(true);
  }
  await app.press("id:sidebar-toggle");
});

test("search opens, Escape and a press outside close it", async () => {
  const app = await start();
  await app.type("id:search", "zerator");
  // The panel, not a name: the channel may be live in the sidebar too.
  await app.waitFor("id:search-results", { timeout: 15000 });
  await app.wait(1500);
  await shot(app, "shots/search.png");
  await app.keyboard.press("escape");
  await app.wait(300);
  expect(app.shows("id:search-results")).toBe(false);
  await app.clear("id:search");
  await app.type("id:search", "zerator");
  await app.waitFor("id:search-results", { timeout: 15000 });
  await app.press("Browse");
  await app.wait(300);
  expect(app.shows("id:search-results")).toBe(false);
  // The X clears the field.
  await app.press("id:search-clear");
  expect(app.value("id:search")).toBe("");
});

test("language menu switches the UI", async () => {
  const app = await start();
  await app.press("id:language");
  await app.waitFor("Français");
  await shot(app, "shots/language.png");
  await app.press("Français");
  await app.waitFor("Suivis");
  expect(app.texts()).toContain("Parcourir");
  await app.press("id:language");
  await app.press("English");
});

test("a channel shows the stream info bar", async () => {
  const app = await start();
  const name = sidebarLogin(app);
  await app.press(`id:row-${name.toLowerCase()}`);
  await app.waitFor("Follow", { timeout: 15000 });
  await app.wait(4000);
  await shot(app, "shots/info.png");
  await app.press("id:home");
});
