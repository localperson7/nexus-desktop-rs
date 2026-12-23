// VENOM: one body of ferrofluid, described as a signed distance field and lit by a photographic
// studio of four softboxes. Everything the matter can become is a function below; two of them are
// blended while it changes shape.
//
// The palette of the studio and of the thin film follows the INK & FOG identity.
in vec2 vUv;
out vec4 frag;

uniform int uPass;       // 0 finds where the body begins for every tile, 1 draws it
uniform sampler2D uTiles;

uniform vec2 uRes;
uniform vec4 uStage;     // centre in pixels from the bottom left, half size in pixels, floor on/off
uniform vec4 uForm;      // from, to, progress of the change, agitation of the change
uniform vec4 uA[2];      // live values of the outgoing [0] and incoming [1] form
uniform vec4 uB[2];
uniform float uBars[32];
uniform float uT;        // seconds, stands still when the matter rests
uniform float uDark;
uniform float uLife;     // strength of every liquid detail: spikes, arms, drops
uniform vec4 uMouse;     // position in form units, pull of the magnet, how hard it is pressed
uniform vec2 uFlow;      // how fast the magnet moves
uniform vec4 uGrab;      // where the skin was taken, how far it has been pulled
uniform vec4 uRings[4];  // waves on the skin: position, age in seconds, strength
uniform vec4 uDrops[10]; // free drops: position, radius
uniform int uDropCount;
uniform vec4 uMood;      // joy, dismay, beat of the profile, light travelling around
uniform vec2 uTilt;
uniform vec2 uJit;       // sub-pixel offset used while a still picture is being refined
uniform vec2 uCost;      // march steps, strength of reflections between the bodies

const float PI = 3.14159265;
const float PHI = 1.61803399;
const float FLOOR_Y = -1.02;

float hash(float n) { return fract(sin(n * 12.9898) * 43758.5453); }
mat2 rot(float a) { float c = cos(a), s = sin(a); return mat2(c, -s, s, c); }
float smin(float a, float b, float k) {
  float h = max(k - abs(a - b), 0.) / k;
  return min(a, b) - h * h * k * .25;
}

// Nearest point of a spherical Fibonacci lattice (Keinert et al. 2015): direction and index.
// Like smoothstep, but also defined when the ramp goes down.
float ramp(float a, float b, float x) { float t = clamp((x - a) / (b - a), 0., 1.); return t * t * (3. - 2. * t); }
vec2 ramp(vec2 a, vec2 b, vec2 x) { return vec2(ramp(a.x, b.x, x.x), ramp(a.y, b.y, x.y)); }

// Strength of the magnet at the point being looked at; set once in `solid`.
float gNear = 0.;
// What reflections and shadows leave out: loose drops, and for shadows the borders of empty cells.
bool gCalm = false, gSoft = false;
float border(float far) { return gSoft ? 9. : far; }

vec4 seat(float i, float n) {
  float ph = 2. * PI * fract(i * PHI), z = 1. - (2. * i + 1.) / n, st = sqrt(max(0., 1. - z * z));
  return vec4(cos(ph) * st, sin(ph) * st, z, i);
}
// The four candidates around a direction. The nearest one is among them.
void around(vec3 p, float n, out vec4 c[4]) {
  float phi = min(atan(p.y, p.x + 1e-6), PI), ct = p.z;
  float k = max(2., floor(log(n * PI * sqrt(5.) * max(1. - ct * ct, 1e-4)) / log(PHI * PHI)));
  float fk = pow(PHI, k) / sqrt(5.);
  vec2 F = vec2(round(fk), round(fk * PHI));
  vec2 ka = 2. * F / n;
  vec2 kb = 2. * PI * (fract((F + 1.) * (PHI - 1.)) - (PHI - 1.));
  mat2 iB = mat2(ka.y, -ka.x, kb.y, -kb.x) / (ka.y * kb.x - ka.x * kb.y);
  vec2 g = floor(iB * vec2(phi, ct - 1. + 1. / n));
  for (int s = 0; s < 4; s++) c[s] = seat(clamp(dot(F, vec2(s & 1, s >> 1) + g), 0., n - 1.), n);
}
vec4 lattice(vec3 p, float n) {
  vec4 c[4];
  around(p, n, c);
  vec4 r = c[0];
  for (int s = 1; s < 4; s++) if (dot(c[s].xyz, p) > dot(r.xyz, p)) r = c[s];
  return r;
}

// A magnetised drop: calm skin between needles that stand on every lattice point. All needles
// around are joined, so there is no seam between two of them.
float urchin(vec3 p, float R, float H, float n, vec3 field) {
  float l = length(p), d = l - R;
  H = H * uLife * (1. + uMood.x) + .20 * gNear * R / .4;
  if (H < .006) return d;
  if (d > H * 1.7 + .12) return d - H * 1.65;
  vec4 c[4];
  around(p / max(l, 1e-4), n, c);
  float w = sqrt(4. * PI / n) * .52 * R * ramp(0., .10, H), needles = 9.;
  for (int i = 0; i < 4; i++) {
    vec3 f = c[i].xyz;
    if (i > 0 && c[i].w == c[i - 1].w) continue;
    float along = dot(p, f) - R * .97;
    if (along < -.5 * R) continue;
    float own = hash(c[i].w);
    float h = H * (.50 + .55 * own * own + .10 * sin(uT * 1.6 + c[i].w * 1.7)) * (.45 + 1.10 * ramp(-.5, 1., dot(f, field)));
    float t = clamp(along / h, 0., 1.);
    // A needle leans after the magnet, its tip more than its foot.
    vec3 q = p - f * (along + R * .97) - vec3(uFlow * .16, 0.) * t * t * h * 3.;
    float side = length(q);
    float cone = along > h ? length(vec2(side, along - h)) : (side - w * pow(1. - t, 2.7) - .02 * w * (1. - t)) * .60;
    needles = smin(needles, cone, w * .22);
  }
  return smin(d, needles, max(w * .85, .002));
}

