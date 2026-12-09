import * as THREE from "three";

/**
 * 캔버스보다 `factor` 배 크게 그린 뒤, `factor`×`factor` 픽셀 평균으로 줄여 캔버스에 옮긴다(SSAA).
 *
 * 캔버스 자체를 크게 만들고 CSS 로 줄이는 방법은 2:1 까지만 통한다. 브라우저는 줄일 때
 * 이웃 2×2 만 섞어서, 그보다 크게 그리면 나머지 픽셀을 건너뛰어 계단이 오히려 거칠어진다.
 * 평균을 직접 내면 MSAA 가 다듬지 못하는 툰 명암 경계와 가는 머리카락 가닥도 고르게 섞인다.
 */
export class Supersampler {
  private readonly target: THREE.WebGLRenderTarget;
  private readonly material: THREE.ShaderMaterial;
  private readonly quadScene = new THREE.Scene();
  private readonly quadCamera = new THREE.OrthographicCamera(-1, 1, 1, -1, 0, 1);
  private readonly size = new THREE.Vector2();

  constructor(private readonly factor: number) {
    this.target = new THREE.WebGLRenderTarget(1, 1, {
      // 선형 색을 8비트에 담으면 어두운 쪽에 띠가 진다
      type: THREE.HalfFloatType,
      samples: 4,
    });
    this.material = new THREE.ShaderMaterial({
      uniforms: { source: { value: this.target.texture } },
      vertexShader: "void main() { gl_Position = vec4(position.xy, 0.0, 1.0); }",
      fragmentShader: /* glsl */ `
        uniform sampler2D source;
        void main() {
          ivec2 base = ivec2(gl_FragCoord.xy) * ${factor};
          vec4 sum = vec4(0.0);
          for (int y = 0; y < ${factor}; y++) {
            for (int x = 0; x < ${factor}; x++) {
              sum += texelFetch(source, base + ivec2(x, y), 0);
            }
          }
          // 알파를 곱한 선형 색으로 평균을 내고, sRGB 로 바꿀 때만 잠깐 알파를 푼다
          vec4 color = sum / float(${factor * factor});
          gl_FragColor = vec4(color.a > 0.0 ? color.rgb / color.a : vec3(0.0), 1.0);
          #include <colorspace_fragment>
          gl_FragColor = vec4(gl_FragColor.rgb * color.a, color.a);
        }`,
      blending: THREE.NoBlending,
      depthTest: false,
      depthWrite: false,
    });
    const quad = new THREE.Mesh(new THREE.PlaneGeometry(2, 2), this.material);
    quad.frustumCulled = false;
    this.quadScene.add(quad);
  }

  /** 캔버스 크기가 바뀐 뒤 부른다. 크게 그릴 버퍼를 캔버스 픽셀 수의 정확히 `factor` 배로 맞춘다 */
  resize(renderer: THREE.WebGLRenderer) {
    renderer.getDrawingBufferSize(this.size);
    this.target.setSize(this.size.x * this.factor, this.size.y * this.factor);
  }

  render(renderer: THREE.WebGLRenderer, scene: THREE.Scene, camera: THREE.Camera) {
    renderer.setRenderTarget(this.target);
    renderer.render(scene, camera);
    renderer.setRenderTarget(null);
    renderer.render(this.quadScene, this.quadCamera);
  }

  dispose() {
    this.target.dispose();
    this.material.dispose();
    for (const child of this.quadScene.children) (child as THREE.Mesh).geometry.dispose();
  }
}
