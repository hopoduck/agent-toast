import * as THREE from "three";
import type { MateMood } from "../../types";

/**
 * 모션 파일이 없을 때 3D 메이트가 하는 내장 동작. 코드로 만든다. 쉬는 자세(`idlePose`)가
 * 바탕이고, 상태별 동작과 걷기는 그 위에 자세와 리듬을 얹는 변주다(`builtinPose`). 팔다리가
 * 정해진 안무를 따라가는 연기는 실제 모델에서 어색해서 두지 않는다. 상태마다 무엇을
 * 드러낼지는 2D 캐릭터 프롬프트(`matePrompt.ts`)의 상태 설명과 같다.
 *
 * VRM 정규화 본 기준이라 모델이 달라도 같다: 캐릭터는 +Z 를 보고, 왼팔은 +X, 오른팔은
 * -X 로 뻗은 T 포즈가 0 이다. 자주 쓰는 방향은 이렇다.
 * - 팔: 왼팔 Z 를 -, 오른팔 Z 를 + 로 돌리면 내려온다. X 를 - 로 돌리면 앞으로 든다
 * - 아래팔: 왼쪽 Y 를 -, 오른쪽 Y 를 + 로 돌리면 팔꿈치가 앞으로 굽는다
 * - 다리: 왼다리 Z 를 +, 오른다리 Z 를 - 로 돌리면 바깥으로 벌어진다. X 를 - 로 돌리면 허벅지가 앞으로
 * - 몸통·고개: X + 는 숙이기, Y + 는 왼쪽(+X)으로 돌기, Z + 는 오른쪽(-X)으로 기울기
 */

export type Euler3 = [number, number, number];
type Side = "left" | "right";
const SIDES: Side[] = ["left", "right"];
const FINGERS = ["Index", "Middle", "Ring", "Little"] as const;
const SEGMENTS = ["Proximal", "Intermediate", "Distal"] as const;
type FingerBone =
  | `${Side}${(typeof FINGERS)[number]}${(typeof SEGMENTS)[number]}`
  | `${Side}Thumb${"Metacarpal" | "Proximal" | "Distal"}`;
export type BoneName =
  | "hips"
  | "spine"
  | "chest"
  | "neck"
  | "head"
  | `${Side}${"Shoulder" | "UpperArm" | "LowerArm" | "Hand" | "UpperLeg" | "LowerLeg" | "Foot"}`
  | FingerBone;
export type Pose = Record<BoneName, Euler3>;
type PosePart = Partial<Pose>;

/** T 포즈에서 팔을 내리는 각도(rad). 힘 뺀 팔은 몸 옆에 거의 붙어 늘어진다 */
const ARM_DOWN = 1.34;
/** 숨 한 번(초). 쉬고 있는 사람은 1분에 열댓 번 쉰다 */
const BREATH_SECONDS = 3.8;
/** 숨 한 번 중 들이쉬는 몫. 내쉬는 쪽이 더 길다 */
const INHALE_SHARE = 0.4;
/** 짝다리로 설 때 다리가 기우는 최대 각(rad). 골반이 다리 길이의 8% 남짓 옆으로 간다 */
const WEIGHT_LEAN = 0.08;
/** 무게가 빠진 다리의 무릎이 풀리는 최대 각(rad) */
const KNEE_RELAX = 0.28;
/**
 * 쉬고 설 때 허벅지를 바깥으로 벌리는 각과 정강이를 도로 세우는 각(rad). 다리를
 * 통째로 비스듬히 벌리면 허벅지가 굵은 모델은 무릎이 모여 X 자로 보인다
 */
const STANCE_SPREAD = 0.14;
const SHIN_RETURN = 0.08;
/** 쉬고 설 때 다리를 바깥으로 돌리는 각(rad). 무릎과 발끝이 살짝 바깥을 본다 */
const LEG_TURN_OUT = 0.15;
/** 몸이 옮겨 갈 때 늘어뜨린 팔이 뒤따라오는 시간(초)과 세기 */
const ARM_LAG = 0.45;
const ARM_SWING = 2.2;

const smoothstep = (x: number) => {
  const c = THREE.MathUtils.clamp(x, 0, 1);
  return c * c * (3 - 2 * c);
};