// Arms thrown out of a body: a wide foot, a thread, and a round drop that is about to leave.
float splash(vec3 p, float R, float L, float n, float seed, float share, vec3 gust) {
  L *= uLife;
  float l = length(p);
  if (L < .01) return 9.;
  if (l > R + L * 1.7 + .2) return l - R - L * 1.6;
  vec4 f = lattice(p / max(l, 1e-4), n);
  float id = f.w + seed * 17.;
  float far = border(max(.05, sqrt(4. * PI / n) * .34 * l));
  float lee = dot(f.xyz, gust);
  if (hash(id) > share * ramp(-.35, .75, lee) * 1.5) return far;
  // Every arm stretches and draws back in its own time.
  float live = .84 + .16 * sin(uT * (.35 + .4 * hash(id + 8.8)) + id);
  float reach = L * (.35 + 1.25 * pow(hash(id + 3.1), 1.6)) * (.6 + .5 * max(lee, 0.)) * live;
  float along = dot(p, f.xyz) - R;
  vec3 e = normalize(cross(f.xyz, vec3(.31, .87, .39))), g = cross(f.xyz, e);
  float s = clamp(along / max(reach, .01), 0., 1.2);
  float bend = (hash(id + 5.7) - .5) * .30 * reach;
  vec3 q = p - (e * bend + g * bend * .6 + vec3(uFlow * .05, 0.)) * s * s;
  float side = length(q - f.xyz * dot(q, f.xyz));
  float slim = 1. - ramp(0., 1., s);
  float thread = side - .0028 - .010 * slim - min(min(.070, reach * .32), .30 * sqrt(4. * PI / n) * l) * exp(-max(along, 0.) * 13.) * slim;
  thread = max(thread, along - reach);
  float rb = .012 + .030 * hash(id + 9.3) * hash(id + 2.2);
  vec3 b = q - f.xyz * (R + reach);
  float drop = length(b) - rb;
  return min(smin(thread, drop, .030) * .7, far);
}

// Loose drops hanging around a body.
float mist(vec3 p, float R, float spread, float n, float seed) {
  if (gCalm) return 9.;
  float l = length(p);
  if (uLife < .05 || l > R + spread + .3) return max(l - R - spread, .1);
  vec4 f = lattice(p / max(l, 1e-4), n);
  float id = f.w + seed * 31.;
  float far = max(.05, sqrt(4. * PI / n) * .36 * l);
  if (hash(id) > .40 * uLife) return far;
  float sz = .006 + .030 * pow(hash(id + 1.3), 5.);
  float at = R + spread * (.35 + .65 * hash(id + 4.4)) + .02 * sin(uT * .8 + id);
  return min(length(p - f.xyz * at) - sz, far);
}

float strand(vec3 p, vec3 a, vec3 b, float r0, float r1, float sag) {
  vec3 q = p - a, d = b - a;
  float h = clamp(dot(q, d) / dot(d, d), 0., 1.);
  // Both the sag and the waist run out flat, or the skin would show a cut at the ends.
  q.y += sag * 16. * h * h * (1. - h) * (1. - h);
  h = clamp(dot(q, d) / dot(d, d), 0., 1.);
  float e = abs(2. * h - 1.);
  return length(q - d * h) - mix(r1, r0 * .92, e * e * (3. - 2. * e));
}

// Free drops keep a distance from the body they came from.
float loose(float d, float drops) { return min(d, max(drops, .075 - d)); }

float slab(vec3 p, vec3 b, float r) {
  vec3 q = abs(p) - b + r;
  return length(max(q, 0.)) + min(max(q.x, max(q.y, q.z)), 0.) - r;
}
float disc(vec3 p, float r, float h, float e) { // axis z
  vec2 q = vec2(length(p.xy) - r, abs(p.z) - h) + e;
  return length(max(q, 0.)) + min(max(q.x, q.y), 0.) - e;
}
float ripple(vec3 p) {
  return sin(p.x * 3.1 + sin(p.y * 2.3 + uT * .5) * 1.4) * sin(p.y * 3.7 - uT * .4) * sin(p.z * 2.9 + 1.);
}
// Liquid standing on the floor under a form.
float puddle(vec3 p, vec3 c, vec3 r) {
  p = (p - c) / r;
  float l = length(p);
  return (l - 1.) * min(r.y, min(r.x, r.z)) * .8;
}

// ---- forms ------------------------------------------------------------------------------------

// Panel: four masses of one body. Load raises the spikes, use of memory and disk feeds the volume.
float core(vec3 p, vec4 a) {
  vec4 v = max(a, vec4(0.));
  vec3 up = normalize(vec3(uMouse.xy * .5 * uMouse.z + vec2(.12, .55), .75));
  float R0 = .40 + .012 * sin(uT * 1.1);
  vec3 c0 = p - vec3(.02, .26, 0.);
  c0.xz *= rot(uT * .05 + .4);
  float d = urchin(c0, R0, .06 + .50 * pow(v.x, 1.2), 150., up);
  vec3 c1 = p - vec3(.74, -.20, .08);
  float R1 = a.y < 0. ? .16 : .235;
  d = smin(d, urchin(c1.zxy, R1, .04 + .32 * pow(v.y, 1.2), 90., up.zxy), .07);
  vec3 c2 = p - vec3(-.66, -.36, .10);
  float R2 = .17 + .15 * v.z;
  d = smin(d, length(c2 * vec3(1., 1.06, 1.)) - R2 - .008 * ripple(p * 2.), .10);
  vec3 c3 = p - vec3(.14, -.66, .16);
  float R3 = .11 + .11 * v.w;
  d = smin(d, length(c3 * vec3(.86, 1.25, .9)) - R3, .10);
  d = smin(d, strand(p, vec3(.02, .16, 0.), vec3(.74, -.20, .08), .13, .016, .05), .12);
  d = smin(d, strand(p, vec3(-.06, .10, .05), vec3(-.66, -.36, .10), .13, .022, .10), .12);
  d = smin(d, strand(p, vec3(-.62, -.42, .10), vec3(.14, -.66, .16), .09, .012, .06), .09);
  d = smin(d, strand(p, vec3(.70, -.28, .08), vec3(.16, -.64, .16), .09, .010, .05), .09);
  d = smin(d, splash(p - vec3(-.66, -.36, .10), R2, .33, 30., 2., .5, vec3(-.86, .2, .46)), .04);
  d = smin(d, splash(c1, R1, .27, 34., 5., .42, vec3(.80, .25, .54)), .03);
  return loose(d, mist(p - vec3(.05, -.1, 0.), .55, .75, 90., 1.));
}

