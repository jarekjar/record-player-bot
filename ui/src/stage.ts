import * as THREE from "three";
import { GLTFLoader } from "three/examples/jsm/loaders/GLTFLoader.js";
import { HDRLoader } from "three/examples/jsm/loaders/HDRLoader.js";
import { MeshoptDecoder } from "three/examples/jsm/libs/meshopt_decoder.module.js";

// Where things are on the model, in metres. Y is up and the front faces +Z.
const SPINDLE = new THREE.Vector3(-0.0454, 0.1035, -0.0005);
const PIVOT = new THREE.Vector3(0.1513, 0.119, -0.0846);
const STYLUS = new THREE.Vector3(0.112, 0.107, 0.142);
const LEAD_IN = 0.146; // radius of the first groove
const RUN_OUT = 0.062; // and of the last
const LABEL = 0.0502;
const TURN = (100 / 3 / 60) * Math.PI * 2; // 33⅓ rpm

const reach = Math.hypot(STYLUS.x - PIVOT.x, STYLUS.z - PIVOT.z);
const span = Math.hypot(SPINDLE.x - PIVOT.x, SPINDLE.z - PIVOT.z);
const swing = (radius: number) => Math.acos((reach ** 2 + span ** 2 - radius ** 2) / (2 * reach * span));
const REST = swing(Math.hypot(STYLUS.x - SPINDLE.x, STYLUS.z - SPINDLE.z));
/** Arm rotation that puts the stylus on the groove, from 0 (lead-in) to 1 (by the label). */
const armAngle = (progress: number) => swing(LEAD_IN + (RUN_OUT - LEAD_IN) * progress) - REST;
/** How far the arm tips to bring the stylus down to the record, and how far it lifts to travel. */
const DOWN = Math.atan2(STYLUS.y - SPINDLE.y, reach);
const UP = -0.035;

export type Look = {
  /** Changes when a different record goes on; null for an empty platter. */
  key: string | null;
  label: HTMLCanvasElement | null;
  spinning: boolean;
  progress: number;
  /** Where one track ends and the next begins, as progress through the side. */
  gaps: number[];
  accent: THREE.ColorRepresentation;
};

const ease = (from: number, to: number, dt: number, seconds: number) => to + (from - to) * Math.exp(-dt / seconds);
const smooth = THREE.MathUtils.smoothstep;

export class Stage {
  private renderer: THREE.WebGLRenderer;
  private scene = new THREE.Scene();
  private camera = new THREE.PerspectiveCamera(27, 1, 0.1, 5);
  private platter = new THREE.Group();
  private disc = new THREE.Group();
  private yaw = new THREE.Group();
  private tip = new THREE.Group();
  private tipAxis: THREE.Vector3;
  private gaps = new THREE.Group();
  private label: THREE.Mesh<THREE.BufferGeometry, THREE.MeshPhysicalMaterial>;
  private lamps: THREE.MeshStandardMaterial[] = [];
  private rim = new THREE.SpotLight("#ffffff", 3, 2.5, 0.7, 0.9, 1.6);
  private key = new THREE.SpotLight("#fff1e0", 4.2, 2.6, 0.75, 1, 1.6);

  private accent = { value: new THREE.Color() };
  private look: Look = { key: null, label: null, spinning: false, progress: 0, gaps: [], accent: "#8ab" };
  private shown: string | null = null;
  /** Seconds into changing the record; null when nothing is changing. */
  private change: number | null = null;
  private speed = 0;
  private arm = { yaw: 0, tip: 0 };
  private view = { x: 0, y: 0, wantX: 0, wantY: 0 };
  private inset = 0;
  private last = 0;
  private awake = 0;
  private loaded = false;
  private stopped = false;
  private hidden = false;

