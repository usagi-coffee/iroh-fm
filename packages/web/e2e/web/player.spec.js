import { prepareLibrary } from "../prepare.js";

import { expect, test } from "@playwright/test";

test.beforeEach(async ({ page }) => {
  await prepareLibrary(page);
});

test("plays tracks and navigates forward and backward", async ({ page }) => {
  await page.getByRole("button", { name: "Play First Light" }).click();
  await expect(
    page.locator("footer").getByTitle("Show currently playing track").first(),
  ).toHaveText("First Light");
  await expect(page.getByRole("button", { name: "Pause" })).toBeEnabled();

  await page.getByRole("button", { name: "Next track" }).click();
  await expect(
    page.locator("footer").getByTitle("Show currently playing track").first(),
  ).toHaveText("Nebula Drift");

  await page.getByRole("button", { name: "Previous track" }).click();
  await expect(
    page.locator("footer").getByTitle("Show currently playing track").first(),
  ).toHaveText("First Light");
});

test("switches the player theme immediately and remembers it on this device", async ({ page }) => {
  const root = page.locator("html");
  const player = page.locator("footer");
  const themeColor = page.locator('meta[name="theme-color"]');
  const dark = page.getByRole("radio", { name: "Dark" });
  const light = page.getByRole("radio", { name: "Light", exact: true });

  await expect(root).toHaveCSS("color-scheme", "dark");
  await expect(player).toHaveCSS("background-color", "rgb(17, 17, 27)");
  await page.getByRole("link", { name: "Connection settings" }).click();
  await expect(dark).toBeChecked();
  await page.getByText("Light", { exact: true }).click();
  await expect(light).toBeChecked();
  await expect(root).toHaveCSS("color-scheme", "light");
  await expect(themeColor).toHaveAttribute("content", "#cdd1f2");
  await expect(player).toHaveCSS("background-color", "rgb(205, 209, 242)");

  await page.reload();
  await expect(light).toBeChecked();
  await expect(player).toHaveCSS("color", "rgb(33, 30, 56)");
  await light.press("ArrowLeft");
  await expect(dark).toBeChecked();
  await expect(root).toHaveCSS("color-scheme", "dark");
  await expect(themeColor).toHaveAttribute("content", "#11111b");
  await page.reload();
  await expect(dark).toBeChecked();
  await expect(player).toHaveCSS("background-color", "rgb(17, 17, 27)");
});

test("Japanese title readings are opt-in, local, and limited to the now-playing title", async ({
  page,
}) => {
  const name = "静かな港 (Quiet Harbor)";
  const title = page.locator("footer").getByRole("button", { name, exact: true });
  const settings = page.getByRole("link", { name: "Connection settings" });
  const toggle = page.getByRole("checkbox", {
    name: "Japanese title readings",
  });
  const font = /\/FurifontSans-Regular\.woff2$/;
  let fontRequests = 0;
  page.on("request", (request) => {
    if (font.test(request.url())) fontRequests++;
  });

  await page.getByRole("button", { name: `Play ${name}` }).click();
  await expect(title).not.toHaveCSS("font-family", /Furifont/);
  await page.getByRole("button", { name: "Pause", exact: true }).click();
  await settings.click();
  await expect(toggle).not.toBeChecked();
  expect(fontRequests).toBe(0);

  const download = page.waitForResponse(font);
  await toggle.check();
  expect((await download).ok()).toBe(true);
  await expect(title).toHaveCSS("font-family", /Furifont Sans/);
  await expect(title).toHaveText(name);
  await expect
    .poll(() =>
      page.evaluate(async () => {
        await document.fonts.ready;
        return document.fonts.check('16px "Furifont Sans"', "港");
      }),
    )
    .toBe(true);
  await page.getByRole("link", { name: "Close settings" }).click();
  await expect(page.getByRole("row").getByText(name, { exact: true })).not.toHaveCSS(
    "font-family",
    /Furifont/,
  );
  await expect(page.locator("footer").getByRole("button", { name: "Test Signals" })).not.toHaveCSS(
    "font-family",
    /Furifont/,
  );

  await settings.click();
  await toggle.uncheck();
  await expect(title).not.toHaveCSS("font-family", /Furifont/);
  await toggle.check();
  await page.reload();
  await expect(toggle).toBeChecked();
  await toggle.uncheck();
  await page.reload();
  await expect(toggle).not.toBeChecked();
});

test("keeps the new album selected when an older Desktop state arrives", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "This exercises Desktop state polling.");

  await page.getByRole("button", { name: "Play Nebula Drift" }).click();
  await expect(
    page.locator("footer").getByTitle("Show currently playing track").first(),
  ).toHaveText("Nebula Drift");
  await page.getByRole("link", { name: "ALBUMS", exact: true }).click();

  await page.evaluate(() => {
    globalThis.__IROH_FM_E2E_DESKTOP__.nextPlayerStateDelay = 650;
  });
  await expect
    .poll(
      () => page.evaluate(() => globalThis.__IROH_FM_E2E_METRICS__?.delayedStateCaptured ?? 0),
      { timeout: 2_000 },
    )
    .toBe(1);

  await page.locator('[data-album-id="album-1"] button.bg-mauve').click({ force: true });
  await expect(page).toHaveURL(/\/tracks$/);
  await expect(
    page.locator("footer").getByTitle("Show currently playing track").first(),
  ).toHaveText("First Light");

  await page.waitForTimeout(700);
  const selected = page.getByRole("row").filter({ hasText: "First Light" });
  expect(await selected.getAttribute("aria-selected")).toBe("true");
  expect(
    await page.locator("footer").getByTitle("Show currently playing track").first().textContent(),
  ).toBe("First Light");
});

test("selects tracks with arrow keys and starts playback with Enter", async ({ page }) => {
  await page.getByRole("row").first().click();
  await page.keyboard.press("ArrowDown");
  await expect(page.getByRole("row").nth(1)).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Enter");
  await expect(
    page.locator("footer").getByTitle("Show currently playing track").first(),
  ).toHaveText("Nebula Drift");
});

test("does not restore stale track focus after playing an album", async ({ page }, testInfo) => {
  test.skip(testInfo.project.name !== "web", "The multi-album fixture belongs to the Web client.");

  await page.evaluate(() => localStorage.setItem("iroh-fm-e2e-album-count", "3"));
  await page.reload();
  await expect(page.getByRole("row")).toHaveCount(3);

  await page.getByRole("button", { name: "Play Track 001" }).click();
  await page.getByRole("link", { name: "Starred", exact: true }).click();
  await page.getByRole("link", { name: "TRACKS", exact: true }).click();
  await expect(page.locator('[data-track-id="track-1"]')).toHaveAttribute("aria-selected", "true");

  await page.locator('[data-album-id="album-2"] button.bg-mauve').click({ force: true });
  await expect(
    page.locator("footer").getByTitle("Show currently playing track").first(),
  ).toHaveText("Track 002");
  await page.waitForTimeout(200);
  expect(await page.locator('[data-track-id="track-2"]').getAttribute("aria-selected")).toBe(
    "true",
  );
  expect(await page.locator('[data-track-id="track-1"]').getAttribute("aria-selected")).toBe(
    "false",
  );
});

test("seeks five seconds right and left with the keyboard", async ({ page }) => {
  await page.getByRole("button", { name: "Play First Light" }).click();
  const position = page.getByRole("slider", { name: "Playback position" });
  await expect(page.getByRole("button", { name: "Pause" })).toBeEnabled();
  const start = Number(await position.inputValue());

  await page.keyboard.press("ArrowRight");
  await expect.poll(async () => Number(await position.inputValue())).toBeGreaterThan(start + 4);
  const moved = Number(await position.inputValue());

  await page.keyboard.press("ArrowLeft");
  await expect.poll(async () => Number(await position.inputValue())).toBeLessThan(moved - 4);
});

test("gives lower volumes more slider range", async ({ page }, testInfo) => {
  test.skip(testInfo.project.name === "android", "Android uses the system volume controls.");
  const volume = page.getByRole("slider", { name: "Volume" });

  await volume.fill("0.5");

  await expect.poll(() => page.evaluate(() => localStorage.getItem("iroh-fm-volume"))).toBe("0.25");
  await expect(volume).toHaveValue("0.5");
});

