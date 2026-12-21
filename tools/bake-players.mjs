// Packs the Walkman, CD player and boombox for src/ui/stage.rs, each laid out on the table and sorted
// into the parts that move.
//   npm i @gltf-transform/core @gltf-transform/extensions @gltf-transform/functions meshoptimizer sharp
//   node bake-players.mjs <models> ../assets
// where <models> has, in glTF: boombox/ and portable_cassette_player/ from polyhaven.com (2k), and cd.glb,
// the Discman D150 from sketchfab.com/3d-models/6914d1e81eeb4377b61af0e5321ede5b as Blender exports it.
import { writeFileSync } from "node:fs";
import { NodeIO } from "@gltf-transform/core";
import { ALL_EXTENSIONS } from "@gltf-transform/extensions";
import { dequantize, weld } from "@gltf-transform/functions";
import { MeshoptDecoder, MeshoptSimplifier } from "meshoptimizer";
import sharp from "sharp";

const [, , models, out] = process.argv;
await Promise.all([MeshoptDecoder.ready, MeshoptSimplifier.ready]);
const io = new NodeIO().registerExtensions(ALL_EXTENSIONS).registerDependencies({ "meshopt.decoder": MeshoptDecoder });
const RANGE = 0.4;
const [BODY, LID, HELD, LEFT, RIGHT] = [0, 1, 3, 5, 6];
const SPINDLES = [2, 7];

const single = new DataView(new ArrayBuffer(4));
function half(v) {
  single.setFloat32(0, v);
  const bits = single.getUint32(0);
  const exponent = ((bits >>> 23) & 255) - 112;
  const sign = (bits >>> 16) & 0x8000;
  return exponent <= 0 ? sign : sign | (((exponent << 10) | ((bits >>> 13) & 1023)) + ((bits >>> 12) & 1));
}

/** Splits triangles into the pieces that touch, each with its middle and size. */
function pieces(at, index) {
  const ids = new Map();
  const id = at.map((v) => {
    const key = v.map((x) => Math.round(x * 2e4)).join();
    if (!ids.has(key)) ids.set(key, ids.size);
    return ids.get(key);
  });
  const up = [...Array(ids.size).keys()];
  const top = (x) => {
    while (up[x] !== x) x = up[x] = up[up[x]];
    return x;
  };
  for (let i = 0; i < index.length; i += 3) {
    up[top(id[index[i]])] = top(id[index[i + 1]]);
    up[top(id[index[i + 1]])] = top(id[index[i + 2]]);
  }
  const found = new Map();
  for (let i = 0; i < index.length; i += 3) {
    const root = top(id[index[i]]);
    if (!found.has(root)) found.set(root, { index: [], low: [9, 9, 9], high: [-9, -9, -9] });
    const piece = found.get(root);
    for (const v of index.slice(i, i + 3)) {
      piece.index.push(v);
      at[v].forEach((x, k) => {
        piece.low[k] = Math.min(piece.low[k], x);
        piece.high[k] = Math.max(piece.high[k], x);
      });
    }
  }
  return [...found.values()].map((p) => ({
    index: p.index, mid: p.low.map((v, k) => (v + p.high[k]) / 2), size: p.low.map((v, k) => p.high[k] - v),
  }));
}