  constructor(canvas: HTMLCanvasElement) {
    this.renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: true, powerPreference: "high-performance" });
    this.renderer.toneMapping = THREE.ACESFilmicToneMapping;
    this.renderer.toneMappingExposure = 1.05;
    this.renderer.shadowMap.enabled = true;
    this.renderer.shadowMap.type = THREE.VSMShadowMap;
    this.renderer.shadowMap.autoUpdate = false;

    this.key.position.set(-0.55, 0.95, -0.35);
    this.key.target.position.set(0, 0.08, 0);
    this.key.castShadow = true;
    this.key.shadow.mapSize.set(2048, 2048);
    this.key.shadow.camera.near = 0.4;
    this.key.shadow.camera.far = 2;
    this.key.shadow.bias = -0.0004;
    this.key.shadow.radius = 6;
    this.key.shadow.blurSamples = 16;
    this.rim.position.set(0.75, 0.45, -0.65);
    this.rim.target.position.set(0, 0.08, 0);
    this.scene.add(this.key, this.key.target, this.rim, this.rim.target);

    const out = new THREE.Vector3(STYLUS.x - PIVOT.x, 0, STYLUS.z - PIVOT.z).normalize();
    this.tipAxis = new THREE.Vector3(out.z, 0, -out.x);
    this.yaw.position.copy(PIVOT);
    this.yaw.add(this.tip);
    this.platter.position.set(SPINDLE.x, 0, SPINDLE.z);
    this.disc.visible = false;
    this.platter.add(this.disc);
    this.scene.add(this.platter, this.yaw);

    this.label = new THREE.Mesh(
      new THREE.CircleGeometry(LABEL, 96).rotateX(-Math.PI / 2),
      new THREE.MeshPhysicalMaterial({ roughness: 0.55, sheen: 0.15 }),
    );
    this.label.position.y = 0.0004;
    this.label.receiveShadow = true;
    this.disc.add(this.label, this.gaps);
    this.renderer.setAnimationLoop(this.draw);
  }

  async load(base: string) {
    const gltf = new GLTFLoader().setMeshoptDecoder(MeshoptDecoder);
    const textures = new THREE.TextureLoader();
    const wood = (name: string) => textures.loadAsync(`${base}walnut_${name}.webp`);
    const [deck, light, diff, normal, rough] = await Promise.all([
      gltf.loadAsync(`${base}deck.glb`), new HDRLoader().loadAsync(`${base}studio.hdr`), wood("diff"), wood("nor_gl"), wood("rough"),
    ]);
    if (this.stopped) return;

    const pmrem = new THREE.PMREMGenerator(this.renderer);
    this.scene.environment = pmrem.fromEquirectangular(light).texture;
    this.scene.environmentIntensity = 0.55;
    this.scene.environmentRotation.y = 2.2;
    light.dispose();
    pmrem.dispose();

    for (const t of [diff, normal, rough]) {
      t.wrapS = t.wrapT = THREE.RepeatWrapping;
      t.repeat.set(4, 4);
      t.anisotropy = 16;
    }
    diff.colorSpace = THREE.SRGBColorSpace;
    this.scene.add(table(diff, normal, rough), contactShadow());

    const part = (name: string) => {
      const o = deck.scene.getObjectByName(name);
      if (!o) throw new Error(`The turntable model has no ${name}`);
      return o;
    };
    const parts = { base: part("base"), platter: part("platter"), arm: part("arm"), record: part("record") };
    deck.scene.updateMatrixWorld(true);
    this.scene.updateMatrixWorld(true);
    this.scene.add(parts.base);
    this.platter.attach(parts.platter);
    this.tip.attach(parts.arm);
    this.disc.position.y = SPINDLE.y;
    this.scene.updateMatrixWorld(true);
    this.disc.attach(parts.record);

    for (const o of Object.values(parts)) {
      o.traverse((m) => {
        if (!(m instanceof THREE.Mesh)) return;
        m.castShadow = o !== parts.record;
        m.receiveShadow = true;
        const material = m.material as THREE.MeshPhysicalMaterial;
        for (const map of [material.normalMap, material.roughnessMap]) if (map) map.anisotropy = 8;
        if (material.name === "blue.emission") this.lamps.push(material);
        if (material.name.startsWith("chrome.")) {
          // The model is gold all over: graphite for the plate, steel for everything that moves.
          const plate = o === parts.base;
          m.material = Object.assign(material.clone(), { metalness: 1, roughness: plate ? 0.5 : 0.24 });
          (m.material as THREE.MeshPhysicalMaterial).color.set(plate ? "#4b4e54" : "#c9ccd2");
        }
        if (material.name.startsWith("REC")) vinyl(material, this.accent);
      });
    }
    this.loaded = true;
    this.renderer.shadowMap.needsUpdate = true;
    this.set(this.look);
    this.wake();
  }

  set(look: Look) {
    const { key } = this.look;
    this.look = look;
    this.rim.color.set(look.accent);
    this.accent.value.set(look.accent);
    for (const lamp of this.lamps) {
      lamp.color.set("#000");
      lamp.emissive.set(look.accent);
      lamp.emissiveIntensity = look.spinning ? 1.6 : 0.35;
    }
    if (this.loaded && look.key !== this.shown && (this.change === null || look.key !== key)) {
      this.change = this.shown === null && this.arm.yaw > -0.05 ? 1.5 : 0;
    } else if (look.key === this.shown) {
      this.dress(); // the same record, with its cover or tracklist just arrived
    }
    this.wake();
  }

  resize(width: number, height: number, inset: number) {
    if (!width || !height) return;
    this.renderer.setPixelRatio(Math.min(2, Math.max(1.5, window.devicePixelRatio)));
    this.renderer.setSize(width, height, false);
    this.camera.aspect = width / height;
    this.inset = inset;
    this.wake();
  }

  /** Look around, from -1 to 1 each way. */
  turn(x: number, y: number) {
    this.view.wantX = THREE.MathUtils.clamp(x, -1, 1);
    this.view.wantY = THREE.MathUtils.clamp(y, -1, 1);
    this.wake();
  }

  dispose() {
    this.stopped = true;
    this.renderer.setAnimationLoop(null);
    this.scene.traverse((o) => {
      if (!(o instanceof THREE.Mesh)) return;
      o.geometry.dispose();
      for (const v of Object.values(o.material)) if (v instanceof THREE.Texture) v.dispose();
      o.material.dispose();
    });
    this.scene.environment?.dispose();
    this.renderer.dispose();
  }

  show(visible: boolean) {
    this.hidden = !visible;
    this.wake();
  }

  private wake() {
    this.awake = 2.5;
  }

  private dress() {
    const { label, gaps } = this.look;
    const paper = this.label.material;
    if ((paper.map?.image ?? null) !== label) {
      paper.map?.dispose();
      paper.map = label && new THREE.CanvasTexture(label);
      if (paper.map) {
        paper.map.colorSpace = THREE.SRGBColorSpace;
        paper.map.anisotropy = 16;
      }
      paper.color.set(label ? "#fff" : this.look.accent);
      paper.needsUpdate = true;
    }
    for (const g of this.gaps.children as THREE.Mesh[]) g.geometry.dispose();
    this.gaps.clear();
    for (const g of gaps) {
      const r = LEAD_IN + (RUN_OUT - LEAD_IN) * g;
      const ring = new THREE.Mesh(new THREE.RingGeometry(r - 0.0004, r + 0.0004, 160).rotateX(-Math.PI / 2), GAP);
      ring.position.y = 0.00015;
      this.gaps.add(ring);
    }
  }

  private draw = (time: number) => {
    if (time - this.last < 12) return; // half rate on fast monitors, which nobody can see at 33 rpm
    const dt = Math.min(0.05, (time - this.last) / 1000);
    this.last = time;
    this.awake -= dt;
    if (!this.loaded || this.hidden || (this.awake < 0 && !this.look.spinning && this.speed < 0.001)) return;

    // Changing the record: arm away, old one off, new one on, arm back.
    let height = 0;
    let away = false;
    if (this.change !== null) {
      this.change += dt;
      const t = this.change;
      away = t < 2.5;
      if (t >= 1.5 && this.shown !== this.look.key) {
        this.shown = this.look.key;
        this.dress();
      }
      this.disc.visible = this.shown !== null && !(t > 1.45 && t < 1.5);
      height = t < 1.5 ? smooth(t, 0.7, 1.5) : 1 - smooth(t, 1.5, 2.4);
      if (t > 2.6) this.change = null;
      this.wake();
    }
    const { spinning, progress, key } = this.look;
    const playing = spinning && !away && key !== null;
    // Up off the spindle first, then out past the left edge. The platter may have stopped at any angle.
    const out = smooth(height, 0.12, 1) * 1.05;
    const angle = this.platter.rotation.y;
    this.disc.position.set(-out * Math.cos(angle), SPINDLE.y + smooth(height, 0, 0.3) * 0.05, -out * Math.sin(angle));

    this.speed = ease(this.speed, spinning && !(away && height > 0) ? TURN : 0, dt, 0.45);
    this.platter.rotation.y -= this.speed * dt;

    // Up, across, then down.
    const target = playing ? armAngle(progress) : 0;
    const there = Math.abs(this.arm.yaw - target) < 0.012;
    const lifted = this.arm.tip < UP * 0.6;
    const before = this.arm.yaw + this.arm.tip;
    if (there || lifted) this.arm.yaw = ease(this.arm.yaw, target, dt, there ? 0.6 : 0.38);
    this.arm.tip = ease(this.arm.tip, !there ? UP : playing ? DOWN : 0, dt, there ? 0.22 : 0.1);
    const moved = Math.abs(this.arm.yaw + this.arm.tip - before) > 1e-6;
    // No record is perfectly flat: the arm rides up and down once a turn.
    const warp = playing && there ? Math.sin(this.platter.rotation.y) * 0.0007 : 0;
    this.yaw.rotation.y = this.arm.yaw;
    this.tip.quaternion.setFromAxisAngle(this.tipAxis, this.arm.tip + warp);
    if (moved || this.change !== null) this.renderer.shadowMap.needsUpdate = true;

    this.view.x = ease(this.view.x, this.view.wantX, dt, 0.35);
    this.view.y = ease(this.view.y, this.view.wantY, dt, 0.35);
    this.aim();
    this.renderer.render(this.scene, this.camera);
  };

  private aim() {
    const size = this.renderer.getSize(new THREE.Vector2());
    const open = Math.max(200, size.x - this.inset);
    // Far enough back that the whole deck fits the space beside the text.
    const fit = Math.max(1, 1.36 / (open / size.y));
    const around = 0.16 + this.view.x * 0.75;
    const above = 0.86 - this.view.y * 0.42;
    const far = 0.98 * fit;
    this.camera.position.set(
      Math.sin(around) * Math.cos(above) * far, 0.07 + Math.sin(above) * far, Math.cos(around) * Math.cos(above) * far,
    );
    this.camera.lookAt(0, 0.065, 0.01);
    this.camera.setViewOffset(size.x, size.y, this.inset / 2, 0, size.x, size.y);
    this.camera.updateProjectionMatrix();
  }
}