// Monitor: a trough of ferrofluid, one crest for every thread of the processor.
float comb(vec3 p, vec4 a) {
  float n = max(a.x, 1.), w = 3.7 / n;
  p.yz *= rot(.20);
  p.y += .30;
  float base = slab(p - vec3(0., -.06, 0.), vec3(1.93, .075, .20), .07) - .006 * ripple(p * 3.);
  float d = base;
  float x = p.x / w + n * .5 - .5;
  float i0 = floor(x);
  for (int k = 0; k < 2; k++) {
    float i = i0 + float(k);
    if (i < 0. || i > n - 1.) continue;
    float h = .035 + 1.12 * uBars[int(i)];
    vec3 q = p - vec3((i - n * .5 + .5) * w, 0., .02 * sin(i * 2.1));
    float t = clamp(q.y / h, 0., 1.);
    float r = w * .50 * pow(1. - t, 1.9) + .004;
    float side = length(q.xz * vec2(1., .8));
    if (q.y < 0.) side = length(vec2(max(side - w * .4, 0.), q.y)) + w * .4;
    float c = q.y > h ? length(vec2(side, q.y - h)) : (side - r) * .66;
    d = smin(d, c, .05);
  }
  return d;
}

// Audio: a driver with a pool of ferrofluid in its cone. Left and right halves follow the real level.
float driver(vec3 p, vec4 a) {
  p.y -= .06;
  p.yz *= rot(.96);
  p.xy *= rot(.10);
  float r = length(p.xy);
  float d = disc(p - vec3(0., 0., -.16), .98, .13, .05);
  d = max(d, -(disc(p - vec3(0., 0., .02), .86, .13, .03)));
  float ring = length(vec2(r - .90, p.z + .035)) - .052;
  d = smin(d, ring, .03);
  // surround: two rolled edges
  d = smin(d, length(vec2(r - .755, p.z + .115)) - .050, .03);
  float lvl = mix(a.x, a.y, ramp(-.35, .35, p.x));
  // pool with a hexagonal field of crests
  float pool = p.z + .125 - .10 * exp(-r * r * 5.) * (.5 + lvl);
  if (r < .78 && p.z < .95) {
    vec2 s = vec2(1., 1.7320508) * .125;
    vec2 g0 = p.xy - s * floor(p.xy / s + .5), g1 = p.xy - s * (floor(p.xy / s) + .5);
    vec2 g = dot(g0, g0) < dot(g1, g1) ? g0 : g1;
    vec2 c = p.xy - g;
    float cr = length(c), id = c.x * 7.1 + c.y * 13.7;
    float env = exp(-cr * cr * 5.2) * ramp(.70, .52, cr);
    float e = mix(a.x, a.y, ramp(-.3, .3, c.x));
    float h = (.06 + (1.25 * pow(max(e, 0.), 1.4) + .35 * gNear * step(cr, .70)) * (.35 + .65 * uLife)) * env * (.80 + .2 * hash(id) + .10 * sin(uT * 9. + id * 3.) * e) + .012 * uLife;
    float z0 = -.125 + .10 * exp(-cr * cr * 5.) * (.5 + e);
    float z = p.z - z0 + .02;
    float t = clamp(z / (h + .02), 0., 1.);
    float k = length(g - c * .35 * t * h);
    float cone = z > h + .02 ? length(vec2(k, z - h - .02)) : (k - .066 * pow(1. - t, 1.8) - .003) * .6;
    pool = smin(pool, cone, .05);
  }
  d = smin(d, max(max(pool, r - .72), -.24 - p.z), .04);
  return d;
}

// Intelligence: joined nodes. Work makes them trade places and grow spikes.
float neurons(vec3 p, vec4 a) {
  float busy = a.x, s = uT * (.10 + .0 * busy) + a.z;
  vec3 up = normalize(vec3(uMouse.xy * .6 * uMouse.z, 1.));
  p.xz *= rot(.35 * sin(s) + a.z * .6);
  vec3 c0 = vec3(.46, .20, 0.), c1 = vec3(-.18, .66, -.12), c2 = vec3(-.40, -.42, .16);
  float w = busy * .10;
  c0 += w * vec3(sin(a.z * 2.1), cos(a.z * 1.7), 0.);
  c1 += w * vec3(cos(a.z * 1.9), sin(a.z * 2.3), 0.);
  c2 += w * vec3(sin(a.z * 1.6 + 2.), cos(a.z * 2.6), 0.);
  float d = urchin(p - c0, .34, .20 * busy, 130., up);
  d = smin(d, urchin(p - c1, .22, .17 * busy, 90., up), .06);
  d = smin(d, urchin(p - c2, .38, .22 * busy, 150., up), .06);
  d = smin(d, strand(p, c0, c1, .14, .020, .10), .13);
  d = smin(d, strand(p, c0, c2, .20, .034, .06), .16);
  d = smin(d, strand(p, c1, c2, .10, .011, -.10), .10);
  d = smin(d, splash(p - c1, .20, .52, 34., 3., .55, vec3(-.30, .92, .25)), .035);
  d = smin(d, splash(p - c2, .36, .50, 44., 8., .42, vec3(-.90, .15, .4)), .035);
  d = smin(d, splash(p - c0, .32, .55, 40., 6., .45, vec3(.82, .40, .4)), .035);
  return loose(d, mist(p, .55, .55, 90., 4.));
}

// Shortcuts: keycaps standing in liquid. `a` says how far each one is pressed.
float keys(vec3 p, vec4 a, vec4 b) {
  float n = max(b.x, 1.);
  p.yz *= rot(.50);
  p.xz *= rot(.22);
  p.xy *= rot(.04);
  float d = 9.;
  float web = 9.;
  for (int i = 0; i < 3; i++) {
    if (float(i) >= n) break;
    float x = (float(i) - (n - 1.) * .5) * .82;
    float push = a[i];
    vec3 q = p - vec3(x, 0., .10 - .17 * push);
    float grow = 1. - .16 * clamp(q.z + .25, 0., .6);
    vec3 e = vec3(.355 * grow, .355 * grow, .25);
    float k = slab(q, e, .085) * .92;
    // a dish for the finger
    k = -smin(-k, length(q - vec3(0., 0., 1.92)) - 1.70, .03);
    d = smin(d, k, .05);
  }
  float half_ = (n - 1.) * .41 + .34;
  web = slab(p - vec3(0., 0., -.21), vec3(half_, .30, .055), .05) - .02 * ripple(p * 2.6);
  d = smin(d, web, .16);
  d = smin(d, splash((p - vec3(half_ - .1, -.12, -.16)), .20, .36, 30., 7., .6, vec3(.95, -.1, .3)), .05);
  d = smin(d, splash((p - vec3(-half_ + .1, .06, -.18)), .20, .34, 30., 11., .6, vec3(-.95, .2, .25)), .05);
  return loose(d, mist(p, .85, .40, 80., 6.));
}

