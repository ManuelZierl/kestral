// WebKitGTK records intact Opus packets into MP4 files that decoders misread.
// GStreamer 1.20 omits where each packet starts, so FFmpeg decodes box headers
// as sound, and 1.24 repeats the last fragment header. Moving the packets into
// Ogg avoids every defect of the container.

const PACKETS_PER_PAGE = 40; // At most 6 segments each, of 255 in a page.
const PRE_SKIP = 312; // The delay of libopus, which GStreamer encodes with.

interface Box { type: string; body: DataView }

function* boxes(data: DataView): Generator<Box> {
  for (let at = 0; at + 8 <= data.byteLength;) {
    const size = data.getUint32(at);
    if (size < 8) return;
    const type = String.fromCharCode(...[4, 5, 6, 7].map(i => data.getUint8(at + i)));
    // The last box can be cut short.
    const end = Math.min(at + size, data.byteLength);
    yield { type, body: new DataView(data.buffer, data.byteOffset + at + 8, end - at - 8) };
    at = end;
  }
}

/** Packet sizes one fragment header (`moof`) declares, in order. */
function packetSizes(moof: DataView): number[] {
  const sizes: number[] = [];
  for (const { type, body: traf } of boxes(moof)) {
    if (type !== "traf") continue;
    let defaultSize = 0;
    for (const { type, body } of boxes(traf)) {
      const flags = type === "tfhd" || type === "trun" ? body.getUint32(0) & 0xffffff : 0;
      if (type === "tfhd" && flags & 0x10) {
        defaultSize = body.getUint32(8 + (flags & 0x1 ? 8 : 0) + (flags & 0x2 ? 4 : 0) + (flags & 0x8 ? 4 : 0));
      } else if (type === "trun") {
        const fields = [0x100, 0x200, 0x400, 0x800].filter(field => flags & field);
        const first = 8 + (flags & 0x1 ? 4 : 0) + (flags & 0x4 ? 4 : 0) + 4 * fields.indexOf(0x200);
        for (let i = 0; i < body.getUint32(4); i += 1) {
          sizes.push(flags & 0x200 ? body.getUint32(first + i * 4 * fields.length) : defaultSize);
        }
      }
    }
  }
  return sizes;
}

function opusPackets(mp4: Uint8Array): Uint8Array[] {
  const packets: Uint8Array[] = [];
  let sizes: number[] = [];
  for (const { type, body } of boxes(new DataView(mp4.buffer, mp4.byteOffset, mp4.byteLength))) {
    if (type === "moof") sizes = packetSizes(body); // Replaces a repeated header.
    if (type !== "mdat") continue;
    let at = 0;
    for (const size of sizes) {
      if (size === 0 || at + size > body.byteLength) break;
      packets.push(new Uint8Array(body.buffer, body.byteOffset + at, size));
      at += size;
    }
    sizes = [];
  }
  return packets;
}

/** Length in 48 kHz samples (RFC 6716, section 3.1). */
function packetSamples(packet: Uint8Array): number {
  const config = packet[0] >> 3;
  const frame = config >= 16 ? 120 << (config & 3)
    : config >= 12 ? 480 << (config & 1)
      : [480, 960, 1920, 2880][config & 3];
  const code = packet[0] & 3;
  return frame * (code === 0 ? 1 : code === 3 ? packet[1] & 63 : 2);
}

function checksum(page: Uint8Array): number {
  let crc = 0;
  for (const byte of page) {
    crc ^= byte << 24;
    for (let bit = 0; bit < 8; bit += 1) crc = crc & 0x80000000 ? (crc << 1) ^ 0x04c11db7 : crc << 1;
  }
  return crc >>> 0;
}

/** One Ogg page (RFC 3533) of whole packets. */
function oggPage(packets: Uint8Array[], number: number, samples: number, flags: number): Uint8Array {
  const segments = packets.flatMap(({ length }) => [...Array<number>(Math.floor(length / 255)).fill(255), length % 255]);
  const header = new Uint8Array(27 + segments.length);
  const view = new DataView(header.buffer);
  header.set(new TextEncoder().encode("OggS"));
  header[5] = flags;
  view.setBigUint64(6, BigInt(samples), true);
  view.setUint32(14, 1, true);
  view.setUint32(18, number, true);
  header[26] = segments.length;
  header.set(segments, 27);
  const page = Uint8Array.from([header, ...packets].flatMap(part => [...part]));
  new DataView(page.buffer).setUint32(22, checksum(page), true);
  return page;
}

/** The recording as Ogg Opus, or undefined when it is not fragmented MP4. */
export function opusMp4ToOgg(mp4: Uint8Array): Blob | undefined {
  const packets = opusPackets(mp4);
  if (!packets.length) return undefined;
  const text = new TextEncoder();
  // Version 1, stereo flag of the first packet, pre-skip, 48 kHz, no gain.
  const head = Uint8Array.from([...text.encode("OpusHead"), 1, packets[0][0] & 4 ? 2 : 1,
    PRE_SKIP & 255, PRE_SKIP >> 8, 0x80, 0xbb, 0, 0, 0, 0, 0]);
  const tags = Uint8Array.from([...text.encode("OpusTags"), 7, 0, 0, 0, ...text.encode("Kestral"), 0, 0, 0, 0]);
  const pages = [oggPage([head], 0, 0, 2), oggPage([tags], 1, 0, 0)];
  let samples = 0;
  for (let at = 0; at < packets.length; at += PACKETS_PER_PAGE) {
    const group = packets.slice(at, at + PACKETS_PER_PAGE);
    samples += group.reduce((sum, packet) => sum + packetSamples(packet), 0);
    pages.push(oggPage(group, pages.length, samples, at + PACKETS_PER_PAGE >= packets.length ? 4 : 0));
  }
  return new Blob(pages as BlobPart[], { type: "audio/ogg" });
}
