import type { Channel } from "@tauri-apps/api/core";

import { connectDesktop } from "./desktop.js";

import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { expect, test } from "bun:test";

const queue = ["First Light", "Nebula Drift"].map((title, index) => ({
  id: `track-${index}`,
  title,
  artist: "Aurora Unit",
  album: "Test Signals",
  cover_art_id: "cover-1",
  duration_seconds: 120,
}));

test("Desktop sends only the requested queue item's metadata when MPRIS is available", async () => {
  const previousWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "window", { value: { crypto }, configurable: true });
  const commandSent = Promise.withResolvers<unknown>();
  let onMetadata: Channel<number> | undefined;
  let mpris = false;
  try {
    mockIPC((command, args) => {
      if (command === "desktop_connect") return { handle: 1, mpris };
      if (command === "desktop_play") {
        const play = args as { queue: string[]; onMetadata?: Channel<number> };
        expect(play.queue).toEqual(["track-0", "track-1"]);
        onMetadata = play.onMetadata;
      }
      if (command === "desktop_player_command") commandSent.resolve(args);
    });

    const legacy = await connectDesktop({});
    await legacy.playNative(queue[0]!, queue);
    expect(onMetadata).toBeUndefined();

    mpris = true;
    const client = await connectDesktop({});
    await client.playNative(queue[0]!, queue);
    onMetadata!.onmessage(1);
    expect(await commandSent.promise).toEqual({
      handle: 1,
      command: "metadata",
      payload: queue[1],
    });
  } finally {
    clearMocks();
    if (previousWindow) Object.defineProperty(globalThis, "window", previousWindow);
    else Reflect.deleteProperty(globalThis, "window");
  }
});

test("Desktop keeps one MPRIS command channel for the selected server output", async () => {
  const previousWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "window", { value: { crypto }, configurable: true });
  const updates: Array<{ onCommand?: Channel<string>; track?: unknown; playback: unknown }> = [];
  const commands: unknown[] = [];
  try {
    mockIPC((command, args) => {
      if (command === "desktop_connect") return { handle: 7, serverMpris: true };
      if (command === "desktop_sync_server_playback")
        updates.push(args as (typeof updates)[number]);
    });
    const client = await connectDesktop({});
    const playback = {
      track_id: queue[0]!.id,
      playing: true,
      position: 5,
      duration: 120,
      volume: 0.25,
      repeat: false,
      shuffle: false,
      error: null,
    };
    const output = {
      playback,
      track: queue[0]!,
      seeked: false,
      onCommand: (command: unknown) => commands.push(command),
    };
    await client.syncServerPlayback(output);
    await client.syncServerPlayback({ ...output, playback: { ...playback, position: 6 } });
    expect(updates[0]).toMatchObject({ handle: 7, playback, track: queue[0] });
    expect(updates[1]!.onCommand).toBeUndefined();
    updates[0]!.onCommand!.onmessage("Next");
    await client.syncServerPlayback(null);
    expect(updates[2]!.playback).toBeNull();
    updates[0]!.onCommand!.onmessage("Stop");
    expect(commands).toEqual(["Next"]);
  } finally {
    clearMocks();
    if (previousWindow) Object.defineProperty(globalThis, "window", previousWindow);
    else Reflect.deleteProperty(globalThis, "window");
  }
});