// Condition and action, or source and result: two bodies and what flows between them.
// a.x bridge, a.y how much has moved over, a.z edges of the first body, a.w edges of the second.
float link(vec3 p, vec4 a) {
  float moved = clamp(a.y, 0., 1.), bridge = clamp(a.x, 0., 1.);
  vec3 cA = vec3(-.70, .16, 0.), cB = vec3(.70, -.12, 0.);
  float rA = mix(.44, .13, moved), rB = mix(a.w > .5 ? .13 : .34, .44, a.w > .5 ? moved : 1.);
  vec3 qa = p - cA, qb = p - cB;
  qa.xz *= rot(.62); qa.yz *= rot(.36);
  qb.xz *= rot(-.55); qb.yz *= rot(.36);
  float edge = .82;
  float A = mix(length(qa) - rA, slab(qa, vec3(rA * edge), .035), a.z);
  float B = length(qb) - rB;
  if (a.w > .5) {
    float s = ramp(.35, 1., moved);
    float shape = a.w < 1.5 ? slab(qb, vec3(rB * 1.12, rB * .74, rB * .30), .03)       // frame
      : a.w < 2.5 ? disc(qb, rB * 1.02, rB * .16, .03)                                  // record
      : slab(qb, vec3(rB * .92, rB * .92, rB * .10), .02);                              // print
    B = mix(B, shape, s);
  }
  float melt = moved * (1. - moved) * 4.;
  A -= .03 * melt * ripple(p * 4.);
  B -= .02 * melt * ripple(p * 5. + 2.);
  float d = min(A, B);
  if (bridge > .01) {
    float s = strand(p, cA, cB, .20 * bridge, mix(.004, .040, bridge) + .035 * melt, .10 * (1.2 - bridge));
    float wave = .5 + .5 * sin((p.x * 6. - uT * 3.2));
    s -= melt * .035 * wave;
    d = smin(d, s, .13 * bridge + .01);
  } else {
    // a broken bridge: two threads that no longer meet
    vec3 eA = cA + vec3(.58, -.10, 0.), eB = cB + vec3(-.46, .10, 0.);
    d = smin(d, strand(p, cA, eA, .05, .012, .05), .10);
    d = smin(d, strand(p, cB, eB, .05, .010, .05), .10);
    d = smin(d, min(length(p - eA) - .038, length(p - eB) - .046), .05);
  }
  d = smin(d, splash(p - cA - vec3(-.62, .50, -.10) * rA, rA * .38, .32 + .08 * melt, 30., 4., .5 + .25 * melt, vec3(-.72, .66, .20)), .035);
  d = smin(d, splash(p - cB, rB, .48, 34., 9., .45, vec3(.86, -.25, .42)), .035);
  return loose(d, mist(p, .75, .32, 80., 9.));
}

// Video: a reel, and the strip that leaves it while a download runs.
float reel(vec3 p, vec4 a) {
  p.xz *= rot(-.52);
  p.yz *= rot(.16);
  vec3 q = p - vec3(.12, .18, 0.);
  float r = length(q.xy);
  vec3 s = q;
  s.xy *= rot(a.y);
  float side = abs(abs(s.z) - .17) - .030;
  float plate = max(r - .82, side);
  float an = atan(s.y, s.x), step5 = 2. * PI / 5.;
  float m = (floor(an / step5) + .5) * step5;
  vec2 h = s.xy - vec2(cos(m), sin(m)) * .49;
  plate = -smin(-plate, length(h) - .205, .03);
  plate = max(plate, -(r - .085));
  float rim = length(vec2(r - .82, abs(q.z) - .17)) - .036;
  float d = smin(plate, rim, .03);
  d = min(d, max(max(r - .20, abs(q.z) - .19), .085 - r));
  // the wound film
  float roll = .30 + .40 * clamp(a.x, 0., 1.);
  d = min(d, max(r - roll, abs(q.z) - .135) + .003 * sin(r * 190.) * step(r, roll + .02));
  // the free end: a strip with perforation that falls and curls
  float u = clamp((q.x + 1.55) / 1.55, 0., 1.);
  float y0 = -roll + .002 - .42 * pow(1. - u, 2.) + .10 * sin((1. - u) * 5.);
  vec2 strip = vec2(abs(q.z) - .15, abs(q.y - y0) * .74 - .009);
  float film = max(max(strip.x, strip.y), max(q.x, -q.x - 1.55));
  float hole = max(abs(abs(q.z) - .118) - .014, abs(fract(q.x * 9. + a.y * 1.9098593) - .5) / 9. - .022);
  film = max(film, -hole);
  d = min(d, film * .8);
  d = smin(d, splash(q - vec3(.42, .52, 0.), .22, .52, 30., 12., .6, vec3(.72, .66, .2)) , .05);
  return loose(d, mist(q, .85, .36, 80., 8.));
}

// Settings: a machined knob rising out of the liquid it controls.
float knob(vec3 p, vec4 a) {
  vec3 w = p;
  p -= vec3(.10, .12, 0.);
  p.xz *= rot(.46);
  p.yz *= rot(.62);
  float r = length(p.xy), an = atan(p.y, p.x) + a.x;
  float teeth = .012 * ramp(.05, -.02, p.z - .06) * (abs(fract(an * 48. / (2. * PI)) - .5) * 4. - 1.);
  float d = disc(p, .74 + teeth, .23, .035);
  float bezel = length(vec2(r - .705, p.z - .222)) - .028;
  d = smin(d, bezel, .012);
  float dome = length(p - vec3(0., 0., -2.36)) - 2.66;
  // the index line, cut into the face
  vec2 cut = vec2(p.x * cos(a.x) - p.y * sin(a.x), p.x * sin(a.x) + p.y * cos(a.x));
  dome = max(dome, -max(max(abs(cut.x) - .022, abs(cut.y - .46) - .15), .23 - p.z));
  d = min(d, max(max(dome, r - .665), -p.z));
  float pull = length(p.xy * rot(.3) * vec2(.8, 1.) - vec2(-.18, -.62)) ;
  d = smin(d, strand(w, vec3(-.46, -.38, .10), vec3(-1.05, -1.0, .15), .22, .055, .10), .22);
  d = smin(d, strand(w, vec3(-.55, .22, .05), vec3(-.95, -.72, .12), .12, .014, .16), .10);
  d = smin(d, strand(w, vec3(-.10, -.55, .10), vec3(-.55, -.98, .12), .15, .030, .02), .14);
  d = smin(d, puddle(w, vec3(-.86, -1.04, .15), vec3(.60, .085, .40)), .20);
  d = smin(d, splash(w - vec3(-.42, .36, 0.), .20, .62, 30., 14., .6, vec3(-.45, .88, .1)), .06);
  d = smin(d, splash(w - vec3(-.70, -.55, .1), .16, .42, 30., 17., .55, vec3(-.90, .3, .2)), .05);
  return loose(d, mist(w - vec3(-.1, .1, 0.), .85, .34, 80., 11.));
}