for (const playing of [true, false]) {
  test(`startup ${playing ? "joins playing" : "ignores paused"} server speakers`, async ({
    page,
  }) => {
    await page.addInitScript((playing) => {
      localStorage.setItem("iroh-fm-e2e-remote", "true");
      globalThis.__IROH_FM_E2E_SERVER_PLAYER__ = {
        track_id: "track-2",
        queue: ["track-1", "track-2"],
        position: 6,
        duration: 12,
        playing,
      };
    }, playing);
    await page.reload();
    await expect(page.getByRole("button", { name: "Play on server" })).toHaveAttribute(
      "aria-pressed",
      String(playing),
    );
    if (playing) {
      await expect(
        page.locator("footer").getByTitle("Show currently playing track").first(),
      ).toHaveText("Nebula Drift");
      await expect(page.getByRole("slider", { name: "Playback position" })).toHaveValue("6");
    }
    expect(await page.evaluate(() => globalThis.__IROH_FM_E2E_SERVER_PLAYER__)).toMatchObject({
      queue: ["track-1", "track-2"],
      position: 6,
      playing,
    });
  });
}

test("hands playback to the server speakers and back without sharing device volume", async ({
  page,
}) => {
  const output = page.getByRole("button", { name: "Play on server" });
  await expect(output).toHaveCount(0);
  await page.evaluate(() => localStorage.setItem("iroh-fm-e2e-remote", "true"));
  await page.reload();
  await expect(output).toHaveAttribute("aria-pressed", "false");
  await page.getByRole("button", { name: /use cached music only/ }).click();
  await expect(output).toBeDisabled();
  await page.getByRole("button", { name: /use network/ }).click();
  await expect(output).toBeEnabled();

  const localVolume = page.getByRole("slider", { name: "Volume", exact: true });
  if (await localVolume.isVisible()) await localVolume.fill("0.6");
  const saved = await page.evaluate(() => localStorage.getItem("iroh-fm-volume"));
  await page.getByRole("button", { name: "Play First Light" }).click();
  await expect(page.getByRole("button", { name: "Pause", exact: true })).toBeEnabled();
  await output.click();
  await expect(output).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("button", { name: /before going offline/ })).toBeDisabled();
  const server = () => page.evaluate(() => globalThis.__IROH_FM_E2E_SERVER_PLAYER__);
  await expect.poll(server).toMatchObject({
    track_id: "track-1",
    playing: true,
    queue: ["track-1", "track-2", "track-3"],
  });
  await expect(page.locator("audio")).toHaveCount(0);
  const volume = page.getByRole("slider", { name: "Server volume" });
  await volume.fill("0.5");
  await expect.poll(async () => (await server()).volume).toBe(0.25);
  expect(await page.evaluate(() => localStorage.getItem("iroh-fm-volume"))).toBe(saved);

  await page.getByRole("button", { name: "Play 静かな港 (Quiet Harbor)" }).click();
  await expect.poll(server).toMatchObject({ track_id: "track-3", playing: true });
  await page.getByRole("button", { name: "Previous track" }).click();
  await page.getByRole("button", { name: "Pause", exact: true }).click();
  const seek = page.getByRole("slider", { name: "Playback position" });
  await seek.fill("6");
  await expect.poll(server).toMatchObject({ track_id: "track-2", playing: false, position: 6 });
  await output.click();
  await expect(output).toHaveAttribute("aria-pressed", "false");
  await expect.poll(server).toMatchObject({ track_id: null, playing: false });
  await expect(
    page.locator("footer").getByTitle("Show currently playing track").first(),
  ).toHaveText("Nebula Drift");
  await expect(page.getByRole("button", { name: "Play", exact: true })).toBeEnabled();
  await expect(seek).toHaveValue("6");
  if (await localVolume.isVisible()) await expect(localVolume).toHaveValue("0.6");
});

test("filters tracks by title", async ({ page }) => {
  await page.getByPlaceholder("Filter artist, title, album…").fill("nebula");
  await expect(page).toHaveURL(/\/tracks\?query=nebula$/);
  await expect(page.getByRole("row")).toHaveCount(1);
  await expect(page.getByRole("row")).toContainText("Nebula Drift");
  await expect(page.getByText("First Light", { exact: true })).toHaveCount(0);

  await page.reload();
  await expect(page.getByRole("row")).toHaveCount(1);

  await page.getByPlaceholder("Filter artist, title, album…").press("Enter");
  await expect(page).toHaveURL(/\/tracks$/);
  await expect(page.getByRole("row")).toHaveCount(3);
  await expect(page.locator('[data-track-id="track-2"]')).toHaveAttribute("aria-selected", "true");
  await expect(
    page.locator("footer").getByTitle("Show currently playing track").first(),
  ).toHaveText("Nebula Drift");
});

test("hides song titles by local keyword without replacing the search", async ({ page }) => {
  const search = page.getByPlaceholder("Filter artist, title, album…");
  const filter = page.getByRole("button", { name: /^Filter songs/ });
  const dialog = page.getByRole("dialog", { name: "Filter songs" });
  const keywords = dialog.getByRole("textbox", { name: "Hide titles containing" });
  const rows = page.getByRole("row");

  await search.fill("Aurora");
  await expect(rows).toHaveCount(2);
  await filter.press("Enter");
  await expect(keywords).toBeFocused();
  await keywords.fill("  irst LI  \nQuiet Harbor\n\n(Drift)\nquiet harbor");
  await dialog.getByRole("button", { name: "APPLY" }).press("Enter");
  await expect(filter).toHaveAccessibleName("Filter songs (3 active)");
  await expect(search).toHaveValue("Aurora");
  await expect(rows).toHaveCount(1);
  await expect(rows).toContainText("Nebula Drift");

  const rightEdge = (element) => element.getBoundingClientRect().right;
  const countRight = await filter.getByText("3", { exact: true }).evaluate(rightEdge);
  const timeRight = await rows.getByText("0:20", { exact: true }).evaluate(rightEdge);
  expect(countRight).toBeCloseTo(timeRight, 0);
  await expect(filter).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
  await filter.hover();
  await expect(filter).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");

  await search.fill("");
  await expect(page).toHaveURL(/\/tracks$/);
  await page.reload();
  await expect(rows).toHaveCount(1);
  await expect(rows).toContainText("Nebula Drift");

  await filter.click();
  await dialog.getByRole("button", { name: "CLEAR ALL" }).click();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(rows).toHaveCount(1);

  await filter.click();
  await dialog.getByRole("button", { name: "CLEAR ALL" }).click();
  await dialog.getByRole("button", { name: "APPLY" }).click();
  await expect(filter).toHaveAccessibleName("Filter songs");
  await expect(rows).toHaveCount(3);
});

test("edits client settings through the settings model", async ({ page }, testInfo) => {
  test.skip(testInfo.project.name !== "web", "Native clients use platform-owned settings.");

  await page.evaluate(() => {
    localStorage.setItem("iroh-fm-e2e-track-cache-count", "2");
    localStorage.setItem("iroh-fm-e2e-cover-cache-count", "3");
  });
  await page.getByRole("link", { name: "Connection settings" }).click();
  await expect(page.getByRole("heading", { name: "Client settings" })).toBeVisible();

  const relays = page.getByPlaceholder("https://relay.example");
  await expect(relays).toHaveCount(1);
  await page.getByRole("button", { name: "+ ADD RELAY" }).click();
  await expect(relays).toHaveCount(2);

  const memoryCache = page.getByRole("spinbutton", { name: "Memory cache size in MiB" });
  await memoryCache.fill("64");
  await expect(memoryCache).toHaveValue("64");

  await expect(page.getByText("2 · 625 KiB")).toBeVisible();
  await expect(page.getByText("3 · 3.0 KiB")).toBeVisible();

  await page.getByRole("button", { name: "CLEAR TRACKS" }).click();
  await expect(page.getByRole("heading", { name: "Clear offline tracks?" })).toBeVisible();
  await page.getByRole("button", { name: "CLEAR", exact: true }).click();
  await expect(page.getByText("0 · 0 B")).toBeVisible();
  await expect(page.getByText("3 · 3.0 KiB")).toBeVisible();

  await page.getByRole("button", { name: "CLEAR COVERS" }).click();
  await expect(page.getByRole("heading", { name: "Clear offline covers?" })).toBeVisible();
  await page.getByRole("button", { name: "CLEAR", exact: true }).click();
  await expect(page.getByText("0 · 0 B")).toHaveCount(2);
});

test("shows resolved album covers immediately after remounting", async ({ page }) => {
  await expect(page.locator('.cover img[alt="Test Signals cover"]').first()).toBeVisible();

  await page.getByRole("link", { name: "ALBUMS", exact: true }).click();
  const firstRender = await page
    .locator(".cover")
    .first()
    .evaluate((cover) => ({
      image: Boolean(cover.querySelector("img")),
      fallback: Boolean(cover.querySelector(".cover-fallback")),
    }));

  expect(firstRender).toEqual({ image: true, fallback: false });
});

