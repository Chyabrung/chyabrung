import { expect, test as base } from "@playwright/test";

/** `room`: a part of the app that no other test uses. Errors of the page fail the test. */
export const test = base.extend({
  room: async ({}, use, info) => {
    await use(`/${info.project.name}-${info.testId}-${info.retry}`);
  },
  page: async ({ page }, use) => {
    const errors = [];
    page.on("pageerror", (e) => errors.push(e.message));
    await use(page);
    expect(errors, "errors in the page").toEqual([]);
  },
});

/** Tells whether the page was loaded again: a value that only stays while it was not. */
export async function mark(page) {
  await page.evaluate(() => (window.marked = true));
}
export const stayed = (page) => page.evaluate(() => window.marked === true);

export { expect };