// Profiles. Each one has a character of its own, and moves like it. ------------------------------
float star(vec3 p, vec4 a) { // Игровой: gathered, on alert; the needles strike in a quick beat
  float beat = pow(max(0., sin(uT * 2.7)), 5.) + .55 * pow(max(0., sin(uT * 2.7 + 5.5)), 7.);
  p.xz *= rot(uT * .24 + .3);
  p.xy *= rot(.16 * sin(uT * .8));
  vec3 aim = normalize(vec3(cos(uT * 1.1) + uMouse.x * uMouse.z * 2., .8 * sin(uT * .83) + uMouse.y * uMouse.z * 2., .55));
  float d = urchin(p, .42 - .035 * beat, .46 + .34 * beat, 78., aim);
  d = smin(d, urchin(p.yzx, .44, .10 + .10 * beat, 260., aim.yzx), .03);
  return loose(d, mist(p, .72 + .14 * beat, .45, 90., 2.));
}
// Turns in quarters, each with a soft start and an exact stop.
float clockwork(float t) { float f = fract(t); return (floor(t) + ramp(0., 1., clamp(f * 2.6, 0., 1.))) * PI * .5; }
float slabs(vec3 p, vec4 a) { // Рабочий: three plates in order, joined by threads, turning one after another
  p.y -= .02;
  p.xz *= rot(.785);
  float d = 9.;
  for (int i = 0; i < 3; i++) {
    float f = float(i), y = .56 - .56 * f;
    vec3 q = p - vec3(0., y, 0.);
    q.xz *= rot(clockwork(uT * .16 - f * .10));
    float b = .50 + .10 * f;
    float skin = .022 * uLife * ripple(q * vec3(2.4, 1., 2.4) + f * 3.) * ramp(-.02, .06, q.y);
    d = min(d, slab(q, vec3(b, .062, b), .020) * .9 - skin);
  }
  vec2 g = p.xz, c = (floor(g / .20) + .5) * .20;
  c = clamp(c, vec2(-.42), vec2(.42));
  float id = c.x * 11.3 + c.y * 7.7;
  if (p.y < .60 && p.y > -.62 && hash(id) < .62) {
    float yy = fract((p.y - .56) / .56 + 1.) * 2. - 1.;
    vec2 o = c + .05 * vec2(hash(id + 1.) - .5, hash(id + 2.) - .5);
    // A bead runs down every thread at an even pace.
    float fallen = (fract(p.y * .9 + uT * .22 + hash(id + 5.)) - .5) * 16.;
    float bead = .020 * exp(-fallen * fallen) * (1. - pow(abs(yy), 6.));
    float th = length(g - o) - mix(max(.0055, 1.3 / uStage.z), .055, pow(abs(yy), 5.)) - bead;
    d = smin(d, max(th * .5, abs(p.y) - .56), .05);
    // The next cell may hold another thread: never step far beyond this one.
    vec2 e = abs(g - c);
    d = min(d, border(abs(.10 - max(e.x, e.y)) + .045));
  } else if (p.y < .60 && p.y > -.62) {
    vec2 e = abs(g - c);
    d = min(d, border(abs(.10 - max(e.x, e.y)) + .045));
  } else d = min(d, border(.12 + max(0., d)));
  return d;
}
float moon(vec3 p, vec4 a) { // Ночной: a crescent asleep above still liquid; now and then it lets go of one drop
  float air = sin(uT * .55);
  vec3 q = p - vec3(0., .14 + .022 * air, 0.);
  q.xy *= rot(.42 + .03 * sin(uT * .33));
  q.xz *= rot(.30);
  float d = -smin(-(length(q) - .72), length(q - vec3(.34, .06, .30)) - .62, .05);
  float t = fract(uT * .085), fall = clamp((t - .55) / .13, 0., 1.);
  float grow = ramp(.10, .50, t) * (1. - step(1., fall));
  vec3 lip = vec3(.05, -.60 + .022 * air, .1);
  vec3 f = p - lip - vec3(0., -.05 * grow - .40 * fall * fall, 0.);
  d = smin(d, length(f * vec3(1., 1. - .25 * grow * (1. - fall), 1.)) - .052 * grow, .10 * (1. - fall) + .01);
  // The still surface answers with one ring.
  float age = (t - .68) * 11.8, rr = length((p.xz - vec2(.05, .1)) * vec2(1., 1.6));
  float ring = t > .68 ? .030 * exp(-age * .8) * sin(clamp((rr - age * .42) * 22., -PI, PI)) * exp(-rr * 1.2) : 0.;
  return smin(d, puddle(p - vec3(0., ring, 0.), vec3(0., -1.02, 0.), vec3(1.05, .060, .62)), .06);
}
float focus(vec3 p, vec4 a) { // Фокус: a ring whose needles all point at the one thing inside
  vec3 q = p;
  q.xz *= rot(-.48 + .10 * sin(uT * .24));
  q.yz *= rot(.12 + .05 * sin(uT * .19));
  float r = length(q.xy), an = atan(q.y, q.x);
  float d = length(vec2(r - .82, q.z)) - .080 - .010 * ripple(q * 3.);
  float n = 44., id = floor(an / (2. * PI) * n) + .5, m = id / n * 2. * PI;
  vec2 dir = vec2(cos(m), sin(m));
  vec2 g = vec2(dot(q.xy, dir), dot(q.xy, vec2(-dir.y, dir.x)));
  // A slow wave walks around the ring.
  float h = uLife * (.07 + .24 * pow(.5 + .5 * sin(m * 2. - uT * .55), 3.)) + .12 * gNear;
  float along = .77 - g.x, t = clamp(along / h, 0., 1.);
  float cone = along > h ? length(vec3(g.y, q.z, along - h)) : (length(vec2(g.y, q.z)) - .056 * pow(1. - t, 2.4)) * .6;
  d = smin(d, max(cone, -along - .05), .045);
  vec3 b = q;
  b.xy *= rot(.785 + uT * .11);
  b.xz *= rot(uT * .17);
  return min(d, slab(b, vec3(.17), .012));
}
float wave(vec3 p, vec4 a) { // Медиа: a standing row of bars that a rhythm walks through
  p.xz *= rot(-.42 + .05 * sin(uT * .5));
  float w = .165, i = clamp(round(p.x / w), -7., 7.);
  float d = 9.;
  for (int k = -1; k <= 1; k++) {
    float j = clamp(i + float(k), -7., 7.);
    float e = .5 + .5 * sin(j * .82 - uT * 2.5);
    e = exp(-j * j * .038) * (.16 + .52 * e * e + .22 * abs(sin(j * 1.35 + uT * 1.25)));
    vec3 q = p - vec3(j * w, 0., 0.);
    q.y -= clamp(q.y, -e, e);
    d = smin(d, length(q * vec3(1., 1., .75)) - .054, .045);
  }
  d = smin(d, length(p.yz) - .030 + .02 * ramp(1.0, 1.25, abs(p.x)), .10);
  d = max(d, abs(p.x) - 1.32);
  return loose(d * .85, mist(p, .9, .6, 90., 13.));
}
float own(vec3 p, vec4 a) { // A profile made by the user: a drop with its own arrangement of arms
  p.xz *= rot(uT * .16 + a.x * 6.);
  float d = length(p * vec3(1., .94 + .05 * sin(uT * .9), 1.)) - .46 - .045 * ripple(p * 3. + a.x * 5.);
  d = smin(d, splash(p, .44, .75, 50., a.x * 7. + 1., .5, normalize(vec3(sin(a.x * 9.), .8, .5))), .06);
  return loose(d, mist(p, .7, .7, 110., a.x * 3.));
}