test("keeps album scrolling stable and centers a selected album track", async ({
  page,
}, testInfo) => {
  test.skip(
    testInfo.project.name !== "web",
    "The large-library fixture belongs to the Web client.",
  );
  await page.evaluate(() => localStorage.setItem("iroh-fm-e2e-album-count", "120"));
  await page.reload();
  await expect(page.getByText("120 / 120", { exact: true })).toBeVisible();

  await page.getByRole("link", { name: "ALBUMS", exact: true }).click();
  const albumViewport = page.locator("[data-album-library] [data-virtual-viewport]");
  await page.waitForTimeout(250);
  await albumViewport.evaluate((viewport) => (viewport.scrollTop = viewport.scrollHeight / 2));
  await expect(page.locator("[data-album-id]").first()).toBeVisible();
  await page.waitForTimeout(100);

  const positions = await albumViewport.evaluate(async (viewport) => {
    const values = [];
    for (let sample = 0; sample < 10; sample += 1) {
      values.push(viewport.scrollTop);
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    return values;
  });
  expect(positions[0]).toBeGreaterThan(100);
  expect(Math.max(...positions) - Math.min(...positions)).toBeLessThan(1);

  const albumCard = page.locator("[data-album-id]").nth(2);
  const albumId = await albumCard.getAttribute("data-album-id");
  await albumCard.locator("button.bg-mauve").click({ force: true });
  await expect(page).toHaveURL(/\/tracks$/);

  const trackId = albumId?.replace("album-", "track-");
  const target = page.locator(`[data-track-id="${trackId}"]`);
  await expect(target).toBeVisible();
  await expect
    .poll(() =>
      target.evaluate((row) => {
        const viewport = row.closest("[data-virtual-viewport]");
        if (!(viewport instanceof HTMLElement)) return Number.POSITIVE_INFINITY;
        const viewportRect = viewport.getBoundingClientRect();
        const rowRect = row.getBoundingClientRect();
        return Math.abs(
          rowRect.top + rowRect.height / 2 - (viewportRect.top + viewportRect.height / 2),
        );
      }),
    )
    .toBeLessThan(2);
});

test("keeps track positions stable when reversing a deep scroll", async ({ page }, testInfo) => {
  test.skip(
    testInfo.project.name === "desktop",
    "The Desktop fixture does not expose the generated large library.",
  );
  await page.setViewportSize({ width: 412, height: 915 });
  await page.evaluate(() => {
    localStorage.setItem("iroh-fm-e2e-album-count", "500");
    localStorage.setItem("iroh-fm-e2e-cover-delay", "1000");
  });
  await page.reload();
  await expect(page.getByText("500 / 500", { exact: true })).toBeVisible();

  const viewport = page.locator("section.bg-base [data-virtual-viewport]");
  await viewport.hover();
  await page.mouse.wheel(0, 16_000);
  await page.waitForTimeout(200);
  const initialScrollTop = await viewport.evaluate((element) => element.scrollTop);
  expect(initialScrollTop).toBeGreaterThan(10_000);
  let previousScrollTop = initialScrollTop;
  const positions = new Map();
  for (const delta of [-1400, -1400, -1400, ...Array(40).fill(-20)]) {
    await page.mouse.wheel(0, delta);
    // Let covers start loading while continuing to move the render window.
    await page.waitForTimeout(170);
    const sample = await viewport.evaluate((element) => {
      const rect = element.getBoundingClientRect();
      const rows = [...element.querySelectorAll("[data-list-index]")];
      return {
        scrollTop: element.scrollTop,
        topGap: rows[0].getBoundingClientRect().top - rect.top,
        bottomGap: rect.bottom - rows.at(-1).getBoundingClientRect().bottom,
        positions: rows.map((row) => [
          Number(row.getAttribute("data-list-index")),
          row.getBoundingClientRect().top - rect.top + element.scrollTop,
        ]),
      };
    });
    expect(sample.scrollTop).toBeLessThanOrEqual(previousScrollTop);
    previousScrollTop = sample.scrollTop;
    expect(sample.topGap).toBeLessThanOrEqual(0);
    expect(sample.bottomGap).toBeLessThanOrEqual(0);
    for (const [index, position] of sample.positions) {
      if (positions.has(index)) expect(Math.abs(position - positions.get(index))).toBeLessThan(1);
      positions.set(index, position);
    }
  }
  expect(previousScrollTop).toBeLessThan(initialScrollTop - 4500);
});

test("allows virtualized track and album lists to reach their bottom edge", async ({
  page,
}, testInfo) => {
  test.skip(
    testInfo.project.name === "desktop",
    "The Desktop fixture does not expose the generated large library.",
  );
  await page.evaluate(() => localStorage.setItem("iroh-fm-e2e-album-count", "120"));
  await page.reload();
  await expect(page.getByText("120 / 120", { exact: true })).toBeVisible();

  const trackViewport = page.locator("section.bg-base [data-virtual-viewport]");
  await trackViewport.hover();
  await page.mouse.wheel(0, 100_000);
  await expect(page.locator('[data-track-id="track-120"]')).toBeVisible();
  await expect.poll(() => distanceFromBottom(trackViewport)).toBeLessThan(1);

  await page.getByRole("link", { name: "ALBUMS", exact: true }).click();
  const albumViewport = page.locator("[data-album-library] [data-virtual-viewport]");
  await albumViewport.hover();
  await page.mouse.wheel(0, 100_000);
  await expect(page.locator('[data-album-id="album-120"]')).toBeVisible();
  await expect.poll(() => distanceFromBottom(albumViewport)).toBeLessThan(1);
  expect(await outwardTouchMovePrevented(albumViewport)).toBe(true);
  await albumViewport.evaluate(
    (element) => (element.scrollTop = element.scrollHeight - element.clientHeight - 1),
  );
  await expect.poll(() => finalVirtualRowOverflow(albumViewport)).toBeLessThanOrEqual(0);
  await expect.poll(() => uniformVirtualStrideError(albumViewport, 120)).toBeLessThan(0.1);
  const settledPosition = await albumViewport.evaluate((element) => element.scrollTop);
  await page.waitForTimeout(1_200);
  expect(
    Math.abs((await albumViewport.evaluate((element) => element.scrollTop)) - settledPosition),
  ).toBeLessThan(1);
});

test("centers the playing album without shifting after navigation", async ({ page }, testInfo) => {
  test.skip(
    testInfo.project.name !== "web",
    "The large-library fixture belongs to the Web client.",
  );
  await page.evaluate(() => localStorage.setItem("iroh-fm-e2e-album-count", "120"));
  await page.reload();
  await expect(page.getByText("120 / 120", { exact: true })).toBeVisible();

  const albumViewport = page.locator("[data-virtual-viewport]").last();
  await albumViewport.evaluate((viewport) => (viewport.scrollTop = viewport.scrollHeight / 2));
  await expect
    .poll(() => albumViewport.evaluate((viewport) => viewport.scrollTop))
    .toBeGreaterThan(100);
  const albumCard = page.locator("[data-album-id]").nth(2);
  await expect(albumCard).toBeVisible();
  const albumId = await albumCard.getAttribute("data-album-id");
  await albumCard.locator("button.bg-mauve").click({ force: true });
  const trackNumber = albumId?.replace("album-", "").padStart(3, "0");
  await expect(
    page.locator("footer").getByTitle("Show currently playing track").first(),
  ).toHaveText(`Track ${trackNumber}`);

  await page.getByRole("link", { name: "ALBUMS", exact: true }).click();
  const playingAlbum = page.locator(`[data-album-id="${albumId}"]`);
  await expect(playingAlbum).toBeVisible();
  const offsets = await playingAlbum.evaluate(async (album) => {
    const values = [];
    for (let sample = 0; sample < 10; sample += 1) {
      const viewport = album.closest("[data-virtual-viewport]");
      if (!(viewport instanceof HTMLElement)) throw new Error("Album viewport not found");
      const viewportRect = viewport.getBoundingClientRect();
      const albumRect = album.getBoundingClientRect();
      values.push(
        albumRect.top + albumRect.height / 2 - (viewportRect.top + viewportRect.height / 2),
      );
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    return values;
  });
  expect(Math.abs(offsets.at(-1))).toBeLessThan(15);
  expect(Math.max(...offsets) - Math.min(...offsets)).toBeLessThan(1);

  await page.getByRole("link", { name: "TRACKS", exact: true }).click();
  const sidebarPlayingAlbum = page.locator(`[data-album-id="${albumId}"]`);
  await expect(sidebarPlayingAlbum).toBeVisible();
  await expect.poll(() => albumCenterOffset(sidebarPlayingAlbum)).toBeLessThan(15);
});

test("centers the sidebar for explicit track and album-header play clicks", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "web", "The sidebar is visible in the Web test viewport.");
  await page.evaluate(() => localStorage.setItem("iroh-fm-e2e-album-count", "120"));
  await page.reload();
  await expect(page.getByText("120 / 120", { exact: true })).toBeVisible();

  const trackViewport = page.locator("section.bg-base [data-virtual-viewport]");
  await trackViewport.evaluate((viewport) => (viewport.scrollTop = viewport.scrollHeight * 0.6));
  await expect
    .poll(() => trackViewport.evaluate((viewport) => viewport.scrollTop))
    .toBeGreaterThan(1_000);
  const visibleTrack = trackViewport.locator("[data-track-id]").nth(2);
  await expect(visibleTrack).toBeVisible();
  const trackId = await visibleTrack.getAttribute("data-track-id");
  await visibleTrack.getByRole("button", { name: /^Play / }).click();

  const playingAlbum = page.locator(`[data-album-id="${trackId?.replace("track-", "album-")}"]`);
  await expect(playingAlbum).toBeVisible();
  await expect.poll(() => albumCenterOffset(playingAlbum)).toBeLessThan(15);

  await trackViewport.evaluate((viewport) => (viewport.scrollTop = viewport.scrollHeight * 0.25));
  const albumHeader = trackViewport.locator('button[aria-label^="Play album "]').nth(2);
  await expect(albumHeader).toBeVisible();
  const albumLabel = await albumHeader.getAttribute("aria-label");
  const albumNumber = Number(albumLabel?.match(/(\d{3})$/)?.[1]);
  await albumHeader.click();

  const headerAlbum = page.locator(`[data-album-id="album-${albumNumber}"]`);
  await expect(headerAlbum).toBeVisible();
  await expect.poll(() => albumCenterOffset(headerAlbum)).toBeLessThan(15);
});

