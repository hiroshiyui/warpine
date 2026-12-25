#version 450
// The negative of what the subpass before drew.
layout(input_attachment_index = 0, set = 0, binding = 0) uniform subpassInput drawn;
layout(location = 0) out vec4 pel;
void main() { pel = vec4(1.0 - subpassLoad(drawn).rgb, 1.0); }