// A wave as tall as the letters it takes away and lays down. a.x is how fast it travels.
float tide(vec3 p, vec4 a) {
  float v = a.x, fast = min(abs(v), 1.);
  // Its ends hang back, and so does everything behind the crest.
  p.x += v * .34 * p.y * p.y;
  float back = max(0., -p.x * sign(v)) * fast;
  vec3 q = p;
  q.x *= 1. - .52 * back / (back + .30);
  q.z *= 1. + .4 * back;
  q *= vec3(2.10, .86, 1.70);
  float d = urchin(q, .43 + .015 * ripple(p * 5.), .20 + .22 * fast, 170., normalize(vec3(-v * 1.6, .25, .8))) / 2.1;
  // Drops of ink it has not taken in yet.
  float far = 9.;
  for (int i = 0; i < 5; i++) {
    float f = float(i), t = fract(uT * (.55 + .11 * f) + f * .37);
    vec3 c = vec3(-sign(v) * (.30 + .80 * t), (hash(f + 3.) - .5) * 1.05, .15 * sin(f * 4.));
    far = min(far, length(p - c) - .050 * (1. - t) * fast * (.6 + .4 * hash(f)));
  }
  return smin(d, far, .07);
}

// A thought: three drops chase each other along an eight, join where the ways cross and part again.
float thought(vec3 p, vec4 a) {
  float d = 9.;
  for (int i = 0; i < 3; i++) {
    float t = uT * 1.75 + float(i) * 2.0943951;
    vec3 c = vec3(.66 * sin(t), .30 * sin(2. * t), .22 * cos(t));
    vec2 go = normalize(vec2(.66 * cos(t), .60 * cos(2. * t)) + 1e-4);
    float fast = length(vec2(.66 * cos(t), .60 * cos(2. * t)));
    vec3 q = p - c;
    // Drawn out along the way while it runs, round where it turns.
    float along = dot(q.xy, go), across = dot(q.xy, vec2(-go.y, go.x));
    float k = 1. + .42 * fast;
    float r = .215 + .022 * sin(t * 1.3 + float(i));
    d = smin(d, (length(vec3(along / k, across * sqrt(k), q.z * sqrt(k))) - r) * .72, .17);
  }
  return d - .005 * ripple(p * 5.);
}

float shape(int id, vec3 p, vec4 a, vec4 b) {
  p.xz *= rot(uTilt.x);
  p.yz *= rot(uTilt.y);
  switch (id) {
    case 0: return core(p, a);
    case 1: return driver(p, a);
    case 2: return comb(p, a);
    case 3: return neurons(p, a);
    case 4: return keys(p, a, b);
    case 5: return link(p, a);
    case 6: return reel(p, a);
    case 7: return knob(p, a);
    case 8: return star(p, a);
    case 9: return slabs(p, a);
    case 10: return moon(p, a);
    case 11: return focus(p, a);
    case 12: return wave(p, a);
    case 14: return tide(p, a);
    case 15: return thought(p, a);
    default: return own(p, a);
  }
}

// Needles a magnet raises on skin that is calm by itself.
float crests(vec3 p) {
  if (gNear < .015) return 0.;
  vec2 s = vec2(1., 1.7320508) * .104;
  vec2 g0 = p.xy - s * floor(p.xy / s + .5), g1 = p.xy - s * (floor(p.xy / s) + .5);
  vec2 g = dot(g0, g0) < dot(g1, g1) ? g0 : g1, c = p.xy - g;
  vec2 m = c - uMouse.xy;
  float own = hash(c.x * 7.1 + c.y * 13.7), up = 0.;
  float h = uLife * uMouse.z * (.13 + .06 * uMouse.w) * exp(-dot(m, m) * 11.) * (.65 + .6 * own);
  return h * pow(max(0., 1. - length(g) / .052), 2.4);
}

float solid(vec3 p) {
  float slow = 1.;
  // Skin that was taken follows the hand and springs back when it is let go.
  float pull = length(uGrab.zw);
  if (pull > .002) {
    vec2 g = p.xy - uGrab.xy - uGrab.zw * .8;
    p.xy -= uGrab.zw * exp(-dot(g, g) * 2.1);
    slow /= 1. + pull * 1.1;
  }
  gNear = 0.;
  if (uMouse.z > .01) {
    vec2 m = p.xy - uMouse.xy;
    float at = exp(-dot(m, m) * 5.);
    gNear = uMouse.z * at * (1. + .5 * uMouse.w);
    // The matter swells towards the magnet and is swept along by it. The space is bent, not the
    // skin: thin needles stay sharp.
    p.xy -= m * (.13 + .10 * uMouse.w) * uMouse.z * at + uFlow * .10 * exp(-dot(m, m) * 1.8);
    slow /= 1. + .25 * length(uFlow);
  }
  float swell = 0.;
  for (int i = 0; i < 4; i++) {
    if (uRings[i].w < .001) continue;
    float hd = length(p.xy - uRings[i].xy) - uRings[i].z * 2.3;
    float e = uRings[i].w * exp(-hd * hd * 26.) * exp(-uRings[i].z * 2.4);
    swell += .040 * e;
    gNear += .8 * e;
  }
  // Dismay draws the whole body together.
  float shut = 1. + .16 * uMood.y;
  p *= shut;
  int form = int(uForm.y);
  float d = shape(form, p, uA[1], uB[1]);
  if (uForm.z < 1.) {
    // The change sweeps through the body: every part passes through a shared drop on its way.
    float from = shape(int(uForm.x), p, uA[0], uB[0]);
    float lag = .16 * sin(p.x * 2.1 + p.y * 1.3) + .10 * sin(p.y * 4.3 - p.x * 1.9);
    float t = ramp(0., 1., clamp(uForm.z * 1.5 - .25 + lag * uForm.w, 0., 1.));
    float heat = 4. * t * (1. - t);
    float drop = length(p * vec3(1. - .12 * heat, 1., 1.) - vec3(0., .02, 0.)) - .50 - .10 * ripple(p * 2.2 + uForm.z * 2.) * uForm.w;
    d = mix(mix(from, d, t), drop, .60 * heat) - .02 * heat;
    slow *= .72;
  } else if (gNear > .015 && form != 0 && form != 1 && form != 3 && form != 4 && form != 6 && form != 7 && form != 8 && form != 11 && form < 14 && d < .3) {
    d -= crests(p);
    slow *= .72;
  }
  for (int i = 0; i < uDropCount; i++) {
    float r = uDrops[i].w;
    d = smin(d, length(p - uDrops[i].xyz) - r, .02 + min(r * 1.7, .12));
  }
  return (d - swell) * slow / shut;
}
// The same with a cheap answer far away from the body.
float map(vec3 p) {
  float far = length(p * vec3(.86, 1., 1.)) - 1.80;
  return far > .30 ? far : solid(p);
}