test("jumps to the playing album and leaves the sidebar free to scroll", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "web", "This needs the large library and the sidebar.");
  // A fractional third of the window, with a scrollbar that takes up space as in Qt WebEngine.
  await page.setViewportSize({ width: 1706, height: 900 });
  await page.evaluate(() => localStorage.setItem("iroh-fm-e2e-album-count", "500"));
  await page.reload();
  await page.addStyleTag({ content: "[data-virtual-viewport] { scrollbar-gutter: stable; }" });
  await expect(page.getByText("500 / 500", { exact: true })).toBeVisible();

  const tracks = page.locator("section.bg-base [data-virtual-viewport]");
  await tracks.evaluate((viewport) => (viewport.scrollTop = viewport.scrollHeight / 2));
  await page.getByRole("button", { name: "Play album Test Album 251" }).click();

  const sidebar = page.locator("[data-virtual-viewport]").last();
  const album = page.locator('[data-album-id="album-251"]');
  await expect(album).toBeInViewport();
  const position = () => sidebar.evaluate((viewport) => viewport.scrollTop);
  const centered = await position();
  await sidebar.hover();
  expect(await albumCenterOffset(album)).toBeLessThan(15);

  await page.mouse.wheel(0, 600);
  await expect.poll(position).toBe(centered + 600);
  await page.mouse.wheel(0, -600);
  await expect.poll(position).toBe(centered);
  expect(await albumCenterOffset(album)).toBeLessThan(15);
});

test("centers album navigation on mobile", async ({ page }, testInfo) => {
  test.skip(testInfo.project.name !== "android", "This exercises the mobile native player.");
  await page.evaluate(() => {
    localStorage.setItem("iroh-fm-e2e-album-count", "120");
    localStorage.setItem("iroh-fm-album-column-adjustment", "-1");
  });
  await page.reload();
  await expect(page.getByText("120 / 120", { exact: true })).toBeVisible();

  const trackViewport = page.locator("section.bg-base [data-virtual-viewport]");
  await trackViewport.evaluate((viewport) => (viewport.scrollTop = viewport.scrollHeight * 0.6));
  await expect
    .poll(() => trackViewport.evaluate((viewport) => viewport.scrollTop))
    .toBeGreaterThan(1_000);
  const visibleTrack = trackViewport.locator("[data-track-id]").nth(2);
  await expect(visibleTrack).toBeVisible();
  const trackId = await visibleTrack.getAttribute("data-track-id");
  const trackNumber = trackId?.replace("track-", "").padStart(3, "0");
  await visibleTrack.getByRole("button", { name: /^Play / }).click();
  await expect(
    page.locator("footer").getByTitle("Show currently playing track").first(),
  ).toHaveText(`Track ${trackNumber}`);

  await page.getByRole("link", { name: "ALBUMS", exact: true }).click();
  const playingAlbum = page.locator(`[data-album-id="${trackId?.replace("track-", "album-")}"]`);
  await expect(playingAlbum).toBeVisible();
  await expect.poll(() => albumCenterOffset(playingAlbum)).toBeLessThan(15);
});

test("lyrics toggle reserves space above the player and follows forward/backward seeks", async ({
  page,
}) => {
  await page.evaluate(() => {
    localStorage.setItem(
      "iroh-fm-e2e-lyrics",
      JSON.stringify({
        "track-1": {
          status: "Available",
          synced_lyrics: Array.from(
            { length: 40 },
            (_, index) =>
              `[00:${String(Math.floor(index / 2)).padStart(2, "0")}.${index % 2 ? "5" : "0"}]日本語 ${index}`,
          ).join("\n"),
          source_url: "https://lrclib.net/",
        },
      }),
    );
  });
  await page.getByRole("button", { name: "Play First Light" }).click();
  await expect(page.getByRole("button", { name: "Pause", exact: true })).toBeEnabled();
  await page.getByRole("button", { name: "Pause", exact: true }).click();
  await expect.poll(() => lyricsCalls(page)).toEqual(["track-1"]);
  const toggle = page.getByRole("button", { name: "Lyrics", exact: true });
  await expect(toggle).toHaveAttribute("aria-pressed", "false");
  await toggle.focus();
  await page.keyboard.press("Space");
  await expect(toggle).toHaveAttribute("aria-pressed", "true");
  const panel = page.getByRole("region", { name: "Track lyrics", exact: true });
  const viewport = page.getByRole("region", { name: "Scrollable lyrics" });
  await expect(panel.getByRole("link", { name: "LRCLIB" })).toHaveAttribute(
    "href",
    "https://lrclib.net/",
  );
  const geometry = await panel.evaluate((element) => {
    const footer = document.querySelector("footer");
    const main = document.querySelector("main");
    const viewport = element.querySelector("[data-lyrics-scroll]");
    const row = element.querySelector("[data-lyric-index]");
    return {
      panelBottom: element.getBoundingClientRect().bottom,
      panelTop: element.getBoundingClientRect().top,
      footerTop: footer.getBoundingClientRect().top,
      mainBottom: main.getBoundingClientRect().bottom,
      rows: viewport.clientHeight / row.getBoundingClientRect().height,
    };
  });
  expect(Math.abs(geometry.panelBottom - geometry.footerTop)).toBeLessThan(1);
  expect(Math.abs(geometry.mainBottom - geometry.panelTop)).toBeLessThan(1);
  expect(geometry.rows).toBeGreaterThanOrEqual(3);
  expect(Math.floor(geometry.rows)).toBeLessThanOrEqual(4);
  await expect(page.getByRole("button", { name: "Next track" })).toBeInViewport();

  const position = page.getByRole("slider", { name: "Playback position" });
  await position.fill("15");
  await expect(panel.locator('[data-lyric-index="30"]')).toHaveAttribute("aria-current", "true");
  await expect.poll(() => viewport.evaluate((element) => element.scrollTop)).toBeGreaterThan(500);
  await position.fill("2");
  await expect(panel.locator('[data-lyric-index="4"]')).toHaveAttribute("aria-current", "true");
  await expect.poll(() => viewport.evaluate((element) => element.scrollTop)).toBeLessThan(200);
  const offset = panel.getByRole("spinbutton", { name: "Offset (ms)", exact: true });
  await expect(offset).toHaveAttribute("step", "100");
  await offset.fill("1000");
  await expect(panel.locator('[data-lyric-index="6"]')).toHaveAttribute("aria-current", "true");
  await offset.fill("-1000");
  await expect(panel.locator('[data-lyric-index="2"]')).toHaveAttribute("aria-current", "true");
  await toggle.click();
  await expect(panel).toHaveCount(0);
  await expect(toggle).toHaveAttribute("aria-pressed", "false");
  await toggle.click();
  await expect(offset).toHaveValue("0");
});

test("lyrics follow seeks before the first timestamp and respect manual scrolling", async ({
  page,
}) => {
  await prepareTimedLyrics(page);
  const panel = page.getByRole("region", { name: "Track lyrics", exact: true });
  const viewport = page.getByRole("region", { name: "Scrollable lyrics" });
  const position = page.getByRole("slider", { name: "Playback position" });
  await position.fill("17");
  await expect(panel.locator('[data-lyric-index="30"]')).toHaveAttribute("aria-current", "true");
  await expect.poll(() => viewport.evaluate((element) => element.scrollTop)).toBeGreaterThan(500);
  await position.fill("0");
  await expect(panel.locator('[aria-current="true"]')).toHaveCount(0);
  await expect.poll(() => viewport.evaluate((element) => element.scrollTop)).toBe(0);

  await position.fill("17");
  await expect.poll(() => viewport.evaluate((element) => element.scrollTop)).toBeGreaterThan(500);
  await panel.getByRole("checkbox", { name: "Follow playback" }).uncheck();
  await position.fill("0");
  await expect(panel.locator('[aria-current="true"]')).toHaveCount(0);
  expect(await viewport.evaluate((element) => element.scrollTop)).toBeGreaterThan(500);
  await panel.getByRole("checkbox", { name: "Follow playback" }).check();
  await expect.poll(() => viewport.evaluate((element) => element.scrollTop)).toBe(0);
});

test("lyrics controls retain native keyboard behavior without invoking library shortcuts", async ({
  page,
}) => {
  await prepareTimedLyrics(page);
  const toggle = page.getByRole("button", { name: "Lyrics", exact: true });
  const panel = page.getByRole("region", { name: "Track lyrics", exact: true });
  const viewport = page.getByRole("region", { name: "Scrollable lyrics" });
  const position = page.getByRole("slider", { name: "Playback position" });
  await position.fill("17");
  await page.locator("body").click({ position: { x: 1, y: 1 } });
  await page.keyboard.press("ArrowDown");
  await expect(page.locator('[data-track-id="track-2"]')).toHaveAttribute("aria-selected", "true");
  const follow = panel.getByRole("checkbox", { name: "Follow playback" });
  await follow.focus();
  await page.keyboard.press("Space");
  await expect(follow).not.toBeChecked();
  await viewport.focus();
  const scroll = await viewport.evaluate((element) => element.scrollTop);
  await page.keyboard.press("ArrowDown");
  await expect
    .poll(() => viewport.evaluate((element) => element.scrollTop))
    .toBeGreaterThan(scroll);
  await page.keyboard.press("ArrowLeft");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Space");
  await page.keyboard.press("x");
  await expect(position).toHaveValue("17");
  await expect(page.locator('[data-track-id="track-2"]')).toHaveAttribute("aria-selected", "true");
  await expect(page.getByPlaceholder("Filter artist, title, album…")).toHaveValue("");
  await expect(
    page.locator("footer").getByRole("button", { name: "Play", exact: true }),
  ).toBeEnabled();
  await toggle.focus();
  await page.keyboard.press("Enter");
  await expect(panel).toHaveCount(0);
  await expect(toggle).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(panel).toBeVisible();
  await expect(toggle).toBeFocused();
  await page.keyboard.press("Space");
  await expect(panel).toHaveCount(0);
  await expect(toggle).toBeFocused();
  await expect(
    page.locator("footer").getByRole("button", { name: "Play", exact: true }),
  ).toBeEnabled();

  // Library shortcuts still work when focus returns to the library.
  await page.locator("body").click({ position: { x: 1, y: 1 } });
  await page.keyboard.press("ArrowUp");
  await expect(page.locator('[data-track-id="track-1"]')).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: "Pause", exact: true })).toBeEnabled();
});

for (const viewport of [
  { width: 393, height: 851, minimumRows: 3 },
  { width: 851, height: 393, minimumRows: 2 },
]) {
  test(`lyrics stay compact and keep the library/player visible at ${viewport.width}x${viewport.height}`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    await prepareTimedLyrics(page);
    const panel = page.getByRole("region", { name: "Track lyrics", exact: true });
    const geometry = await panel.evaluate((element) => {
      const footer = document.querySelector("footer").getBoundingClientRect();
      const main = document.querySelector("main");
      const scroll = element.querySelector("[data-lyrics-scroll]");
      const row = element.querySelector("[data-lyric-index]").getBoundingClientRect();
      const panel = element.getBoundingClientRect();
      return {
        rows: Math.floor(scroll.clientHeight / row.height),
        panelHeight: panel.height,
        panelTop: panel.top,
        panelBottom: panel.bottom,
        mainHeight: main.clientHeight,
        mainBottom: main.getBoundingClientRect().bottom,
        footerTop: footer.top,
        footerBottom: footer.bottom,
        windowHeight: window.innerHeight,
      };
    });
    expect(geometry.rows).toBeGreaterThanOrEqual(viewport.minimumRows);
    expect(geometry.rows).toBeLessThanOrEqual(4);
    expect(geometry.panelHeight).toBeLessThanOrEqual(240);
    expect(geometry.mainHeight).toBeGreaterThanOrEqual(40);
    expect(Math.abs(geometry.mainBottom - geometry.panelTop)).toBeLessThan(1);
    expect(Math.abs(geometry.panelBottom - geometry.footerTop)).toBeLessThan(1);
    expect(geometry.footerBottom).toBeLessThanOrEqual(geometry.windowHeight);
    await expect(page.getByRole("button", { name: "Lyrics", exact: true })).toBeInViewport();
    await expect(panel.getByRole("spinbutton", { name: "Offset (ms)" })).toBeInViewport();
    await expect(panel.getByRole("link", { name: "LRCLIB" })).toBeInViewport();
    await expect(page.getByRole("button", { name: "Next track" })).toBeInViewport();
  });
}

test("Retry lyrics recovers after a failed request without restarting playback", async ({
  page,
}) => {
  await page.evaluate(() => {
    localStorage.setItem(
      "iroh-fm-e2e-lyrics",
      JSON.stringify({
        "track-1": [
          { error: "connection interrupted" },
          { status: "Available", synced_lyrics: "[00:00]Recovered lyrics" },
        ],
      }),
    );
  });
  await page.getByRole("button", { name: "Play First Light" }).click();
  await page.getByRole("button", { name: "Lyrics", exact: true }).click();
  const panel = page.getByRole("region", { name: "Track lyrics", exact: true });
  await expect(panel).toContainText("Lyrics unavailable.");
  await expect.poll(() => lyricsCalls(page)).toEqual(["track-1"]);
  await panel.getByRole("button", { name: "Retry lyrics" }).focus();
  await page.keyboard.press("Enter");
  await expect(panel).toContainText("Recovered lyrics");
  await expect(panel.getByRole("button", { name: "Retry lyrics" })).toHaveCount(0);
  expect(await lyricsCalls(page)).toEqual(["track-1", "track-1"]);
  await expect(page.getByRole("button", { name: "Pause", exact: true })).toBeEnabled();
  await expect(
    page.locator("footer").getByTitle("Show currently playing track").first(),
  ).toHaveText("First Light");
});

async function prepareTimedLyrics(page) {
  await page.evaluate(() => {
    localStorage.setItem(
      "iroh-fm-e2e-lyrics",
      JSON.stringify({
        "track-1": {
          status: "Available",
          synced_lyrics: Array.from(
            { length: 40 },
            (_, index) =>
              `[00:${String(2 + Math.floor(index / 2)).padStart(2, "0")}.${index % 2 ? "5" : "0"}]日本語 ${index}`,
          ).join("\n"),
          source_url: "https://lrclib.net/",
        },
      }),
    );
  });
  await page.getByRole("button", { name: "Play First Light" }).click();
  await expect(page.getByRole("button", { name: "Pause", exact: true })).toBeEnabled();
  await page.getByRole("button", { name: "Pause", exact: true }).click();
  await page.getByRole("button", { name: "Lyrics", exact: true }).click();
  await expect(page.locator('[data-lyric-index="39"]')).toBeAttached();
}

