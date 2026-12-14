// Osiria walks onto the stage, turns, says hello, cheers and laughs.
// The body animation is the "Demo" clip the converter bakes from demo.timeline.json
// (cd converter && cargo run --release -- export --config examples/ne_female_demo.json);
// this file reads the same timeline, so movement, voice and bubbles stay in step with it.
import { AbsoluteFill, Audio, Composition, Easing, Sequence, interpolate, registerRoot, staticFile, useCurrentFrame, useVideoConfig } from "raea";
import { Entity, Model } from "raea/3d";
import { Camera3d } from "raea/camera";
import { AmbientLight, DirectionalLight, SpotLight } from "raea/light";
import { Cuboid, Cylinder, Mesh3d } from "raea/mesh";
import { StandardMaterial } from "raea/pbr";
import { Quat, Transform } from "raea/transform";
import timeline from "./demo.timeline.json";

const FPS = 30;
const W = 1920;
const H = 1080;
const FOV = (32 * Math.PI) / 180;

/** Start second of each timeline step, by label. */
const STEP: Record<string, number> = {};
let total = 0;
for (const step of timeline.steps) {
  STEP[step.label] = total;
  total += step.seconds;
}
const DURATION = total;
const WALK_SPEED = 2.5; // Walk's authored ground speed (units per second), from the M2.
const ENTER_X = -WALK_SPEED * timeline.steps[0].seconds;

/** Voice lines: where each clip starts on the timeline and where its speech starts and ends inside the clip. */
const LINES = [
  { id: "hello", text: "Hello!", src: "vo-hello.wav", seconds: 0.8, at: STEP.hello + 0.15, speech: [0.24, 0.8], until: STEP.intro + 0.2 },
  { id: "intro", text: "I am a model of a long time WoW character, Osiria.", src: "vo-intro.wav", seconds: 3.92, at: STEP.intro + 0.05, speech: [0.24, 3.87], until: STEP.nice + 0.1 },
  { id: "nice", text: "Nice to meet you!", src: "vo-nice.wav", seconds: 1.36, at: STEP.nice + 0.05, speech: [0.11, 1.08], until: STEP.cheer + 0.9 },
];

const clamp = { extrapolateLeft: "clamp", extrapolateRight: "clamp" } as const;
const ease = Easing.inOut(Easing.cubic);

/** Where she stands and which way she faces at `t` seconds (yaw 0 faces the camera on +Z). */
function placement(t: number) {
  const x = interpolate(t, [0, STEP.turn], [ENTER_X, 0], clamp);
  const yaw = interpolate(t, [STEP.turn + 0.05, STEP.turn + 0.75], [Math.PI / 2, 0], { ...clamp, easing: ease });
  return { x, yaw };
}

/** A slow push in from the wide stage to a medium shot for the speech, then easing back out for the cheer. */
function camera(t: number) {
  // Full body walking in and for "Hello", a thigh-up medium for the intro, full body again for the cheer.
  const keys = [0, STEP.hello, STEP.intro + 1.2, STEP.nice + 0.4, STEP.cheer + 0.4, DURATION];
  const eyes = [[-1.4, 1.6, 9.0], [0.2, 1.85, 6.8], [0.35, 2.05, 4.9], [0.45, 2.05, 4.6], [0.1, 1.8, 7.0], [-0.35, 1.75, 7.6]];
  const looks = [[-1.2, 1.35, 0], [0, 1.6, 0], [0, 1.95, 0], [0, 1.98, 0], [0, 1.62, 0], [0, 1.52, 0]];
  const pos = (i: number) => interpolate(t, keys, eyes.map((p) => p[i]), { ...clamp, easing: ease });
  const look = (i: number) => interpolate(t, keys, looks.map((p) => p[i]), { ...clamp, easing: ease });
  return { eye: [pos(0), pos(1), pos(2)] as const, target: [look(0), look(1), look(2)] as const };
}

/** Projects a world point through the camera to frame pixels (Bevy: Y up, looking down -Z of the camera). */
function project(p: readonly number[], eye: readonly number[], target: readonly number[]) {
  const sub = (a: readonly number[], b: readonly number[]) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
  const dot = (a: number[], b: number[]) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
  const cross = (a: number[], b: number[]) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
  const norm = (a: number[]) => { const l = Math.hypot(a[0], a[1], a[2]); return a.map((v) => v / l); };
  const f = norm(sub(target, eye));
  const r = norm(cross(f, [0, 1, 0]));
  const u = cross(r, f);
  const d = sub(p, eye);
  const z = dot(d, f);
  const tan = Math.tan(FOV / 2);
  return { x: (dot(d, r) / (z * tan * (W / H)) + 1) * 0.5 * W, y: (1 - dot(d, u) / (z * tan)) * 0.5 * H };
}

/** A WoW /say chat bubble: the client's chat font, white on a dark translucent box, a tail down to the speaker.
 * (Turtle WoW ships Myriad Pro Semibold Condensed under the FRIZQT__.ttf name, so this is its in-game face.) */
function Bubble({ text, x, y, opacity }: { text: string; x: number; y: number; opacity: number }) {
  return (
    <div style={{ position: "absolute", left: x - 360, top: y, width: 720, transform: "translateY(-100%)", display: "flex", flexDirection: "column", alignItems: "center", opacity }}>
      <div data-raea-role="caption" style={{
        font: "52px/1.2 'WoW Chat'", color: "#ffffff", textAlign: "center",
        background: "rgba(10, 10, 14, 0.72)", border: "3px solid #c9b47a", borderRadius: 26, padding: "20px 34px",
        textShadow: "0 2px 2px #000",
      }}>
        {text}
      </div>
      <div style={{ width: 0, height: 0, borderLeft: "18px solid transparent", borderRight: "18px solid transparent", borderTop: "22px solid #c9b47a" }} />
    </div>
  );
}

/** Keep bubbles below the top UI zone (120 px) with a margin. */
const SAFE_TOP = 140;
/** The bubble's height in pixels, tail included: one line, or two for the long line. */
function bubbleHeight(text: string) {
  return text.length > 30 ? 194 : 132;
}

function Stage() {
  return (
    <>
      <AmbientLight brightness={220} />
      <DirectionalLight transform={Transform.fromXyz(3, 6, 5).lookingAt([0, 1, 0])} illuminance={5200} shadow_maps_enabled />
      <DirectionalLight transform={Transform.fromXyz(-4, 3, -3).lookingAt([0, 1.4, 0])} illuminance={2600} color="#9fb4ff" />
      <SpotLight transform={Transform.fromXyz(0, 7.5, 3).lookingAt([0, 0, 0])} intensity={5200000} outer_angle={0.42} inner_angle={0.2} shadows_enabled />
      {/* Stage floor, its front lip and a backdrop wall. */}
      <Mesh3d transform={Transform.fromXyz(0, -0.06, 0)}>
        <Cylinder radius={9} half_height={0.06} />
        <StandardMaterial base_color="#3b2f2a" perceptual_roughness={0.7} />
      </Mesh3d>
      <Mesh3d transform={Transform.fromXyz(0, 3, -4.5)}>
        <Cuboid half_size={[14, 4, 0.1]} />
        <StandardMaterial base_color="#2a1a2e" perceptual_roughness={0.95} />
      </Mesh3d>
    </>
  );
}

function Demo() {
  const f = useCurrentFrame();
  const { fps } = useVideoConfig();
  const t = f / fps;
  const { x, yaw } = placement(t);
  const cam = camera(t);
  const head = project([x, 2.62, 0], cam.eye, cam.target);
  const line = LINES.find((l) => t >= l.at + l.speech[0] - 0.05 && t < l.until);

  return (
    <AbsoluteFill style={{ background: "#0d0b10" }}>
      <style>{`@font-face { font-family: "WoW Chat"; src: url(${staticFile("fonts/FRIZQT__.ttf")}); }`}</style>
      <Camera3d transform={Transform.fromXyz(cam.eye[0], cam.eye[1], cam.eye[2]).lookingAt([cam.target[0], cam.target[1], cam.target[2]])} projection={{ Perspective: { fov: FOV } }} />
      <Stage />
      <Entity transform={Transform.fromXyz(x, 0, 0).withRotation(Quat.fromEuler("XYZ", 0, yaw, 0))}>
        <Model src={staticFile("character.glb")} animation={timeline.name} loop={false} />
      </Entity>
      {line && (
        <Bubble
          text={line.text}
          x={head.x}
          y={Math.max(head.y, SAFE_TOP + bubbleHeight(line.text))}
          opacity={interpolate(t, [line.at + line.speech[0] - 0.05, line.at + line.speech[0] + 0.1, line.until - 0.2, line.until], [0, 1, 1, 0], clamp)}
        />
      )}
      {LINES.map((l) => (
        <Sequence key={l.id} name={`voice-${l.id}`} from={Math.round(l.at * fps)} durationInFrames={Math.ceil(l.seconds * fps)} layout="none">
          <Audio src={staticFile(l.src)} bus="voice" />
        </Sequence>
      ))}
    </AbsoluteFill>
  );
}

registerRoot(() => (
  <Composition id="demo" component={Demo} width={W} height={H} fps={FPS} durationInFrames={Math.round(DURATION * FPS)} />
));