/** 숨쉬기: 다 내쉬면 0, 다 들이쉬면 1. 빨리 들이쉬고 천천히 내쉰다 */
function breathAt(t: number): number {
  const p = (t / BREATH_SECONDS) % 1;
  return p < INHALE_SHARE
    ? smoothstep(p / INHALE_SHARE)
    : 1 - smoothstep((p - INHALE_SHARE) / (1 - INHALE_SHARE));
}

/**
 * 짝다리 기울기(rad). + 면 왼다리(+X)에 무게를 싣는다. 사람은 무게를 고르게 오가지
 * 않고 한쪽에 한동안 머물다 옮겨 가므로, 주기가 맞지 않는 두 물결을 더해 끝을 눌러 편다.
 */
function weightShiftAt(t: number): number {
  const s = 0.8 * Math.sin((t * Math.PI * 2) / 9) + 0.2 * Math.sin((t * Math.PI * 2) / 4.1 + 1.3);
  return (WEIGHT_LEAN * Math.tanh(2.2 * s)) / Math.tanh(2.2);
}

/** 손가락이 말리는 정도. 검지에서 새끼로 갈수록, 손바닥에 가까운 마디일수록 더 말린다 */
const FINGER_SHARE: Record<(typeof FINGERS)[number], number> = {
  Index: 0.8,
  Middle: 1,
  Ring: 1.1,
  Little: 1.25,
};
const SEGMENT_CURL: Record<(typeof SEGMENTS)[number], number> = {
  Proximal: 0.3,
  Intermediate: 0.45,
  Distal: 0.3,
};

/** 힘을 뺀 한 손의 손가락 자세 */
function relaxedHand(side: Side): PosePart {
  const part: PosePart = {};
  // 왼손은 -Z, 오른손은 +Z 로 돌려야 손바닥 쪽으로 말린다
  const sign = side === "left" ? -1 : 1;
  for (const finger of FINGERS) {
    for (const segment of SEGMENTS) {
      part[`${side}${finger}${segment}`] = [
        0,
        0,
        sign * FINGER_SHARE[finger] * SEGMENT_CURL[segment],
      ];
    }
  }
  // 엄지는 손바닥 앞쪽에 붙어 있어 X 축으로 돌면 손바닥 쪽으로 접힌다
  part[`${side}ThumbMetacarpal`] = [0.15, 0, sign * 0.1];
  part[`${side}ThumbProximal`] = [0.2, 0, 0];
  part[`${side}ThumbDistal`] = [0.2, 0, 0];
  return part;
}

/**
 * 짝다리 자세의 골반과 두 다리. `lean` 은 다리가 기우는 각이고 + 면 왼다리에 무게를 싣는다.
 * `yaw` 는 골반이 돌아가는 각(다리는 되돌려 발끝이 앞을 본다), `roll` 은 무게 실은 쪽
 * 골반이 올라가는 각이다. 골반이 옆으로 가는 이동은 장면 쪽이 `lean` 으로 따로 옮기고,
 * 여기서는 다리를 그만큼 거꾸로 기울여 발을 제자리에 두고 발바닥을 바닥에 붙인다.
 */
function stance(lean: number, yaw: number, roll: number): PosePart {
  const part: PosePart = { hips: [0, yaw, roll] };
  for (const side of SIDES) {
    // 왼다리는 +Z 로, 오른다리는 -Z 로 돌려야 바깥으로 벌어진다
    const outward = side === "left" ? 1 : -1;
    // 무게가 빠진 쪽 무릎이 풀린다
    const relax = smoothstep(((-outward * lean) / WEIGHT_LEAN) * 1.2);
    // 허벅지는 앞으로, 정강이는 뒤로 접혀 무릎이 풀린다
    part[`${side}UpperLeg`] = [
      -KNEE_RELAX * 0.45 * relax,
      outward * LEG_TURN_OUT - yaw,
      outward * STANCE_SPREAD - lean - roll,
    ];
    part[`${side}LowerLeg`] = [KNEE_RELAX * relax, 0, -outward * SHIN_RETURN];
    part[`${side}Foot`] = [
      -KNEE_RELAX * 0.55 * relax,
      0,
      lean - outward * (STANCE_SPREAD - SHIN_RETURN),
    ];
  }
  return part;
}