const GAP = new THREE.MeshPhysicalMaterial({ color: "#030304", roughness: 0.7, envMapIntensity: 0.15 });

/**
 * A record's grooves are circles, so each light shines back as a streak from the centre outwards that
 * stays still while the record turns. A normal map is far too coarse for that; work it out per pixel.
 */
function vinyl(material: THREE.MeshPhysicalMaterial, accent: { value: THREE.Color }) {
  Object.assign(material, { metalness: 1, metalnessMap: null, aoMap: null, roughnessMap: null, roughness: 0.38 });
  material.color.set("#1c1c20");
  material.normalScale.setScalar(0.4);
  material.onBeforeCompile = (shader) => {
    shader.uniforms.accent = accent;
    shader.vertexShader = shader.vertexShader
      .replace("#include <common>", "#include <common>\nvarying vec3 vAt;")
      .replace("#include <begin_vertex>", "#include <begin_vertex>\nvAt = (modelMatrix * vec4(position, 1.0)).xyz;");
    shader.fragmentShader = shader.fragmentShader
      .replace("#include <common>", `#include <common>
        varying vec3 vAt;
        uniform vec3 accent;
        float streak(vec3 along, vec3 eye, vec3 light, float sharp) {
          float t = dot(along, normalize(normalize(light - vAt) + eye));
          return pow(max(0.0, 1.0 - t * t), sharp);
        }`)
      .replace("#include <emissivemap_fragment>", `#include <emissivemap_fragment>
        vec2 r = vAt.xz - vec2(${SPINDLE.x}, ${SPINDLE.z});
        vec3 along = normalize(vec3(-r.y, 0.0, r.x));
        vec3 eye = normalize(cameraPosition - vAt);
        // Loud and quiet passages reflect a little differently.
        float R = length(r);
        // Bands finer than a couple of pixels would only shimmer, so fade them out.
        float px = fwidth(R);
        float cut = 0.86 + 0.09 * sin(R * 900.0) * smoothstep(0.0035, 0.0012, px)
          + 0.08 * sin(R * 2900.0 + 1.0) * smoothstep(0.0011, 0.0004, px);
        totalEmissiveRadiance += cut * (
          vec3(1.0, 0.95, 0.88) * (0.20 * streak(along, eye, vec3(-0.55, 0.95, -0.35), 260.0) + 0.07 * streak(along, eye, vec3(-0.55, 0.95, -0.35), 24.0))
          + mix(vec3(1.0), accent, 0.7) * (0.16 * streak(along, eye, vec3(1.1, 0.5, 0.15), 160.0) + 0.05 * streak(along, eye, vec3(1.1, 0.5, 0.15), 18.0)));`);
  };
  material.needsUpdate = true;
}

