// Copyright 2027 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import * as THREE from "three";
import { OrbitControls } from "three/addons/controls/OrbitControls.js";
import { openBoat } from "./scene.js";
import source from "./boat.usda?raw";

const output = document.querySelector("output");
const finish = document.querySelector("#finish");
const height = document.querySelector("#height");
const undo = document.querySelector("#undo");

async function start() {
  const canvas = document.querySelector("canvas");
  const renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: true });
  renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(32, 1, 0.1, 100);
  const controls = new OrbitControls(camera, canvas);
  controls.enablePan = controls.enableZoom = false;
  controls.target.set(0, 1.4, 0);
  controls.minPolarAngle = 0.6;
  controls.maxPolarAngle = Math.PI / 2;
  const render = () => renderer.render(scene, camera);

  const boat = await openBoat(new TextEncoder().encode(source), work => {
    output.value = `/Boat · ${work.itemsRead} draw read\nRefills ${work.refills} · Triangulations ${work.triangulations}`;
  });
  const paper = new THREE.MeshBasicMaterial({ vertexColors: true, side: THREE.DoubleSide });
  scene.add(new THREE.Mesh(boat.geometry, paper));

  // The water is drawn by the host, outside the USD stage.
  for (const [radius, color] of [[1.85, 0x9dd7e0], [2.1, 0xb2dfe5], [2.36, 0xb2dfe5]]) {
    const water = new THREE.Mesh(
      new THREE.RingGeometry(radius === 1.85 ? 0 : radius - 0.015, radius, 96),
      new THREE.MeshBasicMaterial({ color }),
    );
    water.rotation.x = -Math.PI / 2;
    water.position.y = -0.01;
    scene.add(water);
  }

  function sync() {
    finish.textContent = boat.finish === "coral" ? "Use lagoon" : "Use coral";
    height.textContent = boat.tall ? "Lower sails" : "Raise sails";
    undo.disabled = !boat.canUndo;
    render();
  }
  finish.disabled = height.disabled = false;
  finish.onclick = () => { boat.changeFinish(); sync(); };
  height.onclick = () => { boat.changeSails(); sync(); };
  undo.onclick = () => { boat.undo(); sync(); };
  camera.position.set(3, 3.8, 8);
  controls.update();
  controls.addEventListener("change", render);
  const resize = new ResizeObserver(() => {
    camera.aspect = canvas.clientWidth / canvas.clientHeight;
    camera.zoom = Math.min(0.94, camera.aspect * 0.92);
    camera.updateProjectionMatrix();
    renderer.setSize(canvas.clientWidth, canvas.clientHeight, false);
    render();
  });
  resize.observe(canvas);
  sync();

  window.addEventListener("pagehide", event => {
    if (event.persisted) return;
    resize.disconnect();
    controls.dispose();
    scene.traverse(object => {
      if (!object.isMesh) return;
      if (object.geometry !== boat.geometry) object.geometry.dispose();
      object.material.dispose();
    });
    boat.dispose();
    renderer.dispose();
  });
}

start().catch(error => {
  output.value = error.message;
});
