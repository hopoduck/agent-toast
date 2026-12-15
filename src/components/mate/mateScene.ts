import { MToonMaterial, type VRM, VRMLoaderPlugin, VRMUtils } from "@pixiv/three-vrm";
import {
  createVRMAnimationClip,
  type VRMAnimation,
  VRMAnimationLoaderPlugin,
  VRMLookAtQuaternionProxy,
} from "@pixiv/three-vrm-animation";
import * as THREE from "three";
import { type GLTF, GLTFLoader } from "three/addons/loaders/GLTFLoader.js";
import { GESTURE_REST, type MateFraming, type MateGesture, type MateMood } from "../../types";
import {
  BUILTIN_MOTIONS,
  type BoneName,
  type BuiltinMotion,
  type BuiltinPose,
  builtinPose,
  type Euler3,
  type Pose,
} from "./matePoses";
import { Supersampler } from "./supersample";

/**
 * CSS 픽셀 하나를 가로·세로 몇 개로 쪼개 그린 뒤 평균 낼지. 고배율 화면은 캔버스가 이미
 * 커서 화면 픽셀당 배율을 낮추되, 2 보다는 줄이지 않는다(100% 3, 125~200% 2)
 */
const SAMPLES_PER_CSS_PX = 3;
const supersampleFactor = (dpr: number) => Math.max(2, Math.round(SAMPLES_PER_CSS_PX / dpr));
const FOV_DEG = 22;
/** 키 대비 여유. 머리 위로 올린 손과 머리카락이 잘리지 않을 만큼 */
const FIT_MARGIN = 1.1;
/** 양팔 폭 대비 여유. 흔들리는 머리카락과 옷자락까지 들어가게 */
const SIDE_MARGIN = 1.08;
/** 창이 이보다 좁아지지는 않는다. 2D 캐릭터와 같은 2:3 */
const MIN_ASPECT = 2 / 3;

/**
 * 창 모양과 그림의 고정 여백. 모델과 보기 방식만으로 정해지고 모션과는 무관하다.
 * 쪼그려 앉거나 뛰는 모션에 맞춰 토스트가 오르내리거나 창이 들썩이지 않게,
 * 움직이는 윤곽 대신 이 값을 쓴다.
 */
export interface MateLayout {
  /** 창 가로/세로. 양팔을 다 벌려도 잘리지 않는 폭 */
  aspect: number;
  /** 서 있을 때 머리 위 빈 띠, 창 높이 대비 */
  topInset: number;
  /** 발밑 빈 띠, 창 높이 대비. 상반신 보기면 몸이 창 바닥에 닿아 0 */
  bottomInset: number;
}
/**
 * 포즈·표정이 목표값을 따라가는 속도(1/s). 클수록 빨리 바뀐다. 포즈는 걷기나 뛰기처럼
 * 1초에 두어 번 오가는 동작이 뭉개지지 않을 만큼 빨라야 한다. 상태가 바뀔 때의 부드러움은
 * 내장 동작의 가중치(`BUILTIN_FOLLOW`)가 맡는다.
 */
const POSE_FOLLOW = 18;
const EXPRESSION_FOLLOW = 9;
/** 내장 동작의 가중치가 목표를 따라가는 속도(1/s). 걷기는 끄는 손을 바로 따라야 해서 더 빠르다 */
const BUILTIN_FOLLOW = 5;
const BUILTIN_WALK_FOLLOW = 9;
/** 모션 파일끼리, 또는 모션과 기본 포즈 사이를 넘어가는 시간(초) */
const MOTION_FADE = 0.35;
/**
 * 클릭(콕 찌르기) 반응. 화들짝 놀라 몸을 젖히고 어깨와 팔이 움찔 올라가며 살짝 떠올랐다
 * 내려앉는다. 길이(초), 다 젖혀지기까지와 그대로 버티는 구간(길이 대비), 뼈마다 더하는
 * 회전(rad), 떠오르는 높이(키 대비)와 시간(초).
 */
const POKE_SECONDS = 0.8;
const POKE_RISE = 0.15;
const POKE_HOLD = 0.4;
const POKE_OFFSETS: [BoneName, Euler3][] = [
  // 음수 x 가 뒤로 젖히는 쪽(+x 는 고개를 숙인다)
  ["spine", [-0.17, 0, 0]],
  ["head", [-0.11, 0, 0]],
  ["leftShoulder", [0, 0, 0.12]],
  ["rightShoulder", [0, 0, -0.12]],
  ["leftUpperArm", [0, 0, 0.3]],
  ["rightUpperArm", [0, 0, -0.3]],
  ["leftLowerArm", [0, -0.3, 0]],
  ["rightLowerArm", [0, 0.3, 0]],
];
const POKE_HOP = 0.03;
const POKE_HOP_SECONDS = 0.4;

/**
 * 끄는 동안의 몸짓(`setGesture`)과 착지(`land`). 모두 모델 전체를 감싼 묶음(rig)을 돌리고
 * 눌러서 보여 준다. 뼈를 건드리지 않으니 모션 파일이든 기본 포즈든 그 위에 그대로 겹친다.
 */
/** 끌려가며 기우는 최대 각도(rad)와 따라가는 속도(1/s) */
const MAX_TILT = 0.16;
const TILT_FOLLOW = 8;
/** 걸을 때 끄는 쪽으로 몸을 돌리는 각도(rad). 완전한 옆모습보다 조금 덜 돌려 얼굴이 보이게 */
const WALK_TURN = Math.PI * 0.42;
const TURN_FOLLOW = 10;
/** 걷기 모션 빠르기 배율의 범위. 너무 느리거나 빠르면 다리가 허우적거린다 */
const WALK_RATE_MIN = 0.6;
const WALK_RATE_MAX = 2.5;
/**
 * 제자리 걷기 모션(골반이 앞으로 나가지 않는 것)은 원래 빠르기를 알 수 없다. 그때는
 * 다리 길이에 이 값을 곱한 것(m/s)을 그 모션의 빠르기로 본다. 보통 걸음이 다리 길이의 1.5배쯤
 */