/**
 * `t` 초 시점의 쉬는 자세와 짝다리 기울기(골반이 옆으로 가는 각). 짝다리를 짚고 무게를
 * 천천히 옮긴다. 골반이 무게 실은 다리 위로 가며 그쪽이 살짝 올라가고 돌고, 허리와
 * 가슴은 반대로 기울어 어깨선이 골반과 엇갈린다.
 */
export function idlePose(t: number): { pose: Pose; lean: number } {
  const lean = weightShiftAt(t);
  return { pose: restPose(t, lean), lean };
}

/** 짝다리 기울기가 `lean` 일 때의 쉬는 자세 */
function restPose(t: number, lean: number): Pose {
  const breath = breathAt(t);
  // 들이쉬면 어깨가 살짝 올라간다. 팔은 어깨를 따라 들리지 않게 그만큼 내린다
  const shrug = breath * 0.03;
  const roll = lean;
  const yaw = lean * 1.5;
  // 몸이 옮겨 가면 늘어뜨린 팔은 조금 늦게 따라온다
  const swing = (weightShiftAt(t - ARM_LAG) - weightShiftAt(t)) * ARM_SWING;
  const pose = {
    ...stance(lean, yaw, roll),
    // 몸이 돌아간 만큼 허리·가슴이 절반쯤 되돌려 어깨는 덜 돈다. 등은 살짝 구부정하다
    spine: [0.03, -yaw * 0.3, -roll * 1.4],
    chest: [0.02 - breath * 0.03, -yaw * 0.2, -roll * 0.3],
    // 고개는 정해진 주기 없이 떠돌고 숨을 따라 살짝 끄덕인다. 몸이 기운 만큼 도로 세운다
    neck: [breath * 0.015, 0, 0],
    head: [
      breath * 0.02 + Math.sin(t * 0.43 + 0.7) * 0.05,
      Math.sin(t * 0.31) * 0.1 + Math.sin(t * 0.77 + 2.1) * 0.04 - yaw * 0.3,
      roll * 0.4 + Math.sin(t * 0.53 + 1.4) * 0.06,
    ],
    // 어깨는 힘이 빠져 앞으로 조금 말린다
    leftShoulder: [0, -0.08, shrug],
    rightShoulder: [0, 0.08, -shrug],
    // 팔꿈치가 살짝 굽는다
    leftUpperArm: [-0.05, 0, -ARM_DOWN - shrug + swing],
    rightUpperArm: [-0.05, 0, ARM_DOWN + shrug + swing],
    leftLowerArm: [0, -0.3, 0],
    rightLowerArm: [0, 0.3, 0],
    leftHand: [0, 0, 0],
    rightHand: [0, 0, 0],
    ...relaxedHand("left"),
    ...relaxedHand("right"),
  } as Pose;
  return pose;
}

/** 내장 동작의 종류: 쉬는 자세 위에 얹는 상태별 변주와 걷기 */
export type BuiltinMotion = Exclude<MateMood, "idle"> | "walk";
export const BUILTIN_MOTIONS: BuiltinMotion[] = ["working", "done", "ask", "error", "pet", "walk"];

export interface BuiltinInput {
  /** 장면 시계(초) */
  t: number;
  /** 변주마다 얼마나 얹을지, 0..1. 장면이 상태가 바뀔 때 부드럽게 옮긴다 */
  weights: Record<BuiltinMotion, number>;
  /** 지금 상태가 된 지 얼마나 됐는지(초). 한 번씩 하는 동작이 상태가 시작될 때 맞춰 나오게 */
  since: number;
  /** 걸음 위상(rad). 2π 가 두 걸음이다 */
  walkPhase: number;
  /** 걸을 때 허벅지가 앞뒤로 가는 각(rad). 빨리 끌수록 보폭이 커진다 */
  stride: number;
}

export interface BuiltinPose {
  pose: Pose;
  /** 짝다리 기울기(rad). 골반이 옆으로 가는 각 */
  lean: number;
  /** 골반이 오르내리는 높이, 다리 길이 대비. 무릎을 굽히면 -, 뛰면 + */
  lift: number;
}

