import { readFileSync } from "node:fs";

const bytes = readFileSync(process.argv[2]);
const events = Number(process.argv[3]);
const scrolls = Number(process.argv[4]);
const mod = new WebAssembly.Module(bytes);
const inst = new WebAssembly.Instance(mod, {});
const memory = inst.exports.memory;
inst.exports.warmup();
const watermark = memory.buffer.byteLength;
inst.exports.soak(events, scrolls);
const after = memory.buffer.byteLength;
process.stdout.write(`${watermark} ${after}\n`);