for (const { plain, width, height } of [false, true].flatMap((plain) => [
  { plain, width: 393, height: 851 },
  { plain, width: 851, height: 393 },
])) {
  test(`automatic furigana toggles word ruby and follows ${plain ? "estimated" : "timed"} lines at ${width}x${height}`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height });
    await page.evaluate((plain) => {
      const source = Array.from(
        { length: 40 },
        (_, index) =>
          `${plain ? "" : `[00:${String(Math.floor(index / 2)).padStart(2, "0")}.${index % 2 ? "5" : "0"}]`}海！ hello 𠮷𠮷𠮷 日本語 ${index}`,
      ).join("\r\n");
      const spans = [...source.matchAll(/海|日本語/g)].map((match) => ({
        start: match.index,
        end: match.index + match[0].length,
        reading: match[0] === "海" ? "うみ" : "にほんご",
      }));
      localStorage.setItem(
        "iroh-fm-e2e-lyrics",
        JSON.stringify({
          "track-1": {
            status: "Available",
            [plain ? "plain_lyrics" : "synced_lyrics"]: source,
            annotated_lyrics: {
              version: "test-v1",
              plain: plain ? spans : [],
              synced: plain ? [] : spans,
            },
          },
        }),
      );
    }, plain);
    await page.getByRole("button", { name: "Play First Light" }).click();
    await page.getByRole("button", { name: "Pause", exact: true }).click();
    await page.getByRole("button", { name: "Lyrics", exact: true }).click();
    const panel = page.getByRole("region", { name: "Track lyrics", exact: true });
    const toggle = panel.getByRole("checkbox", { name: "Furigana" });
    await expect(toggle).not.toBeChecked();
    await expect(panel.locator("ruby")).toHaveCount(0);
    await expect(panel.locator('[data-lyric-index="0"]')).toHaveText("海！ hello 𠮷𠮷𠮷 日本語 0");
    await toggle.focus();
    await page.keyboard.press("Space");
    await expect(toggle).toBeChecked();
    await expect(panel.locator("ruby")).toHaveCount(80);
    const ruby = panel.locator("ruby").first();
    await expect(ruby).toHaveAttribute("lang", "ja");
    await expect(ruby.locator("rt")).toHaveText("うみ");
    const layout = await ruby.evaluate((element) => {
      const reading = element.querySelector("rt").getBoundingClientRect();
      const base = document.createRange();
      base.selectNode(element.firstChild);
      const rect = base.getBoundingClientRect();
      const panel = document.querySelector("#player-lyrics");
      const scroll = panel.querySelector("[data-lyrics-scroll]");
      const footer = document.querySelector("footer");
      return {
        // Font line boxes overlap in native ruby even when the glyphs don't.
        above: reading.top < rect.top && reading.bottom < rect.bottom,
        size: reading.height < rect.height,
        height: panel.clientHeight,
        rows: scroll.clientHeight / element.closest("p").clientHeight,
        anchored:
          Math.abs(panel.getBoundingClientRect().bottom - footer.getBoundingClientRect().top) < 1,
      };
    });
    expect(layout.above).toBe(true);
    expect(layout.size).toBe(true);
    expect(layout.height).toBeLessThanOrEqual(240);
    expect(layout.rows).toBeGreaterThanOrEqual(2);
    expect(layout.anchored).toBe(true);
    if (plain) await expect(panel).toContainText("Estimated scrolling");
    const position = page.getByRole("slider", { name: "Playback position" });
    await position.fill("16");
    const current = panel.locator('[aria-current="true"]').last();
    await expect(current).toBeInViewport();
    const scroll = panel.locator("[data-lyrics-scroll]");
    await expect.poll(() => scroll.evaluate((element) => element.scrollTop)).toBeGreaterThan(400);
    await toggle.uncheck();
    await expect(panel.locator("ruby")).toHaveCount(0);
    await expect(current).toBeInViewport();
    await position.fill("0");
    await expect(panel.locator('[data-lyric-index="0"]')).toHaveAttribute("aria-current", "true");
    await expect.poll(() => scroll.evaluate((element) => element.scrollTop)).toBeLessThan(50);
    await expect(page.getByRole("button", { name: "Next track" })).toBeInViewport();
  });
}

test("remembers global lyric annotation preferences across tracks, panels and restarts", async ({
  page,
  context,
}) => {
  await page.evaluate(() => {
    const annotated = {
      status: "Available",
      synced_lyrics: "[00:00]海",
      annotated_lyrics: {
        version: "preferences-test-v1",
        plain: [],
        synced: [
          {
            start: 7,
            end: 8,
            reading: "うみ",
            dictionary: {
              lemma: "海",
              meanings: [
                {
                  entry_id: "1195800",
                  reading: "うみ",
                  senses: [{ glosses: ["sea"], labels: [] }],
                },
              ],
              truncated: false,
            },
          },
        ],
      },
    };
    localStorage.setItem(
      "iroh-fm-e2e-lyrics",
      JSON.stringify({
        "track-1": annotated,
        "track-2": {
          ...annotated,
          annotated_lyrics: {
            ...annotated.annotated_lyrics,
            synced: [{ start: 7, end: 8, reading: "うみ" }],
          },
        },
        "track-3": { status: "Available", synced_lyrics: "[00:00]No annotations" },
      }),
    );
  });
  await page.getByRole("button", { name: "Play First Light" }).click();
  await page.getByRole("button", { name: "Pause", exact: true }).click();
  const toggle = page.getByRole("button", { name: "Lyrics", exact: true });
  await toggle.click();
  const panel = page.getByRole("region", { name: "Track lyrics", exact: true });
  const furigana = panel.getByRole("checkbox", { name: "Furigana" });
  const meanings = panel.getByRole("checkbox", { name: "Meanings", exact: true });
  await expect(furigana).not.toBeChecked();
  await expect(meanings).not.toBeChecked();
  await furigana.check();
  await meanings.check();
  await expect(panel.locator("[data-lyric-meaning]")).toHaveText("sea");

  await toggle.click();
  await expect(panel).toHaveCount(0);
  await toggle.click();
  await expect(furigana).toBeChecked();
  await expect(meanings).toBeChecked();
  await page.getByRole("link", { name: "ALBUMS", exact: true }).click();
  await expect(furigana).toBeChecked();
  await expect(meanings).toBeChecked();
  await page.getByRole("link", { name: "TRACKS", exact: true }).click();

  await page.getByRole("button", { name: "Next track" }).click();
  await expect(panel.locator("[data-lyric-reading]")).toHaveText("うみ");
  await expect(furigana).toBeChecked();
  await expect(meanings).toHaveCount(0);
  await page.getByRole("button", { name: "Next track" }).click();
  await expect(panel).toContainText("No annotations");
  await expect(furigana).toBeDisabled();
  await expect(furigana).toBeChecked();
  await page.getByRole("button", { name: "Previous track" }).click();
  await page.getByRole("button", { name: "Previous track" }).click();
  await expect(meanings).toBeChecked();
  await expect(panel.locator("[data-lyric-meaning]")).toHaveText("sea");

  await furigana.uncheck();
  await expect(meanings).toBeChecked();
  await expect(meanings).toBeDisabled();
  await expect(panel.locator("ruby")).toHaveCount(0);

  // Reload a newly opened app document using the same browser profile.
  const restarted = await context.newPage();
  await restarted.goto("/tracks");
  await restarted.getByRole("button", { name: "Play First Light" }).click();
  await restarted.getByRole("button", { name: "Pause", exact: true }).click();
  await restarted.getByRole("button", { name: "Lyrics", exact: true }).click();
  const restored = restarted.getByRole("region", { name: "Track lyrics", exact: true });
  const restoredFurigana = restored.getByRole("checkbox", { name: "Furigana" });
  const restoredMeanings = restored.getByRole("checkbox", { name: "Meanings", exact: true });
  await expect(restoredFurigana).not.toBeChecked();
  await expect(restoredMeanings).toBeChecked();
  await expect(restoredMeanings).toBeDisabled();
  await restoredFurigana.check();
  await expect(restored.locator("[data-lyric-meaning]")).toHaveText("sea");
  await restoredMeanings.uncheck();
  await restarted.reload();
  await restarted.getByRole("button", { name: "Play First Light" }).click();
  await restarted.getByRole("button", { name: "Pause", exact: true }).click();
  await restarted.getByRole("button", { name: "Lyrics", exact: true }).click();
  await expect(restoredFurigana).toBeChecked();
  await expect(restoredMeanings).not.toBeChecked();
  await expect(restored.locator("[data-lyric-reading]")).toHaveText("うみ");
  await expect(restored.locator("[data-lyric-meaning]")).toHaveCount(0);
});