// The skin is never still: slow currents bend what it reflects.
vec3 current(vec3 n, vec3 p, float k) {
  vec3 q = p * 2.6 + vec3(0., uT * .06, 0.);
  q += .9 * sin(q.yzx * 1.3 + uT * .10);
  return normalize(n + k * vec3(sin(q.y * 1.7 + cos(q.z * 2.1)), cos(q.x * 1.9 + sin(q.z)), sin(q.x * 1.4 - q.y)));
}

vec3 normalAt(vec3 p, float e) {
  vec3 n = vec3(0.);
  for (int i = min(int(uRes.x), 0); i < 4; i++) {
    vec3 k = .5773 * (2. * vec3((((i + 3) >> 1) & 1), ((i >> 1) & 1), (i & 1)) - 1.);
    n += k * map(p + k * e);
  }
  return normalize(n);
}

// ---- light ------------------------------------------------------------------------------------
float box(vec3 r, vec3 c, vec3 u, vec3 v, vec2 h, float s) {
  float k = dot(r, c);
  vec2 q = abs(vec2(dot(r, u), dot(r, v)) / max(k, 1e-3));
  vec2 e = ramp(h + s, h - s, q);
  return e.x * e.y * step(0., k);
}
vec3 studio(vec3 r, float s) {
  r.xz *= rot(uMood.w);
  vec3 light = mix(vec3(.020, .028, .034), vec3(.250, .272, .290), pow(ramp(-.10, 1., r.y), 2.6));
  light = mix(light, vec3(.120, .130, .142), .75 * ramp(-.25, -.95, r.y));
  vec3 dark = mix(vec3(.0006, .0010, .0012), vec3(.0040, .0050, .0055), ramp(-.35, .9, r.y));
  vec3 c = mix(light * 1.0, dark * 9., uDark);
  // broad bounce from the walls: it is what draws the volume between the hard lights
  c += mix(vec3(.045), vec3(.115, .122, .134), uDark) * pow(max(dot(r, vec3(-.55, .38, .74)), 0.), 3.);
  c += mix(vec3(.035), vec3(.070, .078, .092), uDark) * pow(max(dot(r, vec3(.90, -.10, .42)), 0.), 4.);
  // a horizon keeps lower halves readable
  c += mix(vec3(.07), vec3(.030, .032, .036), uDark) * exp(-49. * (r.y + .06) * (r.y + .06));
  c += vec3(1.) * 4.6 * box(r, vec3(-.532, .726, .436), vec3(.633, 0., .774), vec3(.357, .674, -.647), vec2(.66, mix(.11, .20, uDark)), .025 + s);
  c += vec3(.831, .930, 1.) * 3.0 * box(r, vec3(.951, .12, .3), vec3(-.301, 0., .954), vec3(0., 1., 0.), vec2(.10, 1.2), .02 + s);
  c += vec3(1., .930, .847) * 2.0 * box(r, vec3(-.993, -.052, -.104), vec3(-.104, 0., .994), vec3(0., 1., 0.), vec2(.20, .9), .05 + s);
  c += vec3(.791, .888, 1.) * .85 * box(r, vec3(.197, -.936, .295), vec3(1., 0., 0.), vec3(0., .3, .954), vec2(.8, .22), .10 + s);
  c += vec3(1.) * 1.9 * box(r, vec3(.42, .80, -.43), vec3(.715, 0., .699), vec3(-.559, .6, .572), vec2(.9, .10), .03 + s);
  return c;
}
// Interference in the thinnest skin. Three wavelengths, so close that it never becomes a rainbow.
vec3 film(float x) { return .62 + .38 * cos(2. * PI * (x * vec3(1., 1.10, 1.22) + vec3(0., .08, .20))); }

// Where a ray meets the body, or where it passes it most closely, and how closely in pixels.
struct Hit { float t; float near; };
Hit march(vec3 ro, vec3 rd, float t, float tmax, int steps, float px) {
  Hit h = Hit(-1., 1e3);
  for (int i = 0; i < steps; i++) {
    float d = map(ro + rd * t), near = d / (px * t);
    if (near < h.near) h = Hit(t, near);
    if (near < .30 || t > tmax) break;
    t += clamp(d * .92, .0008, .5);
  }
  return h;
}

vec3 aces(vec3 x) { return clamp((x * (2.51 * x + .03)) / (x * (2.43 * x + .59) + .14), 0., 1.); }

const float TILE = 8.;
vec4 pack(float t) { // 0..16 in three bytes
  vec3 e = fract(t / 16. * vec3(1., 255., 65025.));
  e.xy -= e.yz / 255.;
  return vec4(e, 1.);
}
float unpack(vec4 e) { return dot(e.xyz, vec3(1., 1. / 255., 1. / 65025.)) * 16.; }

// Bright spots are kept small while pictures are averaged, or they would sparkle.
vec4 keep(vec3 c, float alpha) { return vec4(c / (1. + max(c.r, max(c.g, c.b))) * alpha, alpha); }