const WALK_SPEED_PER_LEG = 1.5;
/**
 * 걷기 모션 파일이 없을 때의 내장 걷기. 허벅지가 앞뒤로 가는 각(rad)은 끄는 빠르기(다리
 * 길이/초)에 따라 이 범위에서 커지고, 걸음 수(두 걸음/초)는 그 보폭으로 끄는 거리를 딱
 * 걷도록 맞춘다. 너무 느리거나 빠르면 다리가 허우적거려 범위를 둔다.
 */
const STRIDE_MIN = 0.3;
const STRIDE_MAX = 0.55;
const STRIDE_PER_SPEED = 0.07;
const STRIDE_FOLLOW = 6;
const CADENCE_MIN = 0.7;
const CADENCE_MAX = 2.4;
/** 착지: 눌리는 깊이, 흔들림이 잦아드는 속도(1/s), 흔들리는 빠르기(rad/s), 끝내는 시각(초) */
const LAND_SQUASH = 0.09;
const LAND_DAMP = 5;
const LAND_FREQ = 16;
const LAND_SECONDS = 0.9;
const LAND_WOBBLE = 0.03;

/**
 * 모션 파일(.vrma) 내용. 상태마다 하나와, 옆으로 끄는 동안 쓰는 걷기(`walk`). 파일이 없는
 * 상태와 걷기는 코드로 만든 내장 동작(`builtinPose`)이 대신한다. 어느 쪽이든 표정은 상태를
 * 따른다.
 */
export type MateMotions = Partial<Record<MateMood | "walk", ArrayBuffer>>;
const EXPRESSIONS = ["happy", "sad", "surprised"] as const;
type ExpressionName = (typeof EXPRESSIONS)[number];

const MOOD_EXPRESSION: Record<MateMood, Partial<Record<ExpressionName, number>>> = {
  idle: {},
  working: {},
  done: { happy: 1 },
  ask: { surprised: 0.45 },
  error: { sad: 1 },
  pet: { happy: 1 },
};

/** 시선·고개가 커서를 따라가는 속도(1/s)와 고개가 돌아가는 최대 각도(rad) */
const GAZE_FOLLOW = 6;
const HEAD_TURN_MAX = 0.35;

/**
 * 메시의 뼈 번호(skinIndex)를 16비트로 넓힌다. `VRMUtils.combineSkeletons` 는 뼈대를
 * 하나로 합치며 번호를 다시 매기는데, 번호 배열은 원래 것을 복제해서 쓴다. glTF 는
 * 메시가 쓰는 번호가 255 이하면 8비트로 저장하므로, 뼈가 256개를 넘는 모델은 새 번호가
 * 넘쳐서 메시가 엉뚱한 뼈에 묶인다(VRChat 출신 모델에서 날개가 팔을 따라 움직이는 식).
 * T 포즈에서는 멀쩡해서 눈에 안 띄고, 포즈를 잡거나 흔들림이 돌 때만 깨진다.
 * 여러 메시가 한 배열을 공유하면 넓힌 뒤에도 공유하게 둔다.
 */
function widenSkinIndices(root: THREE.Object3D) {
  type SkinIndex = THREE.BufferAttribute | THREE.InterleavedBufferAttribute;
  const widened = new Map<SkinIndex, THREE.BufferAttribute>();
  root.traverse((obj) => {
    const mesh = obj as THREE.SkinnedMesh;
    if (!mesh.isSkinnedMesh) return;
    const attr = mesh.geometry.getAttribute("skinIndex") as SkinIndex | undefined;
    if (!attr || !(attr.array instanceof Uint8Array)) return;

    let wide = widened.get(attr);
    if (!wide) {
      const values = new Uint16Array(attr.count * attr.itemSize);
      for (let i = 0; i < attr.count; i++) {
        for (let c = 0; c < attr.itemSize; c++) {
          values[i * attr.itemSize + c] = attr.getComponent(i, c);
        }
      }
      wide = new THREE.BufferAttribute(values, attr.itemSize);
      widened.set(attr, wide);
    }
    mesh.geometry.setAttribute("skinIndex", wide);
  });
}

/**
 * 환경광. 위는 하늘빛, 아래는 그늘빛으로 받아 정수리는 밝고 턱 밑은 어두워진다.
 * 정면을 보는 면은 둘의 평균이라 예전 AmbientLight(0.6)와 밝기가 같다.
 */
const SKY_LIGHT = 0xffffff;
const GROUND_LIGHT = 0x8c8c8c;
const HEMI_INTENSITY = 0.75;
/** 정면 위에서 비추는 주 조명 세기. three-vrm 예제의 π 는 그림자색이 밝은 모델에서 피부가 하얗게 날아 조금 낮춘다 */
const KEY_INTENSITY = 2.3;
/**
 * 림 설정이 없는 모델에 넣는 윤곽 빛(MToon parametric rim). 가장자리만 밝아져 몸이
 * 배경에서 떠 보인다. MToon 은 등 뒤 방향광도 앞면 전체에 그림자색을 더하므로
 * 조명을 하나 더 두는 방식으로는 윤곽만 밝힐 수 없다.
 */
const RIM_STRENGTH = 0.25;
const RIM_FRESNEL_POWER = 5;

/** 재질이 쓰는 텍스처. MToon 은 텍스처를 유니폼에 둔다 */
function materialTextures(material: THREE.Material): THREE.Texture[] {
  const values =
    material instanceof THREE.ShaderMaterial
      ? Object.values(material.uniforms).map((u) => u.value as unknown)
      : Object.values(material);
  return values.filter((v): v is THREE.Texture => v instanceof THREE.Texture);
}