const TAU = Math.PI * 2;
/** 왼쪽은 +1, 오른쪽은 -1. 팔을 내리고 팔꿈치·손가락을 굽히는 방향이 좌우로 반대라서 쓴다 */
const mirror = (side: Side) => (side === "left" ? 1 : -1);

function add(pose: Pose, bone: BoneName, x: number, y: number, z: number) {
  const e = pose[bone];
  e[0] += x;
  e[1] += y;
  e[2] += z;
}

/** 몸통을 앞으로 숙인다(-면 편다). 허리에서 고개까지 나눠 굽혀 등이 둥글게 말린다 */
function bow(pose: Pose, amount: number) {
  add(pose, "spine", amount * 0.22, 0, 0);
  add(pose, "chest", amount * 0.24, 0, 0);
  add(pose, "neck", amount * 0.2, 0, 0);
  add(pose, "head", amount * 0.34, 0, 0);
}

/** 어깨를 으쓱 올린다(-면 처진다). 팔은 따라 들리지 않게 그만큼 내린다 */
function shrug(pose: Pose, amount: number) {
  for (const side of SIDES) {
    const m = mirror(side);
    add(pose, `${side}Shoulder`, 0, 0, m * amount);
    add(pose, `${side}UpperArm`, 0, 0, -m * amount);
  }
}

/**
 * 한쪽 팔뚝을 몸 앞으로 든다. `bend` 는 팔꿈치를 더 굽히는 각, `forward` 는 위팔을 앞으로
 * 내미는 각, `inward` 는 팔뚝이 몸 가운데로 모이는 각이다
 */
function raiseForearm(pose: Pose, side: Side, bend: number, forward: number, inward: number) {
  const m = mirror(side);
  add(pose, `${side}UpperArm`, -forward, -m * inward, 0);
  add(pose, `${side}LowerArm`, 0, -m * bend, 0);
}

/**
 * 두 무릎을 `angle` 만큼 굽혀 앉는다. 허벅지는 앞으로, 정강이는 뒤로 같은 각만큼 가서 발이
 * 제자리에 남고 발바닥이 바닥에 붙는다. 골반이 내려가는 높이(다리 길이 대비)를 준다.
 */
function crouch(pose: Pose, angle: number): number {
  for (const side of SIDES) {
    add(pose, `${side}UpperLeg`, -angle, 0, 0);
    add(pose, `${side}LowerLeg`, angle * 2, 0, 0);
    add(pose, `${side}Foot`, -angle, 0, 0);
  }
  return 1 - Math.cos(angle);
}

/** 집중: 고개를 조금 숙이고 두 팔뚝을 앞에 모아 손가락만 잘게 움직인다 */
function working(pose: Pose, t: number, w: number) {
  bow(pose, 0.3 * w);
  for (const side of SIDES) {
    const m = mirror(side);
    const offset = side === "left" ? 0 : 2.4;
    // 팔뚝이 손놀림을 따라 아주 조금 오르내린다
    const bob = Math.sin(t * 3.1 + offset) * 0.03;
    raiseForearm(pose, side, (0.95 + bob) * w, 0.3 * w, 0.25 * w);
    FINGERS.forEach((finger, i) => {
      // 손가락마다 엇박으로 까딱인다
      const tap = Math.max(0, Math.sin(t * 7.3 + i * 1.9 + offset)) ** 2;
      add(pose, `${side}${finger}Proximal`, 0, 0, -m * 0.35 * tap * w);
    });
  }
}

/** 한 번 뛰는 시간(초), 연달아 뛰는 횟수, 다시 뛰기까지의 주기(초) */
const HOP_SECONDS = 0.6;
const HOP_COUNT = 2;
const HOP_CYCLE = 4.6;
/** 뛰는 높이(다리 길이 대비)와 뛰기 전에 무릎을 굽히는 각(rad) */
const HOP_HEIGHT = 0.07;
const HOP_CROUCH = 0.4;
/** 마지막으로 내려앉으며 무릎이 눌리는 시간(초) */
const HOP_SETTLE = 0.28;

