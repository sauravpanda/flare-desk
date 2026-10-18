import { build } from "vite";
import { copyFile, mkdir } from "node:fs/promises";
await build({
  mode: "extension",
  base: "./",
  build: { outDir: "dist-extension", emptyOutDir: true },
});
await mkdir("dist-extension/icons", { recursive: true });
for (const file of ["manifest.json", "background.js"]) {
  await copyFile(`extension/${file}`, `dist-extension/${file}`);
}
await copyFile("src-tauri/icons/32x32.png", "dist-extension/icons/32.png");
await copyFile("src-tauri/icons/128x128.png", "dist-extension/icons/128.png");
console.log(
  "Load dist-extension as an unpacked extension in chrome://extensions.",
);