/** Gives each bar of the display its own number, in place of its spot on the texture. */
function number(at, normal, uv, index) {
  const digits = [3.3699, 3.3802, 3.3834, 3.3868, 3.3897];
  const span = (k) => [Math.min(...at.map((v) => v[k])), Math.max(...at.map((v) => v[k]))];
  const [[low, high], [right, left]] = [span(1), span(2)];
  const off = digits.map((x) => Math.abs(x + (left + right) / 2));
  const digit = off.indexOf(Math.min(...off));
  // Clockwise from the top, then the middle, from the bottom left. The digits lean a little.
  const bars = [[0.5, 1], [1, 0.75], [1, 0.25], [0.5, 0], [0, 0.25], [0, 0.75], [0.5, 0.5]];
  const lean = 0.0004;
  for (let i = 0; i < index.length; i += 3) {
    const [up, side] = [1, 2].map((k) => (at[index[i]][k] + at[index[i + 1]][k] + at[index[i + 2]][k]) / 3);
    const y = (up - low) / (high - low);
    const x = (left - lean * (1 - y) - side) / (left - right - lean);
    const away = bars.map(([bx, by], b) => (b % 3 === 0
      ? Math.hypot(Math.max(0, Math.abs(x - bx) - 0.3), (y - by) * 2)
      : Math.hypot(x - bx, Math.max(0, Math.abs(y - by) - 0.17) * 2)));
    for (let k = i; k < i + 3; k++) {
      at.push(at[index[k]]);
      normal.push([1, 0, 0]);
      uv.push([digit * 7 + away.indexOf(Math.min(...away)), 0]);
      index[k] = at.length - 1;
    }
  }
}

/** `sort` gives each piece its [part, material], and `place` puts a point on the table. */
async function pack(source, name, place, sort) {
  const doc = await io.read(`${models}/${source}`);
  await doc.transform(dequantize(), weld());
  const groups = new Map();
  for (const node of doc.getRoot().listNodes()) {
    const m = node.getWorldMatrix();
    const turn = (v, w) => [0, 1, 2].map((k) => m[k] * v[0] + m[4 + k] * v[1] + m[8 + k] * v[2] + m[12 + k] * w);
    for (const prim of node.getMesh()?.listPrimitives() ?? []) {
      const all = (n) => {
        const a = prim.getAttribute(n);
        return a && Array.from({ length: a.getCount() }, (_, i) => a.getElement(i, []));
      };
      const at = all("POSITION").map((v) => turn(v, 1));
      if (node.getName().endsWith("casette")) at.forEach((v) => (v[0] -= 0.0785)); // into the player
      const normal = all("NORMAL").map((v) => turn(v, 0));
      const uv = all("TEXCOORD_0") ?? at.map(() => [0, 0]);
      const index = Array.from(prim.getIndices().getArray());
      if (/digit$/.test(prim.getMaterial().getName())) number(at, normal, uv, index);
      for (const piece of pieces(at, index)) {
        const kind = sort(node.getName(), prim.getMaterial().getName(), piece);
        if (!kind) continue;
        const key = kind.join();
        if (!groups.has(key)) groups.set(key, { kind, at: [], normal: [], uv: [], index: [] });
        const g = groups.get(key);
        const seen = new Map();
        for (const v of piece.index) {
          if (!seen.has(v)) {
            seen.set(v, g.at.length);
            g.at.push(place(at[v], 1));
            const n = place(normal[v], 0);
            const long = Math.hypot(...n) || 1;
            g.normal.push(n.map((x) => x / long));
            g.uv.push(uv[v]);
          }
          g.index.push(seen.get(v));
        }
      }
    }
  }
  const chunks = [];
  let total = 0;
  for (const { kind, at, normal, uv, index } of groups.values()) {
    const traits = new Float32Array(at.flatMap((_, i) => [...normal[i], ...uv[i]]));
    const [fewer] = MeshoptSimplifier.simplifyWithAttributes(
      new Uint32Array(index), new Float32Array(at.flat()), 3, traits, 5, [5, 5, 5, 5, 5], null, 0, 0.0005,
    );
    const seen = new Map();
    const indices = fewer.map((v) => {
      if (!seen.has(v)) seen.set(v, seen.size);
      return seen.get(v);
    });
    const vertices = new DataView(new ArrayBuffer(seen.size * 16));
    for (const [from, to] of seen) {
      at[from].forEach((v, i) => {
        if (Math.abs(v) > RANGE) throw new Error(`${name} is outside the range`);
        vertices.setInt16(to * 16 + i * 2, Math.round((v / RANGE) * 32767), true);
      });
      normal[from].forEach((v, i) => vertices.setInt8(to * 16 + 8 + i, Math.round(v * 127)));
      uv[from].forEach((v, i) => vertices.setUint16(to * 16 + 12 + i * 2, half(v), true));
    }
    total += indices.length / 3;
    const head = new Uint32Array([...kind, seen.size, indices.length]);
    chunks.push(Buffer.from(head.buffer), Buffer.from(vertices.buffer), Buffer.from(indices.buffer));
  }
  writeFileSync(`${out}/${name}.bin`, Buffer.concat([Buffer.from(new Uint32Array([groups.size]).buffer), ...chunks]));
  console.log(name, total, "triangles");
}

