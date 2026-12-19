#version 450
#extension GL_EXT_nonuniform_qualifier : require

layout(location = 0) in vec3 vColor;
layout(location = 1) in vec2 vUv;

// Push-constant: индекс текстуры
layout(push_constant) uniform PushConstants { int texIndex; } pc;

// Bindless: массив текстур
layout(set = 0, binding = 1) uniform sampler2D textures[];

layout(location = 0) out vec4 outColor;

void main() {
    outColor = texture(textures[pc.texIndex], vUv) * vec4(vColor, 1.0);
}