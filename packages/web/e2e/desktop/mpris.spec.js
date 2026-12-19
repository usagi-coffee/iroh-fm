import { prepareLibrary } from "../prepare.js";

import { expect, test } from "@playwright/test";

test("MPRIS follows a playing server and gives controls back to the device", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("iroh-fm-e2e-remote", "true"));
  await prepareLibrary(page);
  await page.evaluate(() =>
    globalThis.__IROH_FM_E2E_DESKTOP__.request(
      JSON.stringify({
        RemotePlayback: {
          Play: { queue: ["track-1", "track-3"], index: 1, position: 4, paused: false },
        },
      }),
    ),
  );
  const output = page.getByRole("button", { name: "Play on server" });
  const mpris = () =>
    page.evaluate(() => {
      const state = globalThis.__IROH_FM_E2E_DESKTOP__.serverOutput;
      return state && { title: state.track?.title, playing: state.playback.playing };
    });
  await output.click();
  await expect.poll(mpris).toEqual({ title: "静かな港 (Quiet Harbor)", playing: true });

  await page.evaluate(() => globalThis.__IROH_FM_E2E_DESKTOP__.serverOutput.onCommand("Previous"));
  await expect.poll(mpris).toEqual({ title: "First Light", playing: true });
  await page.evaluate(() =>
    globalThis.__IROH_FM_E2E_DESKTOP__.serverOutput.onCommand({ Pause: true }),
  );
  await expect.poll(mpris).toEqual({ title: "First Light", playing: false });
  await expect(page.getByRole("button", { name: "Play", exact: true })).toBeEnabled();

  await output.click();
  await expect.poll(mpris).toBeNull();
  await expect(page.getByRole("button", { name: "Play", exact: true })).toBeEnabled();
});