/**
 * 작은 창에서 그릴 때 눈에 띄는 거친 부분을 다듬는다.
 * - 텍스처를 크게 줄여 그리니 비스듬한 면의 눈·옷 무늬가 뭉개지지 않게 이방성 필터를 켠다
 * - 머리카락 끝·속눈썹 같은 잘라낸 투명 부분은 MSAA 가 다듬지 않아 계단이 지므로
 *   alpha-to-coverage 로 가장자리에도 MSAA 를 건다
 * - 림 설정이 없는 MToon 재질에 옅은 윤곽 빛을 넣는다
 */
function refineMaterials(root: THREE.Object3D, anisotropy: number) {
  root.traverse((obj) => {
    const mesh = obj as THREE.Mesh;
    if (!mesh.isMesh) return;
    const materials = Array.isArray(mesh.material) ? mesh.material : [mesh.material];
    for (const material of materials) {
      for (const texture of materialTextures(material)) texture.anisotropy = anisotropy;
      if (material.alphaTest > 0) material.alphaToCoverage = true;
      if (
        material instanceof MToonMaterial &&
        !material.isOutline &&
        !material.matcapTexture &&
        material.parametricRimColorFactor.equals(new THREE.Color(0, 0, 0))
      ) {
        material.parametricRimColorFactor.setScalar(RIM_STRENGTH);
        material.parametricRimFresnelPowerFactor = RIM_FRESNEL_POWER;
        material.parametricRimLiftFactor = 0;
      }
      material.needsUpdate = true;
    }
  });
}

/** 모션에서 골반이 앞뒤·좌우로 나아가는 빠르기(m/s). 제자리 모션이면 0 에 가깝다 */
function hipsTravelSpeed(clip: THREE.AnimationClip, vrm: VRM): number {
  const hips = vrm.humanoid?.getNormalizedBoneNode("hips");
  if (!hips || !(clip.duration > 0)) return 0;
  const track = clip.tracks.find((t) => t.name === `${hips.name}.position`);
  if (!track || track.getValueSize() !== 3 || track.values.length < 6) return 0;
  const v = track.values;
  const last = v.length - 3;
  return Math.hypot(v[last] - v[0], v[last + 2] - v[2]) / clip.duration;
}

/**
 * 모션의 골반 이동에서 앞뒤·좌우를 지우고 높이만 남긴다. 걸어 나오거나 다가오는
 * 모션도 제자리에서 움직이게 해서, 창 밖으로 나가 잘리지 않게 한다. 앉고 뛰는 높이
 * 변화는 그대로 둔다.
 */
function pinHipsInPlace(clip: THREE.AnimationClip, vrm: VRM) {
  const hips = vrm.humanoid?.getNormalizedBoneNode("hips");
  const rest = vrm.humanoid?.normalizedRestPose.hips?.position;
  if (!hips || !rest) return;
  const track = clip.tracks.find((t) => t.name === `${hips.name}.position`);
  if (!track || track.getValueSize() !== 3) return;
  const values = track.values;
  // 폭을 잰 T 포즈와 같은 자리, 곧 창 가운데에 세운다
  const [x0, z0] = [rest[0], rest[2]];
  for (let i = 0; i < values.length; i += 3) {
    values[i] = x0;
    values[i + 2] = z0;
  }
}

/** VRM 캐릭터 한 명을 투명 캔버스에 그리고 상태에 맞춰 움직인다 */
export class MateScene {
  /** 한 프레임을 그린 직후 호출된다 */
  onFrame: (() => void) | null = null;

  private readonly renderer: THREE.WebGLRenderer;
  private readonly supersampler: Supersampler;
  private readonly scene = new THREE.Scene();
  private readonly camera: THREE.PerspectiveCamera;
  private readonly keyLight: THREE.DirectionalLight;
  private readonly skyLight: THREE.HemisphereLight;
  /** 모델을 감싼 묶음. 끄는 동안의 기울기·돌기와 착지 눌림을 여기에 준다 */
  private readonly rig = new THREE.Group();
  private vrm: VRM | null = null;
  /** 로드를 시작할 때마다 오른다. 읽고 돌아왔을 때 값이 다르면 그 로드는 밀려난 것이다 */
  private loadToken = 0;
  private mixer: THREE.AnimationMixer | null = null;
  private actions: Partial<Record<MateMood, THREE.AnimationAction>> = {};
  /** 옆으로 끄는 동안 재생하는 걷기 모션과, 그 모션이 원래 걷는 빠르기(m/s) */
  private walkAction: THREE.AnimationAction | null = null;
  private walkSpeed = 1;
  private gesture: MateGesture = GESTURE_REST;
  /** 지금 기운 정도와 돌아간 각도. 목표(gesture)를 부드럽게 따라간다 */
  private tiltNow = 0;
  private turnNow = 0;
  /** 마지막으로 착지한 시각(`time` 기준) */
  private landedAt = -Infinity;
  /** 지금 재생 중인 모션. null 이면 기본 포즈가 뼈를 움직인다 */
  private playing: THREE.AnimationAction | null = null;
  /** 사라지는 중인 모션과 멈출 시각 */
  private retiring: { action: THREE.AnimationAction; at: number }[] = [];
  private mood: MateMood = "idle";
  /** 지금 상태가 된 시각(`time` 기준) */
  private moodSince = 0;
  /** 내장 동작마다 지금 얹힌 정도, 0..1 */
  private readonly builtin: Record<BuiltinMotion, number> = {
    working: 0,
    done: 0,
    ask: 0,
    error: 0,
    pet: 0,
    walk: 0,
  };
  /** 내장 걷기의 걸음 위상(rad)과 지금 보폭(허벅지가 앞뒤로 가는 각) */
  private walkPhase = 0;
  private stride = STRIDE_MIN;
  /** 마지막으로 콕 찔린 시각(`time` 기준) */
  private pokedAt = -Infinity;
  private raf = 0;
  private lastFrame = 0;
  private time = 0;
  private nextBlink = 2;
  private readonly expression: Record<ExpressionName, number> = {
    happy: 0,
    sad: 0,
    surprised: 0,
  };
  /** 눈이 따라가는 지점. 씬에 넣어 두어야 월드 좌표가 갱신된다 */
  private readonly gazeTarget = new THREE.Object3D();
  private gazeCursor: { x: number; y: number } | null = null;
  private view = { centerY: 1, distance: 5, visibleHeight: 2, headY: 1.4 };
  private framing: MateFraming = "full";
  private bounds = { minY: 0, maxY: 1.6, hipsY: 0.85, width: 1.6 };
  /** 골반에서 발목까지 높이. 짝다리 기울기를 골반이 옆으로 가는 거리로 바꿀 때 쓴다 */
  private legLength = 0.8;
  /** 지금 모델과 보기 방식의 창 모양·여백 */
  layout: MateLayout = { aspect: MIN_ASPECT, topInset: 0, bottomInset: 0 };
  private readonly scratchVec = new THREE.Vector3();
  private readonly scratchEuler = new THREE.Euler();
  private readonly scratchQuat = new THREE.Quaternion();

  constructor(canvas: HTMLCanvasElement, width: number, height: number) {
    this.renderer = new THREE.WebGLRenderer({
      canvas,
      alpha: true,
      // 계단 다듬기는 Supersampler 가 맡는다. 캔버스에는 다 섞인 그림만 옮겨 그린다
      antialias: false,
      // 클릭 영역 계산이 그린 뒤 언제든 캔버스를 읽을 수 있어야 한다
      preserveDrawingBuffer: true,
    });
    // 캔버스는 화면 픽셀과 1:1 로 둔다. 크게 그려 줄이는 일은 Supersampler 가 정확히 한다
    this.renderer.setPixelRatio(window.devicePixelRatio);
    this.renderer.setSize(width, height, false);
    this.renderer.setClearColor(0x000000, 0);
    this.supersampler = new Supersampler(supersampleFactor(window.devicePixelRatio));
    this.supersampler.resize(this.renderer);

    this.camera = new THREE.PerspectiveCamera(FOV_DEG, width / height, 0.1, 50);
    const key = new THREE.DirectionalLight(0xffffff, KEY_INTENSITY);
    key.position.set(1, 1.5, 2).normalize();
    const sky = new THREE.HemisphereLight(SKY_LIGHT, GROUND_LIGHT, HEMI_INTENSITY);
    this.keyLight = key;
    this.skyLight = sky;
    // 화면 기준으로 기울도록 돌기(y) 뒤에 기울기(z)를 곱한다
    this.rig.rotation.order = "ZYX";
    this.scene.add(key, sky, this.gazeTarget, this.rig);
  }

  /**
   * 캐릭터 밝기(1 = 기본). 다 그린 그림에 배율을 곱하면 밝은 곳이 먼저 하얗게 날고 외곽선까지
   * 탁해져서, 조명 세기를 바꾼다. 빛을 받는 면만 밝아지고 그림자색은 재질이 정한 대로 남는다.
   */
  setBrightness(brightness: number) {
    this.keyLight.intensity = KEY_INTENSITY * brightness;
    this.skyLight.intensity = HEMI_INTENSITY * brightness;
  }

  /** 창 크기가 바뀌었을 때 그리는 크기를 맞춘다 */
  resize(width: number, height: number) {
    if (width <= 0 || height <= 0) return;
    this.renderer.setSize(width, height, false);
    this.supersampler.resize(this.renderer);
    this.camera.aspect = width / height;
    this.camera.updateProjectionMatrix();
  }

