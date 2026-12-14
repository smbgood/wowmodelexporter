// Preview of the exported WoW character: the GLB comes from
//   cd converter && cargo run -- export --config examples/ne_female_reference.json
// The GLB holds Blizzard-derived assets and is gitignored; never commit it.
import { AbsoluteFill, Composition, registerRoot, staticFile, useCurrentFrame, useVideoConfig } from "raea";
import { Model } from "raea/3d";
import { Camera3d } from "raea/camera";
import { AmbientLight, DirectionalLight } from "raea/light";
import { Cylinder, Mesh3d } from "raea/mesh";
import { StandardMaterial } from "raea/pbr";
import { Transform } from "raea/transform";

const CHARACTER = staticFile("character.glb");
// glTF space from the converter: Y up, the character faces +Z, about 2.3 units tall.
const BODY_CENTER: [number, number, number] = [0, 1.15, 0];
const FACE: [number, number, number] = [0, 2.02, 0.05];
const FOV = (35 * Math.PI) / 180;

function Stage({ children }: { children: React.ReactNode }) {
  return (
    <>
      <AmbientLight brightness={350} />
      <DirectionalLight transform={Transform.fromXyz(2.5, 4, 4).lookingAt([0, 1, 0])} illuminance={9000} shadow_maps_enabled />
      <DirectionalLight transform={Transform.fromXyz(-3, 2.5, -2).lookingAt([0, 1.2, 0])} illuminance={3500} />
      <Mesh3d transform={Transform.fromXyz(0, -0.05, 0)}>
        <Cylinder radius={2.2} half_height={0.05} />
        <StandardMaterial base_color="#3a3f4b" perceptual_roughness={0.85} />
      </Mesh3d>
      {children}
    </>
  );
}

/** Orbit position around the body at `angle` radians (0 = straight in front, on +Z). */
function orbit(angle: number, radius: number, height: number) {
  return Transform.fromXyz(radius * Math.sin(angle), height, radius * Math.cos(angle)).lookingAt(BODY_CENTER);
}

/** /dance, a slow drift around the front so the camera never sits still. */
function Dance() {
  const f = useCurrentFrame();
  const { fps } = useVideoConfig();
  const angle = 0.5 * Math.sin((f / fps) * 0.35);
  return (
    <AbsoluteFill style={{ background: "#1b1e25" }}>
      <Camera3d transform={orbit(angle, 5.2, 1.6)} projection={{ Perspective: { fov: FOV } }} />
      <Stage>
        <Model src={CHARACTER} animation="EmoteDance" />
      </Stage>
    </AbsoluteFill>
  );
}

/** Stand, with the camera making one full turn: frames 0/30/60/90 are front/left/back/right. */
function Turnaround() {
  const f = useCurrentFrame();
  const { durationInFrames } = useVideoConfig();
  const angle = (f / durationInFrames) * Math.PI * 2;
  return (
    <AbsoluteFill style={{ background: "#1b1e25" }}>
      <Camera3d transform={orbit(angle, 5.2, 1.6)} projection={{ Perspective: { fov: FOV } }} />
      <Stage>
        <Model src={CHARACTER} animation="Stand" />
      </Stage>
    </AbsoluteFill>
  );
}

/** Face close-up for checking the face, eyes and hair textures. */
function Face() {
  const f = useCurrentFrame();
  const { fps } = useVideoConfig();
  const angle = 0.35 * Math.sin((f / fps) * 0.5);
  return (
    <AbsoluteFill style={{ background: "#1b1e25" }}>
      <Camera3d
        transform={Transform.fromXyz(1.1 * Math.sin(angle), FACE[1] + 0.05, FACE[2] + 1.1 * Math.cos(angle)).lookingAt(FACE)}
        projection={{ Perspective: { fov: FOV } }}
      />
      <Stage>
        <Model src={CHARACTER} animation="Stand" />
      </Stage>
    </AbsoluteFill>
  );
}

registerRoot(() => (
  <>
    <Composition id="dance" component={Dance} width={1080} height={1350} fps={30} durationInFrames={288} />
    <Composition id="turnaround" component={Turnaround} width={1080} height={1350} fps={30} durationInFrames={120} />
    <Composition id="face" component={Face} width={1080} height={1080} fps={30} durationInFrames={60} />
  </>
));