test.describe("optional dictionary meanings above kanji furigana", () => {
  test.use({ hasTouch: true });
  for (const { plain, width, height } of [false, true].flatMap((plain) => [
    { plain, width: 393, height: 851 },
    { plain, width: 851, height: 393 },
  ])) {
    test(`stacked meanings preserve ${plain ? "estimated" : "timed"} lyrics at ${width}x${height}`, async ({
      page,
    }) => {
      await page.setViewportSize({ width, height });
      await page.evaluate((plain) => {
        const source = Array.from(
          { length: 40 },
          (_, index) =>
            `${plain ? "" : `[00:${String(Math.floor(index / 2)).padStart(2, "0")}.${index % 2 ? "5" : "0"}]`}😀食べた！ 海 かな 太郎 歌 ${index}`,
        ).join("\r\n");
        const spans = [...source.matchAll(/食べ|海|太郎|歌/g)].map((match) => ({
          start: match.index,
          end: match.index + match[0].length,
          reading: { 食べ: "たべ", 海: "うみ", 太郎: "たろう", 歌: "うた" }[match[0]],
          ...(match[0] === "歌"
            ? {}
            : {
                dictionary: {
                  lemma: match[0] === "食べ" ? "食べる" : match[0],
                  meanings:
                    match[0] === "太郎"
                      ? []
                      : [
                          {
                            entry_id: match[0] === "食べ" ? "1358280" : "1195800",
                            reading: match[0] === "食べ" ? "たべる" : "うみ",
                            senses: [
                              {
                                glosses: [
                                  match[0] === "食べ" ? "to eat" : "sea",
                                  "another dictionary gloss",
                                ],
                                labels: ["noun or verb"],
                              },
                              { glosses: ["another sense"], labels: [] },
                            ],
                          },
                        ],
                  truncated: false,
                },
              }),
        }));
        localStorage.setItem(
          "iroh-fm-e2e-lyrics",
          JSON.stringify({
            "track-1": {
              status: "Available",
              [plain ? "plain_lyrics" : "synced_lyrics"]: source,
              annotated_lyrics: {
                version: "meanings-test-v1",
                plain: plain ? spans : [],
                synced: plain ? [] : spans,
              },
            },
            "track-2": {
              status: "Available",
              synced_lyrics: "[00:00]Second track without meanings",
            },
          }),
        );
      }, plain);
      await page.getByRole("button", { name: "Play First Light" }).click();
      await page.getByRole("button", { name: "Pause", exact: true }).click();
      await page.getByRole("button", { name: "Lyrics", exact: true }).click();
      const panel = page.getByRole("region", { name: "Track lyrics", exact: true });
      const rubyToggle = panel.getByRole("checkbox", { name: "Furigana" });
      const meaningsToggle = panel.getByRole("checkbox", { name: "Meanings", exact: true });
      await expect(meaningsToggle).toBeDisabled();
      await expect(meaningsToggle).not.toBeChecked();
      await rubyToggle.tap();
      await expect(meaningsToggle).toBeEnabled();
      await expect(panel.locator("[data-lyric-meaning]")).toHaveCount(0);
      await meaningsToggle.focus();
      await page.keyboard.press("Space");
      await expect(meaningsToggle).toBeChecked();
      await expect(page.getByRole("button", { name: "Play", exact: true })).toBeEnabled();
      await expect(panel.locator("[data-lyric-meaning]")).toHaveCount(80);
      await expect(panel.locator("[data-lyric-meaning]").first()).toHaveText("to eat / …");
      const first = panel.locator('[data-lyric-index="0"]');
      await expect(first.locator("ruby").nth(2).locator("[data-lyric-meaning]")).toHaveCount(0);
      await expect(first.locator("ruby").nth(2)).toHaveAttribute("title", /No JMdict match/);
      await expect(first.locator("ruby").nth(3)).toHaveAttribute("title", /unavailable/);
      await expect(first.locator("ruby").first()).toHaveAttribute(
        "title",
        /食べる.*not a lyric translation.*another sense/,
      );
      await expect(
        panel.getByTitle("Automatic dictionary senses, not lyric translation"),
      ).toBeVisible();
      await expect(panel.getByRole("link", { name: "JMdict / EDRDG" })).toHaveAttribute(
        "href",
        "https://www.edrdg.org/wiki/index.php/JMdict-EDICT_Dictionary_Project",
      );
      const layout = await first
        .locator("ruby")
        .first()
        .evaluate((element) => {
          const meaning = element.querySelector("[data-lyric-meaning]").getBoundingClientRect();
          const reading = element.querySelector("[data-lyric-reading]").getBoundingClientRect();
          const range = document.createRange();
          range.selectNode(element.firstChild);
          const base = range.getBoundingClientRect();
          const panel = document.querySelector("#player-lyrics");
          const scroll = panel.querySelector("[data-lyrics-scroll]");
          return {
            above: meaning.top < reading.top && reading.top < base.top,
            stacked: meaning.bottom <= reading.top + 0.5,
            meaningTiny: meaning.height < reading.height * 0.8,
            meaningSmall: meaning.height < base.height,
            readingSmall: reading.height < base.height,
            viewport: scroll.clientHeight,
            noOverflow: document.documentElement.scrollWidth <= innerWidth,
          };
        });
      expect(layout.above).toBe(true);
      expect(layout.stacked).toBe(true);
      expect(layout.meaningTiny).toBe(true);
      expect(layout.meaningSmall).toBe(true);
      expect(layout.readingSmall).toBe(true);
      expect(layout.viewport).toBeGreaterThan(40);
      expect(layout.noOverflow).toBe(true);
      expect(
        await first.evaluate((element) =>
          [...element.childNodes]
            .map((node) =>
              node.nodeName === "RUBY" ? node.firstChild.textContent : node.textContent,
            )
            .join("")
            .trim(),
        ),
      ).toBe("😀食べた！ 海 かな 太郎 歌 0");
      const position = page.getByRole("slider", { name: "Playback position" });
      await position.fill("16");
      const current = panel.locator('[aria-current="true"]').last();
      await expect(current).toBeInViewport();
      await meaningsToggle.tap();
      await expect(panel.locator("[data-lyric-meaning]")).toHaveCount(0);
      await expect(panel.locator("ruby")).toHaveCount(160);
      await expect(current).toBeInViewport();
      await meaningsToggle.tap();
      await rubyToggle.tap();
      await expect(meaningsToggle).toBeDisabled();
      await expect(panel.locator("ruby")).toHaveCount(0);
      await expect(current).toBeInViewport();
      await rubyToggle.tap();
      await expect(panel.locator("[data-lyric-meaning]")).toHaveCount(80);
      await position.fill("0");
      await expect(first).toBeInViewport();
      await page.getByRole("button", { name: "Next track" }).click();
      await expect(panel).toContainText("Second track without meanings");
      await expect(panel.locator("[data-lyric-meaning]")).toHaveCount(0);
      await expect(meaningsToggle).toHaveCount(0);
      await expect(page.getByRole("button", { name: "Next track" })).toBeInViewport();
    });
  }
});

test("lazy furigana upgrades arrive during the same playback without hiding cached lyrics", async ({
  page,
}) => {
  await page.evaluate(() => {
    const original = {
      status: "Available",
      synced_lyrics: "[00:00]海の歌",
      retry_after_seconds: 5,
    };
    localStorage.setItem(
      "iroh-fm-e2e-lyrics",
      JSON.stringify({
        "track-1": [
          original,
          {
            ...original,
            retry_after_seconds: null,
            annotated_lyrics: {
              version: "test-v1",
              plain: [],
              synced: [{ start: 7, end: 8, reading: "うみ" }],
            },
          },
        ],
      }),
    );
  });
  await page.getByRole("button", { name: "Play First Light" }).click();
  await page.getByRole("button", { name: "Lyrics", exact: true }).click();
  const panel = page.getByRole("region", { name: "Track lyrics", exact: true });
  await expect(panel.locator('[data-lyric-index="0"]')).toHaveText("海の歌");
  const toggle = panel.getByRole("checkbox", { name: "Furigana" });
  await expect(toggle).toBeDisabled();
  await expect(toggle).toBeEnabled({ timeout: 10_000 });
  await toggle.check();
  await expect(panel.locator("rt")).toHaveText("うみ");
  expect(await lyricsCalls(page)).toEqual(["track-1", "track-1"]);
  await expect(page.getByRole("button", { name: "Pause", exact: true })).toBeEnabled();
});

test("annotation retry exhaustion keeps original lyrics and allows a manual same-track upgrade", async ({
  page,
}) => {
  await page.evaluate(() => {
    localStorage.setItem(
      "iroh-fm-e2e-lyrics",
      JSON.stringify({
        "track-1": { status: "Available", synced_lyrics: "[00:00]海", retry_after_seconds: 5 },
      }),
    );
  });
  await page.clock.install();
  await page.getByRole("button", { name: "Play First Light" }).click();
  await page.getByRole("button", { name: "Pause", exact: true }).click();
  await page.getByRole("button", { name: "Lyrics", exact: true }).click();
  const panel = page.getByRole("region", { name: "Track lyrics", exact: true });
  for (let attempt = 1; attempt < 8; attempt++) {
    await page.clock.fastForward(5000);
    await expect.poll(async () => (await lyricsCalls(page)).length).toBe(attempt + 1);
  }
  await expect(panel).toContainText("Automatic retries paused");
  await expect(panel.locator('[data-lyric-index="0"]')).toHaveText("海");
  await page.clock.fastForward(60_000);
  expect((await lyricsCalls(page)).length).toBe(8);
  await page.evaluate(() => {
    localStorage.setItem(
      "iroh-fm-e2e-lyrics",
      JSON.stringify({
        "track-1": {
          status: "Available",
          synced_lyrics: "[00:00]海",
          annotated_lyrics: {
            version: "test-v1",
            plain: [],
            synced: [{ start: 7, end: 8, reading: "うみ" }],
          },
        },
      }),
    );
  });
  await panel.getByRole("button", { name: "Retry lyrics" }).click();
  await panel.getByRole("checkbox", { name: "Furigana" }).check();
  await expect(panel.locator("rt")).toHaveText("うみ");
  await expect(panel.getByRole("button", { name: "Retry lyrics" })).toHaveCount(0);
});

