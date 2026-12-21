// Slims the turntable model down to what this view can show, and packs it for src/ui/stage.rs.
// deck.glb is in the v2.0.0 tag, at ui/public/stage/deck.glb.
//   npm i @gltf-transform/core @gltf-transform/extensions @gltf-transform/functions meshoptimizer
//   node bake-deck.mjs deck.glb ../assets
import { writeFileSync } from "node:fs";
import { NodeIO } from "@gltf-transform/core";
import { ALL_EXTENSIONS } from "@gltf-transform/extensions";
import { dequantize, weld } from "@gltf-transform/functions";
import { MeshoptDecoder, MeshoptSimplifier } from "meshoptimizer";

const [, , source, out] = process.argv;
await Promise.all([MeshoptDecoder.ready, MeshoptSimplifier.ready]);
const io = new NodeIO().registerExtensions(ALL_EXTENSIONS).registerDependencies({ "meshopt.decoder": MeshoptDecoder });
const doc = await io.read(source);
await doc.transform(dequantize(), weld());

/** Fewer triangles with the same outline and, just as important for shiny metal, the same shading. */
function slim(prim) {
  const [at, normal] = ["POSITION", "NORMAL"].map((n) => new Float32Array(prim.getAttribute(n).getArray()));
  const all = new Uint32Array(prim.getIndices().getArray());
  const [fewer] = MeshoptSimplifier.simplifyWithAttributes(all, at, 3, normal, 3, [5, 5, 5], null, 0, 0.0005);
  return fewer;
}

/** Rounds a number to a half float's bits. */
const single = new DataView(new ArrayBuffer(4));
function half(v) {
  single.setFloat32(0, v);
  const bits = single.getUint32(0);
  const sign = (bits >>> 16) & 0x8000;
  const exponent = ((bits >>> 23) & 255) - 112;
  if (exponent <= 0) return sign; // too small to matter for a texture coordinate
  return sign | (((exponent << 10) | ((bits >>> 13) & 1023)) + ((bits >>> 12) & 1));
}

const PARTS = ["base", "platter", "arm", "record"];
const RANGE = 0.4; // metres either side of the middle
const materials = doc.getRoot().listMaterials();
const chunks = [];
let count = 0;
let total = 0;
for (const node of doc.getRoot().listNodes()) {
  const part = PARTS.indexOf(node.getName());
  if (part < 0 || !node.getMesh()) continue;
  const move = node.getTranslation();
  const scale = node.getScale();
  for (const prim of node.getMesh().listPrimitives()) {
    const [at, normal, uv] = ["POSITION", "NORMAL", "TEXCOORD_0"].map((n) => prim.getAttribute(n));
    const index = slim(prim);
    // Only the vertices that are still used.
    const seen = new Map();
    const indices = new Uint32Array(index.length);
    for (let i = 0; i < indices.length; i++) {
      const v = index[i];
      if (!seen.has(v)) seen.set(v, seen.size);
      indices[i] = seen.get(v);
    }
    const head = new Uint32Array([part, materials.indexOf(prim.getMaterial()), seen.size, indices.length]);
    // Position as i16x4, normal as i8x4, texture coordinates as f16x2.
    const vertices = new DataView(new ArrayBuffer(seen.size * 16));
    for (const [from, to] of seen) {
      const p = at.getElement(from, []);
      const n = normal.getElement(from, []);
      const t = uv ? uv.getElement(from, []) : [0, 0];
      p.forEach((v, i) => {
        const w = (v * scale[i] + move[i]) / RANGE;
        if (Math.abs(w) > 1) throw new Error(`${node.getName()} is outside the range`);
        vertices.setInt16(to * 16 + i * 2, Math.round(w * 32767), true);
      });
      const length = Math.hypot(...n) || 1;
      n.forEach((v, i) => vertices.setInt8(to * 16 + 8 + i, Math.round((v / length) * 127)));
      t.forEach((v, i) => vertices.setUint16(to * 16 + 12 + i * 2, half(v), true));
    }
    total += indices.length / 3;
    chunks.push(Buffer.from(head.buffer), Buffer.from(vertices.buffer), Buffer.from(indices.buffer));
    count++;
  }
}
writeFileSync(`${out}/deck.bin`, Buffer.concat([Buffer.from(new Uint32Array([count]).buffer), ...chunks]));
console.log(`${total} triangles`);
for (const [name, file] of Object.entries({
  metalbrushedblack_clearcoat_normal: "brushed_normal", chrome_metallicRoughness: "chrome_rough",
  "chrome.CHINCHE_metallicRoughness": "plate_rough", plasticshiny_normal: "plastic_normal",
  plasticshiny_metallicRoughness: "plastic_rough", rubber_metallicRoughness: "rubber_rough",
  REC0002_Textures_normal: "record_normal",
})) {
  writeFileSync(`${out}/${file}.webp`, doc.getRoot().listTextures().find((t) => t.getName() === name).getImage());
}