  /**
   * 모델을 읽어 장면에 올린다. 읽는 사이 다른 로드가 시작됐으면 그쪽에 자리를 내주고
   * false 를 준다. 파일이 크면 파싱이 길어서, 캐릭터를 연달아 바꾸면 로드가 겹친다.
   */
  async load(data: ArrayBuffer, motions: MateMotions = {}): Promise<boolean> {
    const token = ++this.loadToken;
    const loader = new GLTFLoader();
    loader.register((parser) => new VRMLoaderPlugin(parser));
    loader.register((parser) => new VRMAnimationLoaderPlugin(parser));
    let gltf: GLTF;
    try {
      gltf = await loader.parseAsync(data, "");
    } catch (e) {
      // 밀려난 로드가 못 읽은 것은 새 모델과 상관없다
      if (token !== this.loadToken) return false;
      throw e;
    }
    if (token !== this.loadToken) {
      // 아직 장면에 올리지 않았으니 여기서 치운다
      VRMUtils.deepDispose(gltf.scene);
      return false;
    }
    const vrm = gltf.userData.vrm as VRM | undefined;
    if (!vrm) throw new Error("not a VRM file");

    widenSkinIndices(gltf.scene);
    VRMUtils.removeUnnecessaryVertices(gltf.scene);
    VRMUtils.combineSkeletons(gltf.scene);
    // VRM 0.x 는 -Z 를 본다. 1.0 과 같은 방향으로 돌린다
    VRMUtils.rotateVRM0(vrm);
    refineMaterials(vrm.scene, this.renderer.capabilities.getMaxAnisotropy());
    // 팔을 움직이면 원래 경계 상자를 벗어나 통째로 잘릴 수 있다
    vrm.scene.traverse((obj) => {
      obj.frustumCulled = false;
    });

    this.unload();
    this.vrm = vrm;
    this.rig.add(vrm.scene);
    if (vrm.lookAt) {
      vrm.lookAt.target = this.gazeTarget;
      // 모션 파일의 시선 트랙이 붙을 자리. 없으면 클립을 만들 때마다 경고가 난다
      const proxy = new VRMLookAtQuaternionProxy(vrm.lookAt);
      proxy.name = "lookAtQuaternionProxy";
      vrm.scene.add(proxy);
    }
    this.measure(vrm);
    this.frame();

    const mixer = new THREE.AnimationMixer(vrm.scene);
    this.mixer = mixer;
    for (const mood of Object.keys(motions) as (keyof MateMotions)[]) {
      const motion = motions[mood];
      if (!motion) continue;
      try {
        const parsed = await loader.parseAsync(motion, "");
        // 뒤 로드가 이 모델을 이미 치웠다. 남은 모션을 그쪽 모델에 걸면 안 된다
        if (token !== this.loadToken) return false;
        const animation = (parsed.userData.vrmAnimations as VRMAnimation[] | undefined)?.[0];
        if (!animation) throw new Error("no VRM animation inside");
        const clip = createVRMAnimationClip(animation, vrm);
        if (mood === "walk") {
          // 골반을 제자리에 묶기 전에, 원래 얼마나 빨리 걸어 나가는 모션인지 재 둔다
          const travel = hipsTravelSpeed(clip, vrm);
          this.walkSpeed = travel > 0.05 ? travel : this.legLength * WALK_SPEED_PER_LEG;
        }
        pinHipsInPlace(clip, vrm);
        const action = mixer.clipAction(clip);
        if (mood === "walk") this.walkAction = action;
        else this.actions[mood] = action;
      } catch (e) {
        // 한 파일이 잘못돼도 나머지와 기본 포즈로 계속 간다
        console.warn(`[mate] motion for "${mood}" failed to load:`, e);
      }
    }
    // 마지막 모션이 못 읽혀 catch 로 빠진 사이에 밀려났을 수도 있다
    if (token !== this.loadToken) return false;

    this.snapPose();
    this.playMotion(0);
    return true;
  }

  /** 클릭 반응: 놀란 표정으로 움찔하며 몸을 젖혔다 돌아온다. 모션 재생 중에도 겹쳐 보인다 */
  poke() {
    this.pokedAt = this.time;
  }

  /** 콕 찔린 반응의 세기. 0 → 1 → 0 으로 POKE_SECONDS 동안 */
  private pokeAmount(): number {
    const t = (this.time - this.pokedAt) / POKE_SECONDS;
    if (t < 0 || t >= 1) return 0;
    // 화들짝 젖히고 잠깐 굳었다가 천천히 돌아온다
    if (t < POKE_RISE) return t / POKE_RISE;
    if (t < POKE_HOLD) return 1;
    return 0.5 + 0.5 * Math.cos(((t - POKE_HOLD) / (1 - POKE_HOLD)) * Math.PI);
  }

  /** 찔려서 떠오른 높이(m). 반응 앞부분에 한 번 떴다 내려앉는다 */
  private pokeHop(): number {
    const t = (this.time - this.pokedAt) / POKE_HOP_SECONDS;
    if (t < 0 || t >= 1) return 0;
    return POKE_HOP * (this.bounds.maxY - this.bounds.minY) * Math.sin(t * Math.PI);
  }

  /** 내장 동작의 자세에 찔린 반응을 더한다 */
  private pokeOnPose(pose: Pose, amount: number) {
    if (amount === 0) return;
    for (const [name, offset] of POKE_OFFSETS) {
      const e = pose[name];
      for (let i = 0; i < 3; i++) e[i] += offset[i] * amount;
    }
  }

  /**
   * 모션이 뼈를 쓴 뒤 그 위에 찔린 반응의 회전을 곱한다. 믹서가 매 프레임 뼈를 새로
   * 쓰므로 쌓이지 않는다.
   */
  private pokeOnMotion(amount: number) {
    const humanoid = this.vrm?.humanoid;
    if (!humanoid || amount === 0) return;
    for (const [name, [x, y, z]] of POKE_OFFSETS) {
      const node = humanoid.getNormalizedBoneNode(name);
      if (!node) continue;
      this.scratchQuat.setFromEuler(this.scratchEuler.set(x * amount, y * amount, z * amount));
      node.quaternion.multiply(this.scratchQuat);
    }
  }

  setMood(mood: MateMood) {
    if (mood === this.mood) return;
    this.mood = mood;
    this.moodSince = this.time;
    this.playMotion(MOTION_FADE);
  }

  /** 끄는 동안의 몸짓. 걷는 방향이 있으면 걷기로 넘어간다 */
  setGesture(gesture: MateGesture) {
    const wasWalking = this.walking();
    this.gesture = gesture;
    if (this.walking() !== wasWalking) this.playMotion(MOTION_FADE * 0.6);
  }

  /** 끌다 놓았다: 쿵 눌렸다가 휘청이며 선다 */
  land() {
    this.landedAt = this.time;
  }

  private walking(): boolean {
    return this.gesture.walk !== 0;
  }

