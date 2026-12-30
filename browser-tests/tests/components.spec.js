import { expect, test } from "./app.js";

test("tabs, with the mouse and the arrow keys", async ({ page, room }) => {
  await page.goto(`${room}/page/parts`);
  await page.click("[data-tab='#second']");
  await expect(page.locator("#second")).toBeVisible();
  await expect(page.locator("#first")).toBeHidden();
  await page.keyboard.press("ArrowRight");
  await expect(page.locator("#third")).toBeVisible();
  await page.keyboard.press("ArrowRight");
  await expect(page.locator("#first")).toBeVisible();
  await expect(page.locator("[data-tab='#first']")).toBeFocused();
  await expect(page.locator("[data-tab='#first']")).toHaveAttribute("aria-selected", "true");
});

test("a menu closes with Escape and with a click elsewhere", async ({ page, room }) => {
  await page.goto(`${room}/page/two`);
  const menu = page.locator("details");
  await page.click("summary");
  await expect(menu).toHaveAttribute("open", "");
  await page.keyboard.press("Escape");
  await expect(menu).not.toHaveAttribute("open", "");
  await expect(page.locator("summary")).toBeFocused();
  await page.click("summary");
  await page.click("h1");
  await expect(menu).not.toHaveAttribute("open", "");
});

test("the theme is in the page the server sends", async ({ page, room }) => {
  await page.goto(`${room}/page/one`);
  await page.click("[data-theme-toggle]");
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  expect(await (await page.request.get(`${room}/page/two`)).text()).toContain('data-theme="dark"');
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await expect(page.locator("[data-theme-toggle]")).toHaveAttribute("aria-pressed", "true");
});

test("the browser picks a small file of an image", async ({ page, room }) => {
  await page.goto(`${room}/page/parts`);
  const image = page.locator("img");
  await expect.poll(() => image.evaluate((i) => i.complete && i.naturalWidth)).toBeGreaterThan(0);
  expect(await image.evaluate((i) => new URL(i.currentSrc).pathname)).toMatch(/^\/_chy\/image\/\d+\//);
  const { width, height } = await image.boundingBox();
  expect(width / height).toBeCloseTo(1.5, 1);
});
