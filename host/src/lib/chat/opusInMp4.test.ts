import { expect, it } from "vitest";
import { opusMp4ToOgg } from "./opusInMp4";

const u32 = (value: number) => [value >>> 24, value >> 16 & 255, value >> 8 & 255, value & 255];
const box = (type: string, ...content: number[][]) => {
  const body = content.flat();
  return [...u32(8 + body.length), ...new TextEncoder().encode(type), ...body];
};
// A 20 ms stereo packet starts with 0xfc (RFC 6716).
const packet = (size: number, fill: number) => [0xfc, ...Array<number>(size - 1).fill(fill)];

async function ogg(mp4: number[]) {
  const blob = opusMp4ToOgg(Uint8Array.from(mp4));
  if (!blob) return undefined;
  expect(blob.type).toBe("audio/ogg");
  const bytes = new Uint8Array(await blob.arrayBuffer());
  const view = new DataView(bytes.buffer);
  const pages = [];
  for (let at = 0; at < bytes.length;) {
    expect(new TextDecoder().decode(bytes.subarray(at, at + 4))).toBe("OggS");
    const lacing = [...bytes.subarray(at + 27, at + 27 + bytes[at + 26])];
    let from = at + 27 + lacing.length;
    const packets: number[][] = [[]];
    for (const length of lacing) {
      packets[packets.length - 1].push(...bytes.subarray(from, from += length));
      if (length < 255) packets.push([]);
    }
    pages.push({ flags: bytes[at + 5], samples: Number(view.getBigUint64(at + 6, true)), packets: packets.slice(0, -1) });
    at = from;
  }
  return pages;
}

it("reads packets that share a default size and declare no offsets (GStreamer 1.20)", async () => {
  const packets = [packet(80, 1), packet(80, 2), packet(80, 3)];
  const run = (flags: number, ...rest: number[]) => box("trun", u32(flags), u32(1), rest);
  const pages = await ogg([
    ...box("ftyp", [0]),
    ...box("moof", box("traf",
      box("tfhd", u32(0x38), u32(1), u32(960), u32(80), u32(0)),
      run(0x101, ...u32(100), ...u32(960)), run(0x100, ...u32(960)), run(0))),
    ...box("mdat", ...packets),
  ]);
  expect(pages?.[0].packets[0].slice(0, 12)).toEqual([...new TextEncoder().encode("OpusHead"), 1, 2, 0x38, 0x01]);
  expect(pages?.slice(2)).toEqual([{ flags: 4, samples: 3 * 960, packets }]);
});

it("ignores a repeated fragment header and a packet that is cut short (GStreamer 1.24)", async () => {
  const packets = [packet(3, 1), packet(300, 2)];
  const moof = (...sizes: number[]) => box("moof", box("traf",
    box("tfhd", u32(0), u32(1)),
    box("trun", u32(0x701), u32(sizes.length), u32(100), sizes.flatMap(size => [...u32(960), ...u32(size), ...u32(0)]))));
  const pages = await ogg([
    ...moof(3, 300), ...moof(3, 300), ...box("mdat", ...packets),
    ...moof(80, 80), ...box("mdat", packet(80, 3), packet(80, 4)).slice(0, -1),
  ]);
  expect(pages?.slice(2)).toEqual([{ flags: 4, samples: 3 * 960, packets: [...packets, packet(80, 3)] }]);
});

it("leaves a recording alone that is not fragmented MP4", async () => {
  expect(await ogg([...box("ftyp", [0]), ...box("mdat", packet(80, 1))])).toBeUndefined();
  expect(await ogg([97, 98, 99])).toBeUndefined();
});
