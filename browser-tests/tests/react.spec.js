import { expect, mark, stayed, test } from "./app.js";

const counter = (page) => page.locator(".counter");

test("components start, with their styles, and stop when the page is left", async ({ page, room }) => {
  await page.goto(`${room}/react`);
  await expect(counter(page)).toHaveText("0 clicks of 2");
  await expect(counter(page)).toHaveCSS("color", "rgb(1, 2, 3)");
  await expect(page.locator("#waiting")).toHaveCount(0);
  await expect(page.locator("[data-odd]")).toHaveAttribute("data-odd", '<b>"&');
  await mark(page);
  await counter(page).click();
  await expect(counter(page)).toHaveText("1 clicks of 2");
  await page.click("#nav >> text=Todos");
  await expect(counter(page)).toHaveCount(0);
  await expect.poll(() => page.evaluate(() => window.mounted)).toBe(0);
  await page.goBack();
  await expect(counter(page)).toHaveText("0 clicks of 2");
  expect(await stayed(page)).toBe(true);
});

test("a component sends to the server and shows what is wrong", async ({ page, room }) => {
  await page.goto(`${room}/react`);
  await mark(page);
  await page.click("#save");
  await expect(page.locator("#wrong")).toHaveText("Please enter a title");
  await page.fill("#new", "Eggs");
  await page.click("#save");
  await expect(page.locator("#total")).toHaveText("3");
  await expect(counter(page)).toHaveText("0 clicks of 3");
  expect(await stayed(page)).toBe(true);
});

test("a component on a live page keeps its state and gets new props", async ({ page, room }) => {
  await page.goto(`${room}/board`);
  await counter(page).click();
  await expect(counter(page)).toHaveText("1 clicks of 0");
  await page.click("#add");
  await expect(counter(page)).toHaveText("1 clicks of 2");
  expect(await page.evaluate(() => window.mounted)).toBe(1);
});

test("a component keeps its state when `chy dev` updates the page", async ({ page, room }) => {
  const app = "http://127.0.0.1:2118";
  await page.goto(`${app}${room}/hot`);
  await page.waitForTimeout(500);
  await counter(page).click();
  await expect(counter(page)).toHaveText("1 clicks of 1");
  await page.request.get(`${app}${room}/change`);
  await expect(counter(page)).toHaveText("1 clicks of 2");
});