  /**
   * 내장 동작의 가중치와 걸음을 한 프레임 나아가게 한다. 걷는 동안은 상태별 변주를 모두
   * 내려서, 뛰거나 고개를 젓는 동작이 걸음에 섞이지 않게 한다.
   */
  private advanceBuiltin(dt: number) {
    const walking = this.walking();
    for (const name of BUILTIN_MOTIONS) {
      const goal = name === "walk" ? walking : !walking && name === this.mood;
      const rate = name === "walk" ? BUILTIN_WALK_FOLLOW : BUILTIN_FOLLOW;
      const next = this.builtin[name] + ((goal ? 1 : 0) - this.builtin[name]) * (1 - Math.exp(-dt * rate));
      // 다 내려간 동작은 0 으로 끊어 계산에서 뺀다
      this.builtin[name] = next < 0.001 ? 0 : next;
    }
    if (this.builtin.walk === 0) return;

    // 끄는 빠르기(창 높이/초)를 미터로 바꿔 보폭과 걸음 수를 맞춘다. 미끄러지듯 걷지 않게
    const speed = this.gesture.speed * this.view.visibleHeight;
    const strideGoal = THREE.MathUtils.clamp(
      STRIDE_MIN + STRIDE_PER_SPEED * (speed / this.legLength),
      STRIDE_MIN,
      STRIDE_MAX,
    );
    this.stride += (strideGoal - this.stride) * (1 - Math.exp(-dt * STRIDE_FOLLOW));
    // 한 걸음은 다리 길이 × 2sin(보폭각), 위상 한 바퀴가 두 걸음이다
    const cycleLength = 4 * this.legLength * Math.sin(this.stride);
    const cadence = THREE.MathUtils.clamp(speed / cycleLength, CADENCE_MIN, CADENCE_MAX);
    this.walkPhase = (this.walkPhase + dt * cadence * Math.PI * 2) % (Math.PI * 2);
  }

  /** 지금 시점의 내장 동작 자세 */
  private builtinNow(): BuiltinPose {
    return builtinPose({
      t: this.time,
      weights: this.builtin,
      since: this.time - this.moodSince,
      walkPhase: this.walkPhase,
      stride: this.stride,
    });
  }

  /**
   * 기울기·돌기·착지 눌림을 묶음에 준다. 기울기는 잡는 곳(가슴께)을, 눌림은 발을 축으로
   * 한다. 점 x 가 `position + R·S·x` 로 가므로, 눌림 축 F 와 기울기 축 P 에 대해
   * `position = P + R·(F − S·F − P)` 이면 둘 다 제자리에 남는다.
   */
  private applyRig(dt: number) {
    const tiltGoal = this.walking() ? 0 : this.gesture.tilt;
    this.tiltNow += (tiltGoal - this.tiltNow) * (1 - Math.exp(-dt * TILT_FOLLOW));
    const turnGoal = this.walking() ? this.gesture.walk * WALK_TURN : 0;
    this.turnNow += (turnGoal - this.turnNow) * (1 - Math.exp(-dt * TURN_FOLLOW));

    // 착지: 0 에서 가장 눌리고, 늘었다 줄었다 하며 잦아든다
    const t = this.time - this.landedAt;
    const bounce = t >= 0 && t < LAND_SECONDS ? Math.exp(-LAND_DAMP * t) * Math.cos(LAND_FREQ * t) : 0;
    const wobble = t >= 0 && t < LAND_SECONDS ? LAND_WOBBLE * Math.exp(-4 * t) * Math.sin(12 * t) : 0;
    const sy = 1 - LAND_SQUASH * bounce;
    const sxz = 1 + LAND_SQUASH * 0.5 * bounce;

    // 화면에서 + 는 반시계. 오른쪽으로 끌리면(tilt > 0) 발이 왼쪽으로 처지게 시계 방향으로 돈다
    this.rig.rotation.set(0, this.turnNow, -this.tiltNow * MAX_TILT + wobble);
    this.rig.scale.set(sxz, sy, sxz);
    const { minY, maxY, hipsY } = this.bounds;
    const pivotY = hipsY + (maxY - hipsY) * 0.7;
    this.rig.position
      .set(0, minY - sy * minY - pivotY, 0)
      .applyQuaternion(this.rig.quaternion)
      .add(this.scratchVec.set(0, pivotY + this.pokeHop(), 0));

    if (this.walkAction) {
      // 끄는 빠르기(창 높이/초)를 미터로 바꿔 걸음 빠르기를 맞춘다. 미끄러지듯 걷지 않게
      const metersPerSecond = this.gesture.speed * this.view.visibleHeight;
      this.walkAction.timeScale = THREE.MathUtils.clamp(
        metersPerSecond / this.walkSpeed,
        WALK_RATE_MIN,
        WALK_RATE_MAX,
      );
    }
  }

  /**
   * 지금 상태의 모션 파일이 이번 회차를 마칠 때까지 남은 시간(초). 다음 모션으로
   * 넘어가는 동안(MOTION_FADE) 끝부분이 겹쳐 보이도록 그만큼 일찍 끝난 것으로 친다.
   * 그 상태의 모션 파일이 없어 내장 동작으로 대신하는 중이면 0.
   */
  motionRemaining(): number {
    const own = this.actions[this.mood];
    if (!own || own !== this.playing) return 0;
    const duration = own.getClip().duration;
    if (!(duration > 0)) return 0;
    return Math.max(0, duration - (own.time % duration) - MOTION_FADE);
  }

  /**
   * 현재 상태(걷는 중이면 걷기)의 모션 파일로 넘어간다. 파일이 없으면 재생을 멈춰 내장
   * 동작에 넘긴다
   */
  private playMotion(fade: number) {
    const next = (this.walking() ? this.walkAction : this.actions[this.mood]) ?? null;
    if (next === this.playing) return;
    if (this.playing) {
      this.playing.fadeOut(fade);
      this.retiring.push({ action: this.playing, at: this.time + fade });
    }
    if (next) {
      this.retiring = this.retiring.filter((r) => r.action !== next);
      next.reset().fadeIn(fade).play();
    }
    this.playing = next;
  }

  /**
   * 다 사라진 모션을 멈춘다. 가중치 0 으로 계속 돌게 두면 믹서가 매 프레임 뼈를
   * 재생 전 상태로 되돌려서, 기본 포즈가 그 위에서 한 걸음도 나아가지 못한다
   */
  private stopRetired() {
    if (this.retiring.length === 0) return;
    this.retiring = this.retiring.filter((r) => {
      if (this.time < r.at) return true;
      r.action.stop();
      return false;
    });
  }

