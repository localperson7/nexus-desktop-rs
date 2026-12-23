// Lays the new picture over the previous ones. The samples of every picture are shifted a little,
// so together they are finer than any single one. What has moved on is recognised by its colour
// and dropped at once: no trail stays behind the matter.
in vec2 vUv;
layout(location = 0) out vec4 past;   // what the next picture is laid over
layout(location = 1) out vec4 shown;  // the same for the screen

uniform sampler2D uRaw;
uniform sampler2D uPast;
uniform vec2 uJit;    // shift of the samples, in pixels of the new picture
uniform vec4 uNow;    // centre and half size of the form in this picture, from 0 to 1 of the height
uniform vec4 uWas;    // the same in the previous one; 0 in the last part when there is none
uniform float uMix;   // weight of the new picture
uniform float uRest;  // 1 while nothing moves: then all pictures count the same
uniform float uGlow;

vec3 aces(vec3 x) { return clamp((x * (2.51 * x + .03)) / (x * (2.43 * x + .59) + .14), 0., 1.); }
vec3 open(vec4 c) { vec3 e = c.rgb / max(c.a, 1e-4); return e / max(1. - max(e.r, max(e.g, e.b)), .02); }

// Catmull-Rom in five reads: the past does not get softer by being moved.
vec4 sharp(sampler2D t, vec2 uv, vec2 size) {
  vec2 p = uv * size, c = floor(p - .5) + .5, f = p - c;
  vec2 w0 = f * (-.5 + f * (1. - .5 * f)), w1 = 1. + f * f * (-2.5 + 1.5 * f);
  vec2 w2 = f * (.5 + f * (2. - 1.5 * f)), w3 = f * f * (-.5 + .5 * f), w12 = w1 + w2;
  vec2 a = (c - 1.) / size, b = (c + w2 / w12) / size, d = (c + 2.) / size;
  vec4 s = texture(t, vec2(b.x, a.y)) * (w12.x * w0.y) + texture(t, vec2(a.x, b.y)) * (w0.x * w12.y)
    + texture(t, b) * (w12.x * w12.y) + texture(t, vec2(d.x, b.y)) * (w3.x * w12.y) + texture(t, vec2(b.x, d.y)) * (w12.x * w3.y);
  float w = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
  return max(s / w, 0.);
}

void main() {
  vec2 rawSize = vec2(textureSize(uRaw, 0)), size = vec2(textureSize(uPast, 0));
  vec2 o = vUv * rawSize - uJit;
  ivec2 i = ivec2(floor(o)), top = ivec2(rawSize) - 1;
  vec4 sum = vec4(0.), m1 = vec4(0.), m2 = vec4(0.), lo = vec4(9.), hi = vec4(-9.);
  float all = 0.;
  for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) {
    ivec2 k = i + ivec2(x, y);
    vec4 c = texelFetch(uRaw, clamp(k, ivec2(0), top), 0);
    vec2 d = vec2(k) + .5 - o;
    float w = exp(-2.6 * dot(d, d));
    sum += c * w; all += w; m1 += c; m2 += c * c;
    lo = min(lo, c); hi = max(hi, c);
  }
  vec4 now = sum / all;
  // One broken sample must not live on in the past.
  if (any(isnan(now)) || any(isinf(now))) now = vec4(0.);
  float mixing = uMix;
  if (uMix < 1.) {
    float wide = size.x / size.y;
    vec2 q = (vec2(vUv.x * wide, vUv.y) - uNow.xy) / uNow.z * uWas.z + uWas.xy;
    vec4 was = sharp(uPast, vec2(q.x / wide, q.y), size);
    if (any(isnan(was)) || any(isinf(was))) was = now;
    if (uRest < .5) {
      m1 /= 9.;
      vec4 dev = sqrt(max(m2 / 9. - m1 * m1, 0.)) * 1.15 + .004;
      vec4 kept = clamp(was, max(m1 - dev, lo), min(m1 + dev, hi));
      // Where the past had to be bent a lot it was wrong: trust the new picture more.
      mixing = clamp(mixing + 1.2 * length(kept - was), 0., .85);
      was = kept;
    }
    now = mix(was, now, mixing);
  }
  past = now;

  vec3 c = now.a > .001 ? open(now) : vec3(0.);
  float a = now.a;
  // The brightest reflections spill a little light into the lens.
  if (uGlow > .001) {
    vec3 g = vec3(0.);
    for (int k = 3; k < 6; k++) {
      vec2 r = float(1 << k) * .55 / rawSize;
      vec4 s = textureLod(uRaw, vUv + r * vec2(1., .4), float(k)) + textureLod(uRaw, vUv + r * vec2(-.4, 1.), float(k))
        + textureLod(uRaw, vUv + r * vec2(-1., -.4), float(k)) + textureLod(uRaw, vUv + r * vec2(.4, -1.), float(k));
      g += s.rgb;
    }
    g *= uGlow / 12.;
    vec3 all3 = c * a + g;
    a = a + (1. - a) * clamp(max(g.r, max(g.g, g.b)) * 1.4, 0., 1.);
    c = all3 / max(a, 1e-4);
  }
  c = pow(aces(c * .95), vec3(1. / 2.2));
  // One step of noise hides the steps of eight bits.
  float n = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(.06711056, .00583715)))) - .5;
  shown = vec4(clamp(c + n / 255., 0., 1.), a);
}
