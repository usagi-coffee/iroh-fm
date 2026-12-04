import { prepareLibrary } from "../prepare.js";

import { expect, test } from "@playwright/test";

test("routes Android volume changes to the server only during remote playback", async ({
  page,
}) => {
  await page.addInitScript(() => {
    localStorage.setItem("iroh-fm-e2e-remote", "true");
    localStorage.setItem("iroh-fm-volume", "0.2");
    const channel = new MessageChannel();
    window.__irohFmNative = channel.port1;
    const keys = (window.__serverVolumeKeys = {
      level: null,
      route: null,
      set(level) {
        channel.port2.postMessage({
          module: "native",
          event: "serverVolume",
          route: keys.route,
          level,
        });
      },
    });
    channel.port2.onmessage = ({ data }) => {
      const { id, action, payload } = JSON.parse(data);
      if (action === "serverVolumeKeys") {
        keys.level = payload.level;
        keys.route = payload.route;
      }
      channel.port2.postMessage({ module: "native", id, result: {} });
    };
  });
  await prepareLibrary(page);
  const output = page.getByRole("button", { name: "Play on server" });
  const volume = page.getByRole("slider", { name: "Server volume" });
  const keyLevel = () => page.evaluate(() => window.__serverVolumeKeys.level);
  const serverLevel = () => page.evaluate(() => window.__IROH_FM_E2E_SERVER_PLAYER__.volume);

  await output.click();
  await expect(volume).toBeVisible();
  expect(await keyLevel()).toBeNull();
  await page.getByRole("button", { name: "Play First Light" }).click();
  await volume.fill("0.5");
  await expect.poll(keyLevel).toBe(0.5);

  await page.evaluate(() => window.__serverVolumeKeys.set(0.55));
  await expect.poll(serverLevel).toBeCloseTo(0.55 ** 2);
  await expect(volume).toHaveValue("0.55");
  await expect.poll(keyLevel).toBe(0.55);
  await page.evaluate(() => window.__serverVolumeKeys.set(0.5));
  await expect.poll(serverLevel).toBe(0.25);

  await page.getByRole("button", { name: "Pause", exact: true }).click();
  await expect.poll(keyLevel).toBeNull();
  await page.getByRole("button", { name: "Play", exact: true }).click();
  await expect.poll(keyLevel).toBe(0.5);
  await output.click();
  await expect(output).toHaveAttribute("aria-pressed", "false");
  await expect.poll(keyLevel).toBeNull();
  expect(await page.evaluate(() => localStorage.getItem("iroh-fm-volume"))).toBe("0.2");
});
