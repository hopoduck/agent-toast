import * as THREE from "three";

/**
 * 모션 파일이 없을 때 3D 메이트가 서 있는 쉬는 자세. 코드로 만든다. 상태별 동작은 따로
 * 두지 않아서, 모션 파일이 없는 상태에서는 이 자세로 서서 표정만 바뀐다.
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
  const breath = breathAt(t);
  // 들이쉬면 어깨가 살짝 올라간다. 팔은 어깨를 따라 들리지 않게 그만큼 내린다
  const shrug = breath * 0.03;
  const lean = weightShiftAt(t);
  const roll = lean;
  const yaw = lean * 1.5;
  // 몸이 옮겨 가면 늘어뜨린 팔은 조금 늦게 따라온다
  const swing = (weightShiftAt(t - ARM_LAG) - lean) * ARM_SWING;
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
  return { pose, lean };
}
