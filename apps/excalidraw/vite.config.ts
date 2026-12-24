import { readFileSync } from "node:fs";
import { defineConfig, type Plugin } from "vite";
import { viteSingleFile } from "vite-plugin-singlefile";

// Excalidraw loads its fonts from the internet, which the surface sandbox blocks.
// Only Excalifont, the default hand-drawn font, is embedded. Its license is in
// licenses/ and is part of THIRD-PARTY-NOTICES.txt.
function embedExcalifont(): Plugin {
  const fonts = new URL("./node_modules/@excalidraw/excalidraw/dist/prod/", import.meta.url);
  let embedded = 0;
  return {
    name: "embed-excalifont",
    apply: "build",
    transform(code, id) {
      if (!id.includes("@excalidraw/excalidraw/dist/prod/")) return null;
      const result = code.replace(/"(\.\/fonts\/Excalifont\/[^"]+\.woff2)"/g, (_, path: string) => {
        embedded += 1;
        return `"data:font/woff2;base64,${readFileSync(new URL(path, fonts)).toString("base64")}"`;
      });
      return result === code ? null : { code: result, map: null };
    },
    buildEnd(error) {
      if (!error && embedded === 0) throw new Error("Excalidraw no longer references Excalifont as expected");
    },
  };
}

export default defineConfig({
  plugins: [embedExcalifont(), viteSingleFile()],
  build: {
    outDir: "dist/ui",
    emptyOutDir: true,
    assetsInlineLimit: Number.MAX_SAFE_INTEGER,
    target: "es2022",
  },
});