/**
 * 기쁨: 가슴을 펴고 두 번 폴짝 뛴 뒤 몸을 좌우로 흔들며 서 있다가, 한참 뒤에 다시 뛴다.
 * 알림이 떠 있는 내내 이 상태라 계속 뛰면 정신없다. 골반 높이 변화를 준다.
 */
function done(pose: Pose, t: number, since: number, w: number): number {
  const c = since % HOP_CYCLE;
  const hopping = c < HOP_SECONDS * HOP_COUNT;
  // 반 박자는 무릎을 굽히고(-), 반 박자는 떠 있다(+)
  const beat = hopping ? -Math.sin((c / HOP_SECONDS) * TAU) : 0;
  const air = Math.max(0, beat);
  const settle = c - HOP_SECONDS * HOP_COUNT;
  const landing = settle >= 0 && settle < HOP_SETTLE ? Math.sin((settle / HOP_SETTLE) * Math.PI) : 0;
  const drop = crouch(pose, (HOP_CROUCH * Math.max(0, -beat) + 0.25 * landing) * w);

  bow(pose, -0.16 * w);
  const sway = Math.sin(t * 2.4);
  add(pose, "spine", 0, 0, 0.03 * sway * w);
  add(pose, "head", 0, 0, 0.08 * sway * w);
  // 팔이 살짝 벌어지고, 떠 있는 동안 더 올라간다
  const lift = (0.2 + 0.45 * air) * w;
  for (const side of SIDES) {
    const m = mirror(side);
    add(pose, `${side}UpperArm`, 0, 0, m * lift);
    add(pose, `${side}LowerArm`, 0, -m * 0.3 * w, 0);
    // 떠 있는 동안 발끝이 아래로 처진다
    add(pose, `${side}Foot`, 0.4 * air * w, 0, 0);
  }
  return HOP_HEIGHT * air * w - drop;
}

/** 고개를 갸웃한 쪽을 바꾸는 주기(초) */
const ASK_SECONDS = 9;

/** 묻는 중에 기우는 쪽, -1..1. 한쪽에 한참 머물다 반대로 넘어간다 */
function askSide(since: number): number {
  return Math.tanh(3 * Math.sin((since / ASK_SECONDS) * TAU));
}

/**
 * 묻거나 기다림: 고개를 갸웃하고 어깨를 살짝 으쓱한다. 짝다리는 `builtinPose` 가 고개 반대쪽으로
 * 짚는다. 팔은 들지 않는다. 팔뚝만 조금 들면 손이 배 앞에 어정쩡하게 떠서 뜻 없이 어색하다
 */
function ask(pose: Pose, since: number, w: number) {
  const side = askSide(since);
  add(pose, "head", -0.04 * w, -0.06 * side * w, 0.2 * side * w);
  add(pose, "neck", 0, 0, 0.05 * side * w);
  shrug(pose, 0.05 * w);
}

/** 고개를 젓는 주기와 그 안에서 젓는 구간(초) */
const SHAKE_CYCLE = 6.5;
const SHAKE_START = 1.2;
const SHAKE_SECONDS = 1.6;

/** 곤란: 어깨와 고개가 처지고 무릎이 조금 풀린다. 가끔 고개를 천천히 젓는다. 골반 높이 변화를 준다 */
function error(pose: Pose, since: number, w: number): number {
  bow(pose, 0.46 * w);
  shrug(pose, -0.07 * w);
  for (const side of SIDES) {
    const m = mirror(side);
    // 어깨가 앞으로 말리고 팔꿈치가 펴져 팔이 축 늘어진다
    add(pose, `${side}Shoulder`, 0, -m * 0.1 * w, 0);
    add(pose, `${side}LowerArm`, 0, m * 0.15 * w, 0);
  }
  const c = (since % SHAKE_CYCLE) - SHAKE_START;
  if (c >= 0 && c < SHAKE_SECONDS) {
    const envelope = Math.sin((c / SHAKE_SECONDS) * Math.PI);
    add(pose, "head", 0, 0.12 * envelope * Math.sin((c / 0.8) * TAU) * w, 0);
  }
  return -crouch(pose, 0.1 * w);
}

