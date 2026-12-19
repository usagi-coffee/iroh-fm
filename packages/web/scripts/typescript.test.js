import assert from "node:assert/strict";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { API } from "typescript/sync";

test("SvelteKit can read the web configuration through the synchronous TypeScript API", () => {
  const api = new API();
  try {
    const { config, error } = api.readConfigFile(
      fileURLToPath(new URL("../jsconfig.json", import.meta.url)),
    );
    assert.equal(error, undefined);
    assert.equal(config.extends, "$app/tsconfig");
  } finally {
    api.close();
  }
});