void main() {
  float half_ = uStage.z;
  vec2 at = uPass == 0 ? floor(gl_FragCoord.xy) * TILE + TILE * .5 : gl_FragCoord.xy + uJit;
  vec2 q = (at - uStage.xy) / half_;
  float zoom = 6.2;
  vec3 ro = vec3(0., .10, zoom);
  vec3 rd = normalize(vec3(q, -zoom));
  float pitch = .055;
  ro.yz *= rot(-pitch);
  rd.yz *= rot(-pitch);
  float px = 1. / (half_ * zoom);

  // Everything lives inside this ball in front of the camera.
  float bx = dot(ro, rd), cc = dot(ro, ro) - 2.2 * 2.2, disc_ = bx * bx - cc;
  bool ground = uStage.w > .01;
  float tFloor = rd.y < -1e-4 ? (FLOOR_Y - ro.y) / rd.y : 1e5;
  float t0 = max(0., -bx - sqrt(max(disc_, 0.))), t1 = -bx + sqrt(max(disc_, 0.));
  if (ground) t1 = min(t1, tFloor + (uPass == 0 ? .3 : 0.));

  if (uPass == 0) {
    // A cone as wide as the tile walks until it touches something.
    float wide = px * (TILE * .7072 + 2.), t = t0;
    if (disc_ > -.6) {
      for (int i = 0; i < 56; i++) {
        float d = map(ro + rd * t);
        if (d < wide * t || t > t1) break;
        t += max(d * .9 - wide * t * .5, .004);
      }
    } else t = 15.9;
    frag = pack(t > t1 ? 15.9 : clamp(t - .01, 0., 15.));
    return;
  }

  t0 = unpack(texelFetch(uTiles, ivec2(gl_FragCoord.xy / TILE), 0));
  Hit h = Hit(-1., 1e3);
  if (t0 < 15.5) h = march(ro, rd, t0, t1, int(uCost.x), px);

  vec3 c = vec3(0.);
  float alpha = 0., cover = h.t > 0. ? ramp(1.05, .25, h.near) : 0.;
  if (cover > 0.) {
    vec3 p = ro + rd * h.t;
    float foot = px * h.t;
    vec3 n = normalAt(p, max(.0010, foot * .9));
    // How much the skin bends within a few pixels. A bent mirror spreads what it reflects; without
    // this, thin needles sparkle with single white pixels.
    float bend = length(normalAt(p, max(.0035, foot * 2.8)) - n);
    n = normalize(mix(current(n, p, .085), n, clamp(bend * 2., 0., .7)));
    // A thread one pixel wide may report a normal that looks away.
    float away = dot(n, rd);
    if (away > -.05) n = normalize(n - rd * (away + .05));
    float nv = clamp(dot(n, -rd), 0., 1.);
    float occ = 0., w = 1.;
    for (int i = 1; i <= 3; i++) { float s = .045 * float(i * i); occ += w * max(0., s - map(p + n * s)) / s; w *= .72; }
    float ao = clamp(1. - .52 * occ, .10, 1.);
    vec3 r = reflect(rd, n);
    float small = ramp(170., 50., uStage.z);
    float edge = pow(1. - nv, mix(3., 2., small)) * (1. - .7 * ramp(.2, .8, bend)), F = .045 + .955 * pow(1. - nv, 5.);
    vec3 e = studio(r, .012 + .34 * bend);
    if (ground && r.y < 0.) { // the floor, seen in the body
      float tf = (FLOOR_Y - p.y) / r.y;
      e = mix(e, mix(vec3(.42, .45, .48) * ramp(0., 1.2, tf), vec3(.012, .013, .015), uDark), exp(-tf * .55) * .7);
    }
    // Bodies see each other, but only where the skin is calm enough to hold a picture.
    float calm = ramp(.14, .03, bend) * uCost.y;
    if (calm > .02) {
      gCalm = true;
      Hit g = march(p + n * .03, r, .02, 1.7, 36, .006);
      if (g.near < 1.) {
        // A soft picture of the neighbour: its needles are far smaller than what the skin resolves.
        vec3 m = normalAt(p + n * .03 + r * g.t, .035);
        float k = .10 + .90 * pow(1. - clamp(dot(m, -r), 0., 1.), 4.);
        e = mix(e, k * studio(reflect(r, m), .28), min(calm, 1.) * ramp(1., .3, g.near) * ramp(.02, .25, g.t));
      }
      gCalm = false;
    }
    vec3 tint = film(1.15 * (1. - nv) + edge * .9 + p.y * .16 + p.x * .10 + .0159155 * uT);
    c = e * (F + mix(.17, .20, uDark)) * mix(vec3(1.), tint * 1.7, .16 + .50 * edge * (1. - ramp(.15, .6, bend))) * mix(.28, 1., ao);
    c += vec3(.0060, .0068, .0078) * ao;
    // Against fog the body needs a lit edge, or black on black letters it has no volume.
    c += mix(vec3(.80, .88, .95) * .13, vec3(.62, .72, .82) * .050, uDark) * edge * ao * (1. + 2. * small);
    alpha = 1.;
  }
  vec4 body = keep(c, cover * alpha), under = vec4(0.);
  if (cover < 1. && ground && tFloor < 60.) {
    vec3 p = ro + rd * tFloor;
    float r = length(p.xz * vec2(.62, 1.));
    float fade = ramp(2.3, .2, r) * uStage.w;
    if (fade > .004) {
      gCalm = gSoft = true;
      float occ = 0., w = .42;
      for (int i = 0; i < 6; i++) { float s = .05 + .15 * float(i); occ += w * ramp(0., 1., 1. - solid(p + vec3(0., s, 0.)) / (s * 1.5 + .05)); w *= .80; }
      gCalm = gSoft = false;
      float shade = clamp(occ * .62, 0., .90) * fade * ramp(2.2, 1.2, r);
      vec3 r3 = reflect(rd, vec3(0., 1., 0.));
      vec3 e = vec3(0.);
      float mirror = 0.;
      if (uDark > .02 && uCost.y > .5) {
        Hit g = march(p, r3, .02, 2.4, 22, .008);
        if (g.near < 1.) {
          vec3 m = p + r3 * g.t, n = normalAt(m, .005);
          e = studio(reflect(r3, n), .10) * (.20 + .8 * pow(1. - clamp(dot(n, -r3), 0., 1.), 5.));
          mirror = exp(-g.t * 1.25) * fade * .46 * uDark;
        }
      }
      float a = max(shade * mix(.55, .85, uDark), mirror);
      under = keep(e * mirror / max(a, 1e-3), a);
    }
  }
  // Colour multiplied by coverage: this is what can be averaged.
  frag = body + under * (1. - body.a);
}