/** 기분 좋음: 어깨를 움츠리고 고개를 좌우로 살랑살랑 흔든다. 골반 높이 변화를 준다 */
function pet(pose: Pose, t: number, w: number): number {
  const sway = Math.sin(t * 3.4);
  add(pose, "head", 0.08 * w, 0, 0.13 * sway * w);
  add(pose, "neck", 0, 0, 0.04 * sway * w);
  add(pose, "spine", 0, 0, -0.03 * sway * w);
  shrug(pose, 0.09 * w);
  for (const side of SIDES) raiseForearm(pose, side, 0.4 * w, 0.1 * w, 0.15 * w);
  return -crouch(pose, (0.1 + 0.05 * Math.sin(t * 6.8)) * w);
}

/** 걸을 때 팔이 앞뒤로 가는 각(rad)과 골반이 돌아가는 각(rad) */
const WALK_ARM_SWING = 0.45;
const WALK_HIPS_YAW = 0.1;
/** 발을 앞으로 옮기는 동안 무릎이 굽는 최대 각(rad) */
const WALK_KNEE = 0.95;

/**
 * 제자리 걷기. 허벅지가 `stride` 만큼 앞뒤로 가고, 앞으로 옮기는 다리는 무릎을 접어 발을
 * 든다. 팔은 다리와 엇갈려 흔들리고 골반은 내민 다리 쪽이 앞으로 돈다. 두 다리가 벌어졌을
 * 때 골반이 가장 낮다. 골반 높이 변화를 준다.
 */
function walk(pose: Pose, phase: number, stride: number, w: number): number {
  const beat = Math.sin(phase);
  for (const side of SIDES) {
    const m = mirror(side);
    // 왼다리는 beat 가 + 일 때 앞에 있고, 오른다리는 반 박자 뒤따른다
    const ahead = beat * m;
    const swinging = Math.max(0, Math.cos(phase) * m);
    const thigh = -stride * ahead;
    const knee = 0.1 + WALK_KNEE * swinging ** 1.5;
    add(pose, `${side}UpperLeg`, thigh * w, WALK_HIPS_YAW * beat * w, 0);
    add(pose, `${side}LowerLeg`, knee * w, 0, 0);
    // 디딘 발은 바닥에 붙고, 든 발은 발끝이 조금 처진다
    add(pose, `${side}Foot`, -(thigh + knee) * 0.75 * w, 0, 0);
    // 팔은 같은 쪽 다리와 반대로 가고, 앞으로 올 때 팔꿈치가 더 굽는다
    add(pose, `${side}UpperArm`, WALK_ARM_SWING * ahead * w, 0, 0);
    add(pose, `${side}LowerArm`, 0, -m * (0.25 + 0.25 * Math.max(0, -ahead)) * w, 0);
  }
  add(pose, "hips", 0, -WALK_HIPS_YAW * beat * w, 0);
  add(pose, "spine", 0.05 * w, WALK_HIPS_YAW * 0.8 * beat * w, 0);
  add(pose, "chest", 0, WALK_HIPS_YAW * 0.6 * beat * w, 0);
  return -(1 - Math.cos(stride * beat)) * w;
}

/**
 * 내장 동작을 얹은 자세. 쉬는 자세에 `weights` 만큼 상태별 변주와 걷기를 더한다. 모두
 * 0 이면 `idlePose` 와 같다.
 */
export function builtinPose(input: BuiltinInput): BuiltinPose {
  const { t, weights: w, since } = input;
  let lean = weightShiftAt(t);
  // 묻는 동안은 고개를 갸웃한 반대쪽 다리에 무게를 싣고, 걷는 동안은 짝다리를 짚지 않는다
  lean = THREE.MathUtils.lerp(lean, askSide(since) * WEIGHT_LEAN, w.ask);
  lean *= 1 - w.walk;

  const pose = restPose(t, lean);
  let lift = 0;
  if (w.working > 0) working(pose, t, w.working);
  if (w.done > 0) lift += done(pose, t, since, w.done);
  if (w.ask > 0) ask(pose, since, w.ask);
  if (w.error > 0) lift += error(pose, since, w.error);
  if (w.pet > 0) lift += pet(pose, t, w.pet);
  if (w.walk > 0) lift += walk(pose, input.walkPhase, input.stride, w.walk);
  return { pose, lean, lift };
}
