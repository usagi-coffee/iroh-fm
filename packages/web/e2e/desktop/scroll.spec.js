import { prepareLibrary } from "../prepare.js";

import { expect, test } from "@playwright/test";

test("leaves wheel scrolling to the desktop webview in both library views", async ({ page }) => {
  await page.addInitScript(() => {
    window.__TAURI_INTERNALS__ = {};
  });
  await prepareLibrary(page);

  const wheel = (item) =>
    item.evaluate((element) =>
      element.dispatchEvent(
        new WheelEvent("wheel", { bubbles: true, cancelable: true, deltaY: 100 }),
      ),
    );
  expect(await wheel(page.getByRole("row").first())).toBe(true);

  await page.getByRole("link", { name: "ALBUMS", exact: true }).click();
  expect(await wheel(page.locator("[data-album-id]").first())).toBe(true);
});
