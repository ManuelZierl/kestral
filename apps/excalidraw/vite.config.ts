import { readFileSync } from "node:fs";
import { defineConfig, type Plugin } from "vite";
import { viteSingleFile } from "vite-plugin-singlefile";

// Excalidraw loads its fonts from the internet, which the surface sandbox blocks.
// The fonts behind its hand-drawn, normal and code buttons are embedded. Their
// licenses are in licenses/ and are part of THIRD-PARTY-NOTICES.txt.
const embeddedFonts = ["Excalifont", "Nunito", "ComicShanns"];

function embedFonts(): Plugin {
  const packageDirectory = new URL("./node_modules/@excalidraw/excalidraw/dist/prod/", import.meta.url);
  const reference = new RegExp(`"(\\./fonts/(${embeddedFonts.join("|")})/[^"]+\\.woff2)"`, "g");
  const found = new Set<string>();
  return {
    name: "embed-fonts",
    apply: "build",
    transform(code, id) {
      if (!id.includes("@excalidraw/excalidraw/dist/prod/")) return null;
      const result = code.replace(reference, (_, path: string, font: string) => {
        found.add(font);
        return `"data:font/woff2;base64,${readFileSync(new URL(path, packageDirectory)).toString("base64")}"`;
      });
      return result === code ? null : { code: result, map: null };
    },
    buildEnd(error) {
      const missing = embeddedFonts.filter((font) => !found.has(font));
      if (!error && missing.length > 0) {
        throw new Error(`Excalidraw no longer references these fonts as expected: ${missing.join(", ")}`);
      }
    },
  };
}

export default defineConfig({
  plugins: [embedFonts(), viteSingleFile()],
  build: {
    outDir: "dist/ui",
    emptyOutDir: true,
    assetsInlineLimit: Number.MAX_SAFE_INTEGER,
    target: "es2022",
  },
});
