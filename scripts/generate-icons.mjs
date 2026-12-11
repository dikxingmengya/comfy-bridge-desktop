// 纯 Node 生成项目图标，避免引入二进制素材或额外图像依赖。
import { deflateSync } from "node:zlib";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const iconDir = join(here, "..", "src-tauri", "icons");
mkdirSync(iconDir, { recursive: true });

const crcTable = new Uint32Array(256).map((_, index) => {
  let value = index;
  for (let bit = 0; bit < 8; bit += 1) {
    value = value & 1 ? 0xedb88320 ^ (value >>> 1) : value >>> 1;
  }
  return value >>> 0;
});

function crc32(buffer) {
  let crc = 0xffffffff;
  for (const byte of buffer) crc = crcTable[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
  const typeBytes = Buffer.from(type, "ascii");
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length, 0);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([typeBytes, data])), 0);
  return Buffer.concat([length, typeBytes, data, crc]);
}

function png(width, height, rgba) {
  const header = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = 6;
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;
  const raw = Buffer.alloc((width * 4 + 1) * height);
  for (let y = 0; y < height; y += 1) {
    raw[y * (width * 4 + 1)] = 0;
    rgba.copy(
      raw,
      y * (width * 4 + 1) + 1,
      y * width * 4,
      (y + 1) * width * 4,
    );
  }
  return Buffer.concat([
    header,
    chunk("IHDR", ihdr),
    chunk("IDAT", deflateSync(raw, { level: 9 })),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

function clamp01(value) {
  return Math.max(0, Math.min(1, value));
}

function smoothstep(edge0, edge1, value) {
  const t = clamp01((value - edge0) / (edge1 - edge0));
  return t * t * (3 - 2 * t);
}

function sdRoundRect(x, y, cx, cy, halfW, halfH, radius) {
  const qx = Math.abs(x - cx) - (halfW - radius);
  const qy = Math.abs(y - cy) - (halfH - radius);
  return (
    Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) +
    Math.min(Math.max(qx, qy), 0) -
    radius
  );
}

function sdSegment(x, y, ax, ay, bx, by) {
  const vx = bx - ax;
  const vy = by - ay;
  const wx = x - ax;
  const wy = y - ay;
  const t = clamp01((wx * vx + wy * vy) / (vx * vx + vy * vy));
  return Math.hypot(wx - vx * t, wy - vy * t);
}

function bezierPoint(t, p0, p1, p2) {
  const mt = 1 - t;
  return {
    x: mt * mt * p0.x + 2 * mt * t * p1.x + t * t * p2.x,
    y: mt * mt * p0.y + 2 * mt * t * p1.y + t * t * p2.y,
  };
}

function sdArch(x, y) {
  const p0 = { x: 0.18, y: 0.64 };
  const p1 = { x: 0.5, y: 0.18 };
  const p2 = { x: 0.82, y: 0.64 };
  let best = Infinity;
  let prev = p0;
  for (let index = 1; index <= 24; index += 1) {
    const point = bezierPoint(index / 24, p0, p1, p2);
    best = Math.min(best, sdSegment(x, y, prev.x, prev.y, point.x, point.y));
    prev = point;
  }
  return best;
}

function render(size) {
  const rgba = Buffer.alloc(size * size * 4);
  const s = size;
  for (let py = 0; py < s; py += 1) {
    for (let px = 0; px < s; px += 1) {
      const x = (px + 0.5) / s;
      const y = (py + 0.5) / s;
      const outer = sdRoundRect(x, y, 0.5, 0.5, 0.46, 0.46, 0.19);
      const bgMask = 1 - smoothstep(-0.004, 0.004, outer);
      if (bgMask <= 0) continue;

      const inner = sdRoundRect(x, y, 0.5, 0.5, 0.425, 0.425, 0.17);
      const borderMask = bgMask * (1 - smoothstep(-0.008, 0.008, inner));
      const gradient = clamp01((x * 0.4 + (1 - y) * 0.8) * 0.8);
      let r = Math.round(10 + gradient * 9);
      let g = Math.round(20 + gradient * 20);
      let b = Math.round(28 + gradient * 22);

      const arch = sdArch(x, y);
      const deck = sdSegment(x, y, 0.18, 0.66, 0.82, 0.66);
      const pillarA = sdSegment(x, y, 0.31, 0.63, 0.31, 0.8);
      const pillarB = sdSegment(x, y, 0.69, 0.63, 0.69, 0.8);
      const stroke = Math.min(arch, deck, pillarA, pillarB);
      const tealMask = 1 - smoothstep(0.009, 0.018, stroke);
      const glowMask = (1 - smoothstep(0.02, 0.07, stroke)) * 0.22;
      const edgeMask = borderMask * 0.85;

      const tr = 85;
      const tg = 199;
      const tb = 165;
      r = Math.round(r * (1 - tealMask) + tr * tealMask + tr * glowMask);
      g = Math.round(g * (1 - tealMask) + tg * tealMask + tg * glowMask);
      b = Math.round(b * (1 - tealMask) + tb * tealMask + tb * glowMask);
      r = Math.round(r * (1 - edgeMask) + tr * edgeMask);
      g = Math.round(g * (1 - edgeMask) + tg * edgeMask);
      b = Math.round(b * (1 - edgeMask) + tb * edgeMask);

      const offset = (py * s + px) * 4;
      rgba[offset] = Math.min(255, r);
      rgba[offset + 1] = Math.min(255, g);
      rgba[offset + 2] = Math.min(255, b);
      rgba[offset + 3] = Math.round(255 * bgMask);
    }
  }
  return png(size, size, rgba);
}

function ico(frames) {
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(frames.length, 4);
  const entries = [];
  let offset = 6 + 16 * frames.length;
  for (const { size, data } of frames) {
    const entry = Buffer.alloc(16);
    entry[0] = size >= 256 ? 0 : size;
    entry[1] = size >= 256 ? 0 : size;
    entry[2] = 0;
    entry[3] = 0;
    entry.writeUInt16LE(1, 4);
    entry.writeUInt16LE(32, 6);
    entry.writeUInt32LE(data.length, 8);
    entry.writeUInt32LE(offset, 12);
    entries.push(entry);
    offset += data.length;
  }
  return Buffer.concat([header, ...entries, ...frames.map((frame) => frame.data)]);
}

const sizes = [16, 24, 32, 48, 64, 128, 256];
const frames = sizes.map((size) => ({ size, data: render(size) }));
writeFileSync(join(iconDir, "32x32.png"), frames.find((f) => f.size === 32).data);
writeFileSync(join(iconDir, "128x128.png"), frames.find((f) => f.size === 128).data);
writeFileSync(join(iconDir, "128x128@2x.png"), frames.find((f) => f.size === 256).data);
writeFileSync(join(iconDir, "icon.png"), render(512));
writeFileSync(join(iconDir, "icon.ico"), ico(frames));
console.log(`icons written to ${iconDir}`);