  start() {
    if (this.raf) return;
    this.lastFrame = performance.now();
    this.raf = requestAnimationFrame(this.tick);
  }

  dispose() {
    cancelAnimationFrame(this.raf);
    this.raf = 0;
    this.onFrame = null;
    // 읽는 중이던 로드가 치운 장면에 모델을 올리지 않게 한다
    this.loadToken++;
    this.unload();
    this.supersampler.dispose();
    this.renderer.dispose();
  }

  private unload() {
    if (!this.vrm) return;
    this.mixer?.stopAllAction();
    this.mixer = null;
    this.actions = {};
    this.walkAction = null;
    this.playing = null;
    this.retiring = [];
    this.rig.remove(this.vrm.scene);
    VRMUtils.deepDispose(this.vrm.scene);
    this.vrm = null;
  }

  /** 전신 또는 상반신 중 어디까지 보여줄지 바꾼다. 모델을 다시 읽지 않고 바로 적용된다 */
  setFraming(framing: MateFraming) {
    if (framing === this.framing) return;
    this.framing = framing;
    this.frame();
  }

  /**
   * 포즈를 잡기 전(T 포즈)의 키, 골반 높이, 양팔 폭을 재 둔다. 손을 들면 경계 상자가
   * 달라지기 때문. 사람 모델은 팔을 다 벌려도 T 포즈 폭을 넘지 못하므로, 창 폭을 이
   * 값에 맞추면 제자리 동작은 잘리지 않는다.
   */
  private measure(vrm: VRM) {
    // 끄거나 착지하는 도중에 모델이 바뀌어도 기운 채로 재지 않게, 묶음을 잠깐 바로 세운다
    const savedPosition = this.rig.position.clone();
    const savedQuaternion = this.rig.quaternion.clone();
    const savedScale = this.rig.scale.clone();
    this.rig.position.set(0, 0, 0);
    this.rig.quaternion.identity();
    this.rig.scale.set(1, 1, 1);
    vrm.scene.updateMatrixWorld(true);
    const box = new THREE.Box3().setFromObject(vrm.scene);
    const hips = vrm.humanoid?.getNormalizedBoneNode("hips");
    this.bounds = {
      minY: box.min.y,
      maxY: box.max.y,
      // 몸을 돌리는 모션도 있으니 앞뒤 깊이까지 포함해 더 큰 쪽을 쓴다
      width: Math.max(box.max.x - box.min.x, box.max.z - box.min.z),
      // 골반 뼈가 없는 모델은 키의 절반 조금 위로 본다
      hipsY: hips
        ? hips.getWorldPosition(this.scratchVec).y
        : box.min.y + (box.max.y - box.min.y) * 0.53,
    };
    const foot = vrm.humanoid?.getNormalizedBoneNode("leftFoot");
    this.legLength = foot
      ? this.bounds.hipsY - foot.getWorldPosition(this.scratchVec).y
      : (this.bounds.hipsY - box.min.y) * 0.9;
    this.rig.position.copy(savedPosition);
    this.rig.quaternion.copy(savedQuaternion);
    this.rig.scale.copy(savedScale);
  }

  /**
   * 골반을 짝다리 기울기만큼 옆으로, `lift`(다리 길이 대비)만큼 위아래로 옮긴다. 다리는
   * 내장 동작이 거꾸로 기울여 발을 제자리에 두므로, 골반이 다리 끝을 축으로 호를 그리며
   * 살짝 내려앉기도 한다.
   */
  private applyHips({ lean, lift }: BuiltinPose, blend: number) {
    const hips = this.vrm?.humanoid?.getNormalizedBoneNode("hips");
    const rest = this.vrm?.humanoid?.normalizedRestPose.hips?.position;
    if (!hips || !rest) return;
    const goal = this.scratchVec.set(
      rest[0] + this.legLength * Math.sin(lean),
      rest[1] + this.legLength * (lift - (1 - Math.cos(lean))),
      rest[2],
    );
    hips.position.lerp(goal, blend);
  }

  /** 보여줄 범위가 화면에 들어오도록 카메라를 놓는다 */
  private frame() {
    const { minY, maxY, hipsY } = this.bounds;
    const height = maxY - minY;
    // 상반신은 골반 바로 아래부터 머리끝까지. 전신은 발끝부터
    const bottom = this.framing === "upper" ? hipsY - height * 0.04 : minY;
    const shown = maxY - bottom;
    const visibleHeight = shown * FIT_MARGIN;
    const distance = visibleHeight / 2 / Math.tan(THREE.MathUtils.degToRad(FOV_DEG / 2));
    // 여유는 대부분 위쪽에 둔다. 전신이면 발이 창 아래쪽에 붙고, 상반신이면
    // 잘린 허리가 창 바닥에 닿아 떠 보이지 않는다
    const centerY = bottom + visibleHeight / 2 - shown * 0.02;
    this.view = {
      centerY,
      distance,
      visibleHeight,
      headY: maxY - height * 0.08,
    };
    this.gazeTarget.position.set(0, centerY, distance);
    this.camera.position.set(0, centerY, distance);
    this.camera.lookAt(0, centerY, 0);

    // 캐릭터가 선 평면(z = 0) 기준. 머리와 발도 거의 이 평면에 있다
    const viewTop = centerY + visibleHeight / 2;
    const viewBottom = centerY - visibleHeight / 2;
    const drawBottom = this.framing === "upper" ? viewBottom : minY;
    const inset = (v: number) => THREE.MathUtils.clamp(v / visibleHeight, 0, 0.9);
    const aspect = (this.bounds.width * SIDE_MARGIN) / visibleHeight;
    this.layout = {
      // 5% 단위로 올려서, 모델을 다시 읽을 때 창이 1px 씩 달라지지 않게
      aspect: Math.max(MIN_ASPECT, Math.ceil(aspect * 20) / 20),
      topInset: inset(viewTop - maxY),
      bottomInset: inset(drawBottom - viewBottom),
    };
  }

