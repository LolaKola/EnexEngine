#version 450
layout(location = 0) in vec3 inPos;
layout(location = 1) in vec3 inColor;
layout(location = 2) in vec2 inUv;

layout(set = 0, binding = 0) uniform Camera { mat4 mvp; } cam;

layout(location = 0) out vec3 vColor;
layout(location = 1) out vec2 vUv;
layout(location = 2) out int vTexIndex;

void main() {
    gl_Position = cam.mvp * vec4(inPos, 1.0);
    vColor = inColor;
    vTexIndex = 0; // по умолчанию первая текстура
    vUv = inUv;
}