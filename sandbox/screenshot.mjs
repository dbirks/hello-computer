import net from "node:net";
import { once } from "node:events";
import { deflateSync } from "node:zlib";

// A tiny RFB client avoids adding an image package to the sandbox image.
class Reader {
  constructor(socket) {
    this.chunks = [];
    this.size = 0;
    this.waiters = [];
    this.failure = null;
    socket.on("data", (chunk) => {
      this.chunks.push(chunk);
      this.size += chunk.length;
      this.pump();
    });
    socket.on("error", (error) => this.fail(error));
    socket.on("end", () => this.fail(new Error("VNC connection closed")));
  }

  read(length) {
    if (this.failure) return Promise.reject(this.failure);
    if (this.size >= length) return Promise.resolve(this.take(length));
    return new Promise((resolve, reject) => {
      this.waiters.push({ length, resolve, reject });
    });
  }

  pump() {
    while (this.waiters.length && this.size >= this.waiters[0].length) {
      const waiter = this.waiters.shift();
      waiter.resolve(this.take(waiter.length));
    }
  }

  take(length) {
    const result = Buffer.alloc(length);
    let offset = 0;
    while (offset < length) {
      const chunk = this.chunks[0];
      const count = Math.min(chunk.length, length - offset);
      chunk.copy(result, offset, 0, count);
      offset += count;
      if (count === chunk.length) this.chunks.shift();
      else this.chunks[0] = chunk.subarray(count);
    }
    this.size -= length;
    return result;
  }

  fail(error) {
    if (this.failure) return;
    this.failure = error;
    for (const waiter of this.waiters) waiter.reject(error);
    this.waiters = [];
  }
}

function crc32(data) {
  let crc = 0xffffffff;
  for (const byte of data) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit++) {
      crc = (crc >>> 1) ^ ((crc & 1) ? 0xedb88320 : 0);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const name = Buffer.from(type, "ascii");
  const result = Buffer.alloc(data.length + 12);
  result.writeUInt32BE(data.length, 0);
  name.copy(result, 4);
  data.copy(result, 8);
  result.writeUInt32BE(crc32(Buffer.concat([name, data])), data.length + 8);
  return result;
}

function encodePng(width, height, pixels) {
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header[8] = 8;
  header[9] = 6;
  const stride = width * 4 + 1;
  const scanlines = Buffer.alloc(stride * height);
  for (let row = 0; row < height; row++) {
    const start = row * stride;
    scanlines[start] = 0;
    pixels.copy(scanlines, start + 1, row * width * 4, (row + 1) * width * 4);
  }
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk("IHDR", header),
    pngChunk("IDAT", deflateSync(scanlines)),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

const socket = net.createConnection({ host: "127.0.0.1", port: 5900 });
const reader = new Reader(socket);
socket.setTimeout(15000, () => socket.destroy(new Error("VNC screenshot timed out")));

try {
  await once(socket, "connect");
  const version = (await reader.read(12)).toString("ascii");
  if (!/^RFB \d{3}\.\d{3}\n$/.test(version)) throw new Error("invalid VNC version");
  socket.write(version);

  if (version === "RFB 003.003\n") {
    const security = (await reader.read(4)).readUInt32BE(0);
    if (security !== 1) throw new Error("VNC authentication is required");
  } else {
    const count = (await reader.read(1))[0];
    if (count === 0) {
      const length = (await reader.read(4)).readUInt32BE(0);
      const reason = (await reader.read(length)).toString();
      throw new Error(`VNC authentication failed: ${reason}`);
    }
    const types = await reader.read(count);
    if (!types.includes(1)) throw new Error("VNC authentication is required");
    socket.write(Buffer.from([1]));
    const result = (await reader.read(4)).readUInt32BE(0);
    if (result !== 0) throw new Error("VNC authentication failed");
  }

  socket.write(Buffer.from([1]));
  const initial = await reader.read(24);
  const width = initial.readUInt16BE(0);
  const height = initial.readUInt16BE(2);
  const nameLength = initial.readUInt32BE(20);
  await reader.read(nameLength);

  const format = Buffer.alloc(16);
  format[0] = 32;
  format[1] = 24;
  format[3] = 1;
  format.writeUInt16BE(255, 4);
  format.writeUInt16BE(255, 6);
  format.writeUInt16BE(255, 8);
  format[10] = 16;
  format[11] = 8;
  const setFormat = Buffer.alloc(20);
  format.copy(setFormat, 4);
  const setEncodings = Buffer.alloc(8);
  setEncodings[0] = 2;
  setEncodings.writeUInt16BE(1, 2);
  setEncodings.writeInt32BE(0, 4);
  socket.write(Buffer.concat([setFormat, setEncodings]));

  const request = Buffer.alloc(10);
  request[0] = 3;
  request.writeUInt16BE(width, 6);
  request.writeUInt16BE(height, 8);
  socket.write(request);

  const pixels = Buffer.alloc(width * height * 4);
  let rectangles = 0;
  while (rectangles === 0) {
    const message = (await reader.read(1))[0];
    if (message === 2) continue;
    if (message === 3) {
      const cut = await reader.read(7);
      await reader.read(cut.readUInt32BE(3));
      continue;
    }
    if (message !== 0) throw new Error(`unexpected VNC message ${message}`);
    const update = await reader.read(3);
    const count = update.readUInt16BE(1);
    for (let index = 0; index < count; index++) {
      const rectangle = await reader.read(12);
      const x = rectangle.readUInt16BE(0);
      const y = rectangle.readUInt16BE(2);
      const w = rectangle.readUInt16BE(4);
      const h = rectangle.readUInt16BE(6);
      const encoding = rectangle.readInt32BE(8);
      if (encoding !== 0) throw new Error(`unsupported VNC encoding ${encoding}`);
      const raw = await reader.read(w * h * 4);
      for (let row = 0; row < h; row++) {
        let source = row * w * 4;
        let target = ((y + row) * width + x) * 4;
        for (let column = 0; column < w; column++) {
          pixels[target] = raw[source + 2];
          pixels[target + 1] = raw[source + 1];
          pixels[target + 2] = raw[source];
          pixels[target + 3] = 255;
          source += 4;
          target += 4;
        }
      }
      rectangles++;
    }
    if (rectangles === 0) socket.write(request);
  }

  process.stdout.write(encodePng(width, height, pixels));
  socket.end();
} catch (error) {
  console.error(`screenshot: ${error instanceof Error ? error.message : String(error)}`);
  socket.destroy();
  process.exitCode = 1;
}