/** Walnut that fades out into the page. */
function table(map: THREE.Texture, normalMap: THREE.Texture, roughnessMap: THREE.Texture) {
  const geometry = new THREE.RingGeometry(0.001, 1.5, 96, 24).rotateX(-Math.PI / 2);
  const at = geometry.getAttribute("position");
  const colors = new Float32Array(at.count * 4);
  for (let i = 0; i < at.count; i++) {
    const far = Math.hypot(at.getX(i), at.getZ(i) * 1.15);
    colors.set([1, 1, 1, 1 - smooth(far, 0.3, 1.02)], i * 4);
  }
  geometry.setAttribute("color", new THREE.BufferAttribute(colors, 4));
  const mesh = new THREE.Mesh(geometry, new THREE.MeshPhysicalMaterial({
    map, normalMap, roughnessMap, color: "#6f5a49", roughness: 0.75, clearcoat: 0.25, clearcoatRoughness: 0.35,
    transparent: true, vertexColors: true, envMapIntensity: 0.7,
  }));
  mesh.receiveShadow = true;
  return mesh;
}

/** The dark that gathers under the deck, which the lights alone don't make. */
function contactShadow() {
  const c = Object.assign(document.createElement("canvas"), { width: 256, height: 256 });
  const ctx = c.getContext("2d")!;
  ctx.filter = "blur(16px)";
  ctx.fillRect(46, 46, 164, 164);
  const mesh = new THREE.Mesh(
    new THREE.PlaneGeometry(0.452 / 0.6, 0.351 / 0.6).rotateX(-Math.PI / 2),
    new THREE.MeshBasicMaterial({ map: new THREE.CanvasTexture(c), transparent: true, depthWrite: false, opacity: 0.85 }),
  );
  mesh.position.y = 0.0006;
  return mesh;
}
