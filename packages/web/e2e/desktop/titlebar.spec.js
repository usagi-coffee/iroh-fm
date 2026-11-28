import { prepareLibrary } from "../prepare.js";

import { expect, test } from "@playwright/test";

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    window.__TAURI_INTERNALS__ = {};
  });
});

function isDragRegionAt(page, x, y) {
  return page.evaluate(
    ([x, y]) => {
      const region = document.elementFromPoint(x, y)?.getAttribute("data-tauri-drag-region");
      return region === "" || region === "true" || region === "deep";
    },
    [x, y],
  );
}

test("can grab the empty title bar beside the library tabs", async ({ page }) => {
  await prepareLibrary(page);
  const create = page.getByRole("button", { name: "Create playlist" });
  const { x, y, width, height } = await create.boundingBox();
  expect(await isDragRegionAt(page, x + 2, y + height / 2)).toBe(false);
  expect(await isDragRegionAt(page, x + width + 24, y + height / 2)).toBe(true);

  await page.setViewportSize({ width: 400, height: 600 });
  const tabs = page.getByRole("navigation", { name: "Library" });
  expect(await tabs.evaluate((nav) => nav.scrollWidth > nav.clientWidth)).toBe(true);
  const bounds = await tabs.boundingBox();
  expect(
    await isDragRegionAt(page, bounds.x + bounds.width + 24, bounds.y + bounds.height / 2),
  ).toBe(true);
  await page.getByRole("link", { name: "ALBUMS", exact: true }).click();
  await expect(page).toHaveURL(/\/albums$/);
});

test("can grab the window title before connecting", async ({ page }) => {
  await page.goto("/connect");
  const title = page.getByRole("heading", { name: "iroh.fm" });
  await expect(title).toBeVisible();
  const { x, y, width, height } = await title.boundingBox();
  expect(await isDragRegionAt(page, x + width / 2, y + height / 2)).toBe(true);
  expect(await isDragRegionAt(page, 100, 16)).toBe(true);
});