  /**
   * 커서 위치를 알린다. 창 가운데가 (0, 0) 이고 단위는 창 높이, 아래·오른쪽이 +.
   * null 이면 커서를 모르는 상태라 정면(카메라)을 본다.
   */
  setGaze(cursor: { x: number; y: number } | null) {
    this.gazeCursor = cursor;
  }

  /** 눈이 보는 지점을 커서 쪽으로 부드럽게 옮긴다 */
  private updateGaze(dt: number) {
    const goal = this.scratchVec;
    if (this.gazeCursor) {
      // 멀리 있는 커서에 고개가 꺾이지 않게 창 두 개 높이쯤에서 자른다
      const x = THREE.MathUtils.clamp(this.gazeCursor.x, -2, 2);
      const y = THREE.MathUtils.clamp(this.gazeCursor.y, -2, 2);
      goal.set(
        x * this.view.visibleHeight,
        this.view.centerY - y * this.view.visibleHeight,
        this.view.distance * 0.5,
      );
    } else {
      goal.copy(this.camera.position);
    }
    this.gazeTarget.position.lerp(goal, 1 - Math.exp(-dt * GAZE_FOLLOW));
  }

  /**
   * 눈만 돌리면 어색하니 고개도 절반쯤 따라 돌린다. 기본 포즈일 때만 그렇다. 모션
   * 파일은 고개도 동작의 일부라 덧붙이면 동작이 흐트러진다(눈은 계속 따라간다)
   */
  private turnHeadToGaze(pose: Pose) {
    const target = this.gazeTarget.position;
    const yaw = Math.atan2(target.x, target.z) * 0.5;
    const pitch = Math.atan2(this.view.headY - target.y, target.z) * 0.5;
    pose.head[0] += THREE.MathUtils.clamp(pitch, -HEAD_TURN_MAX, HEAD_TURN_MAX);
    pose.head[1] += THREE.MathUtils.clamp(yaw, -HEAD_TURN_MAX, HEAD_TURN_MAX);
  }

  /** 첫 프레임에 T 포즈에서 팔이 내려오는 모습이 보이지 않게 목표 포즈로 바로 맞춘다 */
  private snapPose() {
    const built = this.builtinNow();
    this.applyPose(built.pose, 1);
    this.applyHips(built, 1);
    this.vrm?.update(0);
  }

  private applyPose(pose: Pose, blend: number) {
    const humanoid = this.vrm?.humanoid;
    if (!humanoid) return;
    for (const name of Object.keys(pose) as BoneName[]) {
      const node = humanoid.getNormalizedBoneNode(name);
      if (!node) continue;
      const [x, y, z] = pose[name];
      this.scratchQuat.setFromEuler(this.scratchEuler.set(x, y, z));
      node.quaternion.slerp(this.scratchQuat, blend);
    }
  }

  private applyExpression(dt: number) {
    const manager = this.vrm?.expressionManager;
    if (!manager) return;
    // 찔린 동안은 상태와 상관없이 놀란 표정
    const target = this.pokeAmount() > 0 ? { surprised: 1 } : MOOD_EXPRESSION[this.mood];
    const follow = 1 - Math.exp(-dt * EXPRESSION_FOLLOW);
    for (const name of EXPRESSIONS) {
      this.expression[name] += ((target[name] ?? 0) - this.expression[name]) * follow;
      manager.setValue(name, this.expression[name]);
    }

    // 눈 깜빡임: 0.14초 동안 감았다 뜬다. 웃는 표정과 겹치면 눈이 뭉개져서 그때는 쉰다
    const sinceBlink = this.time - this.nextBlink;
    let blink = 0;
    if (sinceBlink >= 0) {
      blink = Math.sin(Math.min(sinceBlink / 0.14, 1) * Math.PI);
      if (sinceBlink > 0.14) this.nextBlink = this.time + 2.5 + Math.random() * 3;
    }
    manager.setValue("blink", this.expression.happy > 0.3 ? 0 : blink);
  }

  private tick = (now: number) => {
    this.raf = requestAnimationFrame(this.tick);
    // 프레임은 모니터 주사율 그대로 그린다. 30fps 로 묶으면 고주사율 화면에서 움직임이 끊겨 보인다
    const elapsed = now - this.lastFrame;
    this.lastFrame = now;
    // 창이 가려졌다 돌아오면 한꺼번에 큰 시간이 들어온다. 물리가 튀지 않게 자른다
    const dt = Math.min(elapsed / 1000, 0.1);
    this.time += dt;

    if (this.vrm) {
      // 모션이 뼈를 먼저 쓰고, 모션이 없는 상태에서만 내장 동작이 그 위에서 따라간다
      this.stopRetired();
      this.mixer?.update(dt);
      this.updateGaze(dt);
      this.advanceBuiltin(dt);
      const poke = this.pokeAmount();
      if (this.playing) {
        this.pokeOnMotion(poke);
      } else {
        const built = this.builtinNow();
        this.turnHeadToGaze(built.pose);
        this.pokeOnPose(built.pose, poke);
        const blend = 1 - Math.exp(-dt * POSE_FOLLOW);
        this.applyPose(built.pose, blend);
        this.applyHips(built, blend);
      }
      this.applyExpression(dt);
      this.applyRig(dt);
      this.vrm.update(dt);
    }
    this.supersampler.render(this.renderer, this.scene, this.camera);
    this.onFrame?.();
  };
}
