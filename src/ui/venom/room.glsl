// The room: one gradient between two scenes, with enough noise to hide the 8-bit steps.
in vec2 vUv;
out vec4 frag;
uniform float uDark;
vec3 hex(float r, float g, float b) { return vec3(r, g, b) / 255.; }
vec3 ramp(vec3 a, vec3 b, vec3 c, float mid, float t) {
  return t < mid ? mix(a, b, t / mid) : mix(b, c, clamp((t - mid) / (1. - mid), 0., 1.));
}
void main() {
  vec2 d = (vec2(vUv.x, 1. - vUv.y) - vec2(.54, .44)) / vec2(1.2, .9);
  float t = length(d);
  vec3 light = ramp(hex(233., 235., 236.), hex(213., 216., 218.), hex(169., 176., 181.), .45, t);
  vec3 dark = ramp(hex(51., 55., 61.), hex(23., 25., 29.), hex(11., 12., 14.), .55, t);
  float n = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(.06711056, .00583715)))) - .5;
  frag = vec4(mix(light, dark, uDark) + n / 255., 1.);
}