test("lyrics discard stale track responses and label plain scrolling as estimated", async ({
  page,
}) => {
  await page.evaluate(() => {
    localStorage.setItem(
      "iroh-fm-e2e-lyrics",
      JSON.stringify({
        "track-1": { status: "Available", synced_lyrics: "[00:00]STALE LYRICS", delay: 1200 },
        "track-2": { status: "Available", plain_lyrics: "海の歌\n日本語のまま\n最後の行" },
        "track-3": { error: "unknown request GetTrackLyrics" },
      }),
    );
  });
  await page.getByRole("button", { name: "Play First Light" }).click();
  await page.getByRole("button", { name: "Lyrics", exact: true }).click();
  await expect.poll(() => lyricsCalls(page)).toEqual(["track-1"]);
  await page.getByRole("button", { name: "Next track" }).click();
  const panel = page.getByRole("region", { name: "Track lyrics", exact: true });
  await expect(panel.locator("#player-lyrics-description")).toHaveText("Nebula Drift");
  await expect(panel).toContainText(
    "Estimated scrolling · plain text, duration-based approximation",
  );
  await expect(panel).toContainText("日本語のまま");
  await expect(page.getByRole("button", { name: "Pause", exact: true })).toBeEnabled();
  await page.getByRole("button", { name: "Pause", exact: true }).click();
  await page.getByRole("slider", { name: "Playback position" }).fill("10");
  await expect(panel.locator('[data-lyric-index="1"]')).toHaveAttribute("aria-current", "true");
  await page.waitForTimeout(1300);
  await expect(panel).not.toContainText("STALE LYRICS");
  await page.getByRole("button", { name: "Next track" }).click();
  await expect(panel).toContainText("Lyrics unavailable. The server may not support lyrics");
  await expect(panel.locator("[data-lyric-index]")).toHaveCount(0);
  expect(await lyricsCalls(page)).toEqual(["track-1", "track-2", "track-3"]);
});

for (const [status, message] of [
  ["NotFound", "No lyrics found for this track."],
  ["Instrumental", "Instrumental track. No sung lyrics."],
  ["Unavailable", "Lyrics temporarily unavailable."],
]) {
  test(`lyrics show ${status} distinctly`, async ({ page }) => {
    await page.evaluate((status) => {
      localStorage.setItem("iroh-fm-e2e-lyrics", JSON.stringify({ "track-1": { status } }));
    }, status);
    await page.getByRole("button", { name: "Play First Light" }).click();
    await page.getByRole("button", { name: "Lyrics", exact: true }).click();
    await expect(page.getByRole("region", { name: "Track lyrics", exact: true })).toContainText(
      message,
    );
  });
}

test("lyrics poll Pending using the server retry hint, not on every toggle", async ({ page }) => {
  await page.evaluate(() => {
    localStorage.setItem(
      "iroh-fm-e2e-lyrics",
      JSON.stringify({
        "track-1": [
          { status: "Pending", retry_after_seconds: 7 },
          { status: "Available", synced_lyrics: "[00:00]Ready lyrics" },
        ],
      }),
    );
  });
  await page.clock.install();
  await page.getByRole("button", { name: "Play First Light" }).click();
  await expect(page.getByRole("button", { name: "Pause", exact: true })).toBeEnabled();
  await page.getByRole("button", { name: "Pause", exact: true }).click();
  const toggle = page.getByRole("button", { name: "Lyrics", exact: true });
  await toggle.click();
  await expect(page.getByRole("region", { name: "Track lyrics", exact: true })).toContainText(
    "Looking for lyrics…",
  );
  await toggle.click();
  await toggle.click();
  expect(await lyricsCalls(page)).toEqual(["track-1"]);
  await page.clock.fastForward(6000);
  expect(await lyricsCalls(page)).toEqual(["track-1"]);
  await page.clock.fastForward(1000);
  await expect(page.getByRole("region", { name: "Track lyrics", exact: true })).toContainText(
    "Ready lyrics",
  );
  expect(await lyricsCalls(page)).toEqual(["track-1", "track-1"]);
});

test("lyrics requests stop when disconnecting or unmounting the player", async ({ page }) => {
  await page.evaluate(() => {
    localStorage.setItem(
      "iroh-fm-e2e-lyrics",
      JSON.stringify({
        "track-1": { status: "Pending", retry_after_seconds: 5 },
      }),
    );
  });
  await page.clock.install();
  await page.getByRole("button", { name: "Play First Light" }).click();
  await expect.poll(() => lyricsCalls(page)).toEqual(["track-1"]);
  await page.getByRole("link", { name: "Connection settings" }).click();
  await page.getByLabel("Server endpoint ID").fill("e2e-new-server");
  await page.getByLabel("Relay URLs").fill("https://relay.example");
  await page.getByRole("button", { name: "SAVE & RECONNECT" }).click();
  await expect(page.getByRole("row")).toHaveCount(3);
  await page.clock.fastForward(10_000);
  expect(await lyricsCalls(page)).toEqual(["track-1"]);
});

async function lyricsCalls(page) {
  return page.evaluate(() => JSON.parse(localStorage.getItem("iroh-fm-e2e-lyrics-calls") ?? "[]"));
}

/** @param {import('@playwright/test').Locator} album */
async function albumCenterOffset(album) {
  return album.evaluate((element) => {
    const viewport = element.closest("[data-virtual-viewport]");
    if (!(viewport instanceof HTMLElement)) throw new Error("Album viewport not found");
    const viewportRect = viewport.getBoundingClientRect();
    const albumRect = element.getBoundingClientRect();
    return Math.abs(
      albumRect.top + albumRect.height / 2 - (viewportRect.top + viewportRect.height / 2),
    );
  });
}

/** @param {import('@playwright/test').Locator} viewport */
async function distanceFromBottom(viewport) {
  return viewport.evaluate(
    (element) => element.scrollHeight - element.clientHeight - element.scrollTop,
  );
}

/** @param {import('@playwright/test').Locator} viewport */
async function finalVirtualRowOverflow(viewport) {
  return viewport.evaluate((element) => {
    const renderedRows = element.firstElementChild?.firstElementChild;
    const finalRow = renderedRows?.lastElementChild;
    if (!(finalRow instanceof HTMLElement)) return Number.POSITIVE_INFINITY;
    return finalRow.getBoundingClientRect().bottom - element.getBoundingClientRect().bottom;
  });
}

/** @param {import('@playwright/test').Locator} viewport */
async function outwardTouchMovePrevented(viewport) {
  return viewport.evaluate((element) => {
    const touch = (identifier, clientY) =>
      new Touch({ identifier, target: element, clientX: 20, clientY });
    const start = touch(1, 200);
    element.dispatchEvent(
      new TouchEvent("touchstart", {
        bubbles: true,
        cancelable: true,
        touches: [start],
        changedTouches: [start],
      }),
    );
    const moved = touch(1, 100);
    const accepted = element.dispatchEvent(
      new TouchEvent("touchmove", {
        bubbles: true,
        cancelable: true,
        touches: [moved],
        changedTouches: [moved],
      }),
    );
    element.dispatchEvent(
      new TouchEvent("touchend", {
        bubbles: true,
        cancelable: true,
        touches: [],
        changedTouches: [moved],
      }),
    );
    return !accepted;
  });
}

/**
 * @param {import('@playwright/test').Locator} viewport
 * @param {number} albumCount
 */
async function uniformVirtualStrideError(viewport, albumCount) {
  return viewport.evaluate((element, count) => {
    const rows = element.querySelectorAll("[data-virtual-index]");
    const first = rows[0];
    const second = rows[1];
    const spacer = element.firstElementChild;
    const group = spacer?.firstElementChild;
    if (!(first instanceof HTMLElement) || !(second instanceof HTMLElement) || !group || !spacer)
      return Number.POSITIVE_INFINITY;
    const columnsLabel = element.closest("section")?.querySelector('[title$="album columns"]');
    const columns = Number.parseInt(columnsLabel?.getAttribute("title") ?? "", 10);
    const firstIndex = Number(first.dataset.virtualIndex);
    const stride = second.getBoundingClientRect().top - first.getBoundingClientRect().top;
    const transform = new DOMMatrixReadOnly(getComputedStyle(group).transform).m42;
    const padding = transform - firstIndex * stride;
    const expectedHeight = padding * 2 + Math.ceil(count / columns) * stride;
    return Math.abs(spacer.getBoundingClientRect().height - expectedHeight);
  }, albumCount);
}