const near = (piece, x, y) => Math.hypot(piece.mid[0] - x, piece.mid[1] - y) < 0.002;

// Lying on its back, three times life size.
await pack("portable_cassette_player/portable_cassette_player.gltf", "walkman", ([x, y, z], w) => [
  (x + 0.0135 * w) * 3, (z + 0.0177 * w) * 3, (0.007 * w - y) * 3,
], (node, material, piece) => {
  const kind = material.endsWith("glass") ? 1 : 0;
  if (node.endsWith("lid")) return [LID, kind];
  const tape = node.endsWith("casette");
  const small = piece.size[0] < 0.012;
  const part = small && near(piece, 0.0015, 0.0389) ? (tape ? LEFT : SPINDLES[0])
    : small && near(piece, 0.0015, -0.0026) ? (tape ? RIGHT : SPINDLES[1]) : tape ? HELD : BODY;
  return [part, kind + (tape ? 2 : 0)];
});

// Standing up at three quarters of its size.
await pack("boombox/boombox.gltf", "boombox", ([x, y, z], w) => [x * 0.75, y * 0.75, (z - 0.02 * w) * 0.75],
  (_, material, piece) => {
    const rim = piece.index.length > 2700 && Math.abs(Math.abs(piece.mid[0]) - 0.2663) < 0.001;
    return [rim ? (piece.mid[0] < 0 ? LEFT : RIGHT) : BODY, material.endsWith("speakers") ? 1 : 0];
  });

// The model has no textures to speak of, so its many materials come down to these.
const CD = [
  [/plastic$|open_button$/, 0], [/drive|spindle_matte|BLACK|rubber|material_0/, 1], [/screw|metal|jack$|ring/, 2],
  [/silk|logo|TEXT|sony/, 3], [/pane/, 4], [/digit$/, 5], [/glass/, 6], [/lens|Material/, 7], [/green/, 8], [/blue/, 9],
];
await pack("cd.glb", "cd", ([x, y, z], w) => [(-z - 3.4005 * w) * 3.4, (y + 0.1108 * w) * 3.4, (x - 0.89 * w) * 3.4],
  (_, material, piece) => {
    if (piece.mid[1] < -0.1095 || /label|etiqueta|charging|pane$/.test(material)) return null; // out of sight
    const kind = CD.find(([name]) => name.test(material));
    if (!kind) throw new Error(material);
    return [BODY, kind[1]];
  });

const texture = (source, name, side, quality) =>
  sharp(`${models}/${source}_2k.png`).resize(side).webp({ quality, smartSubsample: true }).toFile(`${out}/${name}.webp`);
const [tape, box] = ["portable_cassette_player/textures/portable_cassette_player", "boombox/textures/boombox"];
await Promise.all([[tape, "walkman"], [box, "boombox"]].flatMap(([from, to]) => [
  texture(`${from}_diff`, `${to}_diff`, 2048, 82),
  texture(`${from}_nor_gl`, `${to}_normal`, 2048, 80),
  texture(`${from}_arm`, `${to}_rough`, 1024, 92),
]));
const at = `${models}/${box}_speakers`;
const grille = await sharp(`${at}_diff_2k.png`).resize(1024).removeAlpha().raw().toBuffer();
const holes = await sharp(`${at}_opacity_2k.png`).resize(1024).extractChannel(0).raw().toBuffer();
await sharp(grille, { raw: { width: 1024, height: 1024, channels: 3 } })
  .joinChannel(holes, { raw: { width: 1024, height: 1024, channels: 1 } }).webp({ quality: 82 }).toFile(`${out}/grille.webp`);
