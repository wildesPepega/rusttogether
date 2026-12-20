// Render the raised button caps once. The transparent lighting layer sits
// between each button's CSS colour and its native text, icons and focus ring.
export async function lightButtons() {
  const canvas = document.createElement('canvas');
  const context = canvas.getContext('webgl2', { alpha: true, antialias: true, premultipliedAlpha: false });
  if (!context) return;
  const THREE = await import('../vendor/three.module.min.js');
  const renderer = new THREE.WebGLRenderer({ canvas, context, alpha: true });
  const scene = new THREE.Scene();
  const camera = new THREE.OrthographicCamera(-50, 50, 20, -20, 1, 200);
  camera.position.z = 100;
  renderer.setSize(400, 160, false);

  // The key light catches the upper bevel. A warm shade on the side wall
  // leaves the original paper, petrol and lime colours visible through it.
  const material = new THREE.ShaderMaterial({
    vertexShader: `
      varying vec3 surface;
      varying float height;
      void main() {
        surface = normalMatrix * normal;
        gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
        height = gl_Position.y;
      }`,
    fragmentShader: `
      varying vec3 surface;
      varying float height;
      void main() {
        vec3 n = normalize(surface);
        vec3 light = normalize(vec3(-0.35, 0.85, 0.55));
        float shine = pow(max(dot(n, light), 0.0), 9.0);
        float shade = 0.36 * (1.0 - smoothstep(0.0, 0.85, n.z));
        float value = 0.14 * height + 0.55 * shine - shade;
        vec3 tint = value > 0.0 ? vec3(1.0, 1.0, 0.97) : vec3(0.15, 0.06, 0.02);
        gl_FragColor = vec4(tint, abs(value));
      }`,
  });

  function renderCap(name, radius) {
    const shape = new THREE.Shape();
    const bevel = 3;
    const x = 50 - radius;
    const y = 20 - radius;
    const r = radius - bevel;
    shape.absarc(x, y, r, 0, Math.PI / 2);
    shape.absarc(-x, y, r, Math.PI / 2, Math.PI);
    shape.absarc(-x, -y, r, Math.PI, Math.PI * 1.5);
    shape.absarc(x, -y, r, Math.PI * 1.5, Math.PI * 2);
    const geometry = new THREE.ExtrudeGeometry(shape, {
      depth: 8, bevelSize: bevel, bevelThickness: bevel, bevelSegments: 8, curveSegments: 12,
    }).center();
    const mesh = new THREE.Mesh(geometry, material);
    scene.add(mesh);
    try {
      for (const [pose, angle] of [['up', -.36], ['hover', -.47], ['down', -.06]]) {
        mesh.rotation.x = angle;
        const bounds = new THREE.Box3().setFromObject(mesh, true);
        camera.top = bounds.max.y;
        camera.bottom = bounds.min.y;
        camera.updateProjectionMatrix();
        renderer.render(scene, camera);
        document.documentElement.style.setProperty(`--${name}-${pose}`, `url("${canvas.toDataURL()}")`);
      }
    } finally {
      scene.remove(mesh);
      geometry.dispose();
    }
  }

  try {
    renderCap('cap', 20);
    renderCap('tab', 9);
  } finally {
    material.dispose();
    renderer.dispose();
    renderer.forceContextLoss();
  }
}
