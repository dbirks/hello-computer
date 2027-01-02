import { defineConfig } from "vite";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));

export default defineConfig({
  clearScreen: false,
  build: {
    target: "es2022",
    rollupOptions: {
      input: {
        pill: resolve(root, "pill.html"),
        overlay: resolve(root, "overlay.html"),
        debug: resolve(root, "debug.html"),
      },
    },
  },
});