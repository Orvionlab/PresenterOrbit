#version 450
// Copyright (c) 2026 Daan Suijkerbuijk / Audiopeek
// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted for Presenter Orbit's native WGPU renderer on 2026-12-04. See PEEK-NOTICES.txt.

layout(location = 0) out vec4 outColor;
layout(std140, set = 0, binding = 0) uniform Scene {
    vec4 background;
    vec4 color0;
    vec4 color1;
    vec4 color2;
    vec4 color3;
    vec2 resolution;
    float phase;
    float frame;
    float scale;
    float detail;
    float warp;
    float motion;
    float cycles;
    float intensity;
    float softness;
    float shape;
    float textureAmount;
    float angle;
    float seed;
    float finishAmount;
    float finishSize;
    float grain;
    float vignette;
    float contrast;
    float saturation;
    float brightness;
    float space;
    float spaceSize;
    ivec4 modes;
    vec4 optics;
    vec4 points;
    vec4 studio;
    vec4 dial;
    vec4 timer;
    vec4 layers[24];
    vec4 bands[2];
} params;

#define uBg params.background.rgb
#define uC0 params.color0.rgb
#define uC1 params.color1.rgb
#define uC2 params.color2.rgb
#define uC3 params.color3.rgb
#define uRes params.resolution
#define uPhase params.phase
#define uFrame params.frame
#define uScale params.scale
#define uDetail params.detail
#define uWarp params.warp
#define uMotion params.motion
#define uCycles params.cycles
#define uIntensity params.intensity
#define uSoftness params.softness
#define uP1 params.shape
#define uP2 params.textureAmount
#define uAngle params.angle
#define uSeed params.seed
#define uFinishAmt params.finishAmount
#define uFinishSize params.finishSize
#define uGrain params.grain
#define uVignette params.vignette
#define uContrast params.contrast
#define uSaturation params.saturation
#define uBrightness params.brightness
#define uSpace params.space
#define uSpaceSize params.spaceSize
#define uLook params.modes.x
#define uFinish params.modes.y
#define uRaw params.modes.z

float segmentDistance(vec2 p,vec2 a,vec2 b){
  vec2 ab=b-a;
  return length(p-a-ab*clamp(dot(p-a,ab)/dot(ab,ab),0.,1.));
}
float digitDistance(vec2 p,int digit){
  int bits= digit==0?63:digit==1?6:digit==2?91:digit==3?79:digit==4?102:digit==5?109:digit==6?125:digit==7?7:digit==8?127:111;
  float d=10.;
  if((bits&1)!=0)d=min(d,segmentDistance(p,vec2(-.21,.5),vec2(.21,.5)));
  if((bits&2)!=0)d=min(d,segmentDistance(p,vec2(.25,.45),vec2(.25,.05)));
  if((bits&4)!=0)d=min(d,segmentDistance(p,vec2(.25,-.45),vec2(.25,-.05)));
  if((bits&8)!=0)d=min(d,segmentDistance(p,vec2(-.21,-.5),vec2(.21,-.5)));
  if((bits&16)!=0)d=min(d,segmentDistance(p,vec2(-.25,-.45),vec2(-.25,-.05)));
  if((bits&32)!=0)d=min(d,segmentDistance(p,vec2(-.25,.45),vec2(-.25,.05)));
  if((bits&64)!=0)d=min(d,segmentDistance(p,vec2(-.21,0.),vec2(.21,0.)));
  return d;
}
vec3 timerOverlay(vec3 col,vec2 p){
  col*=1.-params.timer.z*.22*(1.-clamp(params.timer.x,0.,1.));
  col*=1.-params.studio.x*(1.-smoothstep(.07,.55,length(p*vec2(.48,1.))));
  if(params.dial.x<=0. || (params.timer.x>=1. && params.timer.y>.5))return col;
  float f=clamp(1.-params.timer.x,0.,1.);
  int sec=int(clamp(params.timer.w>.5?floor(params.timer.x*params.dial.x+.001):ceil((1.-params.timer.x)*params.dial.x-.001),0.,359999.));
  int style=int(params.dial.y);
  float unit=min(.042+.121*params.dial.z,uRes.x/uRes.y*.185);
  vec2 q=(p+vec2(0.,params.dial.w-.5))/unit;
  float aa=1.2/(unit*uRes.y);
  float d=10.;
  float arc=fract(atan(q.x,q.y)/6.2831853+1.);
  if(style==2 || style==5){
    float ring=abs(length(q)-2.15);
    col=mix(col,vec3(.55),.32*(1.-smoothstep(.03,.03+aa,ring)));
    if(arc<f)d=ring;
  }
  if(style==5){
    float a=6.2831853*float(sec)/60.;
    float b=a/60.;
    d=min(d,segmentDistance(q,vec2(0.),1.85*vec2(sin(a),cos(a))));
    d=min(d,segmentDistance(q,vec2(0.),1.26*vec2(sin(b),cos(b))));
  } else {
    if(style==3 && q.x>=-1.6 && q.x<3.2*f-1.6)d=abs(q.y+.86);
    if(style==4){
      vec2 edge=p*vec2(uRes.y/uRes.x,1.);
      if(fract(atan(edge.x,edge.y)/6.2831853+1.)<f)d=abs(max(abs(edge.x),abs(edge.y))-.485)/unit;
    }
    if(style==6){
      float top=-1.85+1.05*f;
      if(abs(q.x)<.19 && q.y>=-1.85 && q.y<top)col=mix(col,uC3,.75);
      col+=uC3*exp(-length(vec2(q.x*1.6,q.y-top-.16))*8.);
    }
    if(sec>=3600){
      q*=1.45;
      d=min(d,digitDistance(q+vec2(2.06,0.),sec/36000));
      d=min(d,digitDistance(q+vec2(1.34,0.),sec/3600%10));
      d=min(d,length(vec2(abs(q.x)-.85,abs(q.y)-.2)));
      d=min(d,digitDistance(q+vec2(.36,0.),sec/600%6));
      d=min(d,digitDistance(q-vec2(.36,0.),sec/60%10));
      d=min(d,digitDistance(q-vec2(1.34,0.),sec/10%6));
      d=min(d,digitDistance(q-vec2(2.06,0.),sec%10));
    }else{
      d=min(d,length(vec2(q.x,abs(q.y)-.2)));
      d=min(d,digitDistance(q+vec2(1.21,0.),sec/600));
      d=min(d,digitDistance(q+vec2(.49,0.),sec/60%10));
      d=min(d,digitDistance(q-vec2(.49,0.),sec/10%6));
      d=min(d,digitDistance(q-vec2(1.21,0.),sec%10));
    }
  }
  col*=.36+.64*smoothstep(.04,.14+aa,d);
  return mix(col,vec3(1.),1.-smoothstep(.038,.038+aa,d));
}

float postHash(vec2 p){ vec3 p3 = fract(vec3(p.xyx) * 0.1031); p3 += dot(p3, p3.yzx + 33.33); return fract((p3.x + p3.y) * p3.z); }
vec3 postProcess(vec3 col, vec2 frag, vec2 p){
  // Space: let the image fall away to the background around a soft centre.
  if (uSpace > 0.0){
    float dd = length(p * vec2(0.62, 1.0));
    float m = smoothstep(mix(0.05, 0.45, uSpaceSize), mix(0.45, 1.0, uSpaceSize), dd);
    col = mix(col, uBg, uSpace * m);
  }
  col *= uBrightness;
  float l = dot(col, vec3(0.2126, 0.7152, 0.0722));
  col = mix(vec3(l), col, uSaturation);
  col = (col - 0.5) * uContrast + 0.5;
  float vig = (1.0 - smoothstep(0.25, 1.25, length(p * vec2(0.85, 1.0))));
  col *= mix(1.0, vig, uVignette);
  float g = postHash(frag + mod(uFrame, 997.0) * 17.31) - 0.5;
  col += g * uGrain * 0.18;
  col += (postHash(frag * 1.37 + 9.1 + uFrame) - 0.5) / 255.0;   // de-banding dither
  return timerOverlay(clamp(col, 0.0, 1.0),p);
}

#if LENS_COMPOSITE
layout(set = 0, binding = 1) uniform texture2D sceneTexture;
layout(set = 0, binding = 2) uniform texture2D reducedTexture;
layout(set = 0, binding = 3) uniform sampler lensSampler;

vec3 reduced(vec2 uv) { return texture(sampler2D(reducedTexture, lensSampler), uv).rgb; }
// Golden-angle disc with a soft falloff; few taps in a cross leave ghost copies of bright shapes.
vec3 blurred(vec2 uv, vec2 radius) {
  vec3 sum = vec3(0.0);
  float total = 0.0;
  for (int i = 0; i < 40; i++) {
    float r = sqrt((float(i) + 0.5) / 40.0);
    float a = float(i) * 2.39996;
    float w = exp(-2.2 * r * r);
    sum += w * reduced(uv + radius * r * vec2(cos(a), sin(a)));
    total += w;
  }
  return sum / total;
}
vec3 lensTint(vec3 color) {
  float luma = dot(color, vec3(0.2126, 0.7152, 0.0722));
  return max(mix(vec3(luma), color, 1.7), 0.0);
}
void main() {
  vec2 frag = vec2(gl_FragCoord.x, uRes.y - gl_FragCoord.y);
  vec2 uv = gl_FragCoord.xy / uRes;
  vec3 color = texture(sampler2D(sceneTexture, lensSampler), uv).rgb;
  vec2 stepSize = vec2(uRes.y / uRes.x, 1.0);
  if (params.optics.x > 0.0) {
    vec3 soft = blurred(uv, stepSize * params.optics.x * 0.08);
    color = mix(color, soft, min(params.optics.x * 5.0, 1.0));
  }
  if (params.optics.y > 0.0) {
    vec3 halo = blurred(uv, stepSize * (0.01 + params.optics.z * 0.11));
    color += lensTint(halo) * params.optics.y * 1.4;
  }
  if (params.optics.w > 0.0) {
    vec3 streak = vec3(0.0);
    float total = 0.0;
    for (int i = -12; i <= 12; i++) {
      float w = exp(-float(i * i) * 0.022);
      streak += w * reduced(uv + vec2(stepSize.x * 0.013 * float(i), 0.0));
      total += w;
    }
    streak /= total;
    color += lensTint(max(streak - 0.3, 0.0)) * params.optics.w * 2.5;
  }
  vec3 shoulder = 0.75 + 0.25 * (1.0 - exp(-max(color - 0.75, 0.0) / 0.25));
  color = mix(color, shoulder, step(0.75, color));
  outColor = vec4(postProcess(color, frag, (frag - 0.5 * uRes) / uRes.y), 1.0);
}
#else
layout(set=0,binding=1) uniform texture2DArray mediaTexture;
layout(set=0,binding=2) uniform sampler mediaSampler;
#define TAU 6.28318530718

// ---------------------------------------------------------------------------
// 3D simplex noise (Ashima Arts / Stefan Gustavson, MIT licence)
vec3 mod289(vec3 x){ return x - floor(x * (1.0/289.0)) * 289.0; }
vec4 mod289(vec4 x){ return x - floor(x * (1.0/289.0)) * 289.0; }
vec4 permute(vec4 x){ return mod289(((x*34.0)+10.0)*x); }
vec4 taylorInvSqrt(vec4 r){ return 1.79284291400159 - 0.85373472095314 * r; }
float snoise(vec3 v){
  const vec2 C = vec2(1.0/6.0, 1.0/3.0);
  const vec4 D = vec4(0.0, 0.5, 1.0, 2.0);
  vec3 i  = floor(v + dot(v, C.yyy));
  vec3 x0 = v - i + dot(i, C.xxx);
  vec3 g  = step(x0.yzx, x0.xyz);
  vec3 l  = 1.0 - g;
  vec3 i1 = min(g.xyz, l.zxy);
  vec3 i2 = max(g.xyz, l.zxy);
  vec3 x1 = x0 - i1 + C.xxx;
  vec3 x2 = x0 - i2 + C.yyy;
  vec3 x3 = x0 - D.yyy;
  i = mod289(i);
  vec4 p = permute(permute(permute(
            i.z + vec4(0.0, i1.z, i2.z, 1.0))
          + i.y + vec4(0.0, i1.y, i2.y, 1.0))
          + i.x + vec4(0.0, i1.x, i2.x, 1.0));
  float n_ = 0.142857142857;
  vec3 ns = n_ * D.wyz - D.xzx;
  vec4 j  = p - 49.0 * floor(p * ns.z * ns.z);
  vec4 x_ = floor(j * ns.z);
  vec4 y_ = floor(j - 7.0 * x_);
  vec4 x  = x_ * ns.x + ns.yyyy;
  vec4 y  = y_ * ns.x + ns.yyyy;
  vec4 h  = 1.0 - abs(x) - abs(y);
  vec4 b0 = vec4(x.xy, y.xy);
  vec4 b1 = vec4(x.zw, y.zw);
  vec4 s0 = floor(b0)*2.0 + 1.0;
  vec4 s1 = floor(b1)*2.0 + 1.0;
  vec4 sh = -step(h, vec4(0.0));
  vec4 a0 = b0.xzyw + s0.xzyw*sh.xxyy;
  vec4 a1 = b1.xzyw + s1.xzyw*sh.zzww;
  vec3 p0 = vec3(a0.xy, h.x);
  vec3 p1 = vec3(a0.zw, h.y);
  vec3 p2 = vec3(a1.xy, h.z);
  vec3 p3 = vec3(a1.zw, h.w);
  vec4 norm = taylorInvSqrt(vec4(dot(p0,p0), dot(p1,p1), dot(p2,p2), dot(p3,p3)));
  p0 *= norm.x; p1 *= norm.y; p2 *= norm.z; p3 *= norm.w;
  vec4 m = max(0.5 - vec4(dot(x0,x0), dot(x1,x1), dot(x2,x2), dot(x3,x3)), 0.0);
  m = m * m;
  return 105.0 * dot(m*m, vec4(dot(p0,x0), dot(p1,x1), dot(p2,x2), dot(p3,x3)));
}
// ---------------------------------------------------------------------------

float hash12(vec2 p){ vec3 p3 = fract(vec3(p.xyx) * 0.1031); p3 += dot(p3, p3.yzx + 33.33); return fract((p3.x + p3.y) * p3.z); }
vec2  hash22(vec2 p){ vec3 p3 = fract(vec3(p.xyx) * vec3(0.1031, 0.1030, 0.0973)); p3 += dot(p3, p3.yzx + 33.33); return fract((p3.xx + p3.yz) * p3.zy); }

float loopAngle(){ return TAU * uPhase * uCycles; }

// Loopable noise: the sample point travels around a circle of radius rad in a
// plane spanned by an (octave-specific) 2D direction and the noise z axis.
float lnoise(vec2 p, float k, float rad){
  float a = loopAngle() + k * 2.399;
  vec2 dir = vec2(cos(k * 1.7 + uSeed), sin(k * 1.7 + uSeed));
  return snoise(vec3(p + dir * cos(a) * rad, sin(a) * rad + uSeed * 3.17 + k * 11.3));
}

float fbm(vec2 p, float rad){
  float s = 0.0, amp = 0.5, n = 0.0;
  mat2 m = mat2(1.6, 1.2, -1.2, 1.6);
  for (int i = 0; i < 7; i++){
    float w = clamp(uDetail - float(i), 0.0, 1.0);
    if (w <= 0.0) break;
    s += amp * w * lnoise(p, float(i), rad * (1.0 + 0.35 * float(i)));
    n += amp * w;
    p = m * p; amp *= 0.5;
  }
  return s / max(n, 1e-3);   // roughly -1..1
}

float octaves(vec2 p,float z,int count){
  float s=0.,amp=.5,n=0.;
  for(int i=0;i<count;i++){
    s+=amp*snoise(vec3(p,z+float(i)*7.3)); n+=amp;
    p=mat2(1.6,1.2,-1.2,1.6)*p; amp*=.5;
  }
  return s/n;
}
// Steady one-way drift: two copies half a loop out of step crossfade, so the loop closes without reversing.
float drift(vec2 p,vec2 travel,float turns,float z,int count){
  float t=fract(turns);
  float a=octaves(p-travel*t,z+t*.7,count);
  float b=octaves(p-travel*(t-1.),z+(t-1.)*.7,count);
  return (a*(1.-t)+b*t)/sqrt((1.-t)*(1.-t)+t*t);
}

vec3 ramp(float x){
  x = clamp(x, 0.0, 1.0) * 3.0;
  if (x < 1.0) return mix(uC0, uC1, smoothstep(0.0, 1.0, x));
  if (x < 2.0) return mix(uC1, uC2, smoothstep(0.0, 1.0, x - 1.0));
  return mix(uC2, uC3, smoothstep(0.0, 1.0, x - 2.0));
}

float R(){ return uMotion * 0.6; }

// ---------------------------------------------------------------- looks ----

// 4 Lines: many fine glowing lines riding a shared noise wave.
vec3 lookLines(vec2 p){
  vec3 col = uBg;
  float count = floor(mix(6.0, 48.0, uP1));
  float spread = mix(0.1, 0.9, uP2);
  for (int i = 0; i < 48; i++){
    float fi = float(i);
    if (fi >= count) break;
    float t = fi / max(count - 1.0, 1.0);
    float y = (t - 0.5) * spread + uWarp * 0.35 * fbm(vec2(p.x * 0.9 + t * 0.6, t * 0.8), R());
    float dd = abs(p.y - y);
    float w = mix(0.0015, 0.012, uSoftness);
    float line = w / (dd + w) * exp(-dd * 30.0);
    col += ramp(t) * line * uIntensity * 0.9;
  }
  return col;
}

// 6 Smoke: layered drifting haze lit from above.
vec3 lookSmoke(vec2 p){
  float turns = uPhase * uCycles;
  vec2 travel = vec2(1.1, 0.25) * uMotion;
  int count = int(ceil(uDetail));
  float f1 = drift(p * 0.9, travel * 0.5, turns, uSeed, count);
  float f2 = drift(p * 1.8 + uWarp * 1.5 * vec2(f1, -f1), travel, turns, uSeed + 11.3, count);
  float dens = smoothstep(-0.4 + uSoftness * 0.3, 0.6, f2 + 0.3 * f1);
  float light = mix(1.0, smoothstep(-0.9, 0.7, p.y), uP2);
  vec3 col = mix(uBg, ramp(0.5 + 0.5 * f2), dens * uIntensity * light);
  col += ramp(1.0) * pow(max(f2, 0.0), 3.0) * uP1 * light;
  return col;
}

// ---------------------------------------------------- looks, second set ----
// Calm, single-subject looks: one soft form in a lot of dark space.

float sdBox(vec2 p, vec2 b){ vec2 d = abs(p) - b; return length(max(d, 0.0)) + min(max(d.x, d.y), 0.0); }

// 8 Cross: a soft cross of light with a breathing glow and a little haze.
vec3 lookCross(vec2 p){
  float r = R();
  float s = mix(0.6, 1.4, uP1);
  vec2 q = p / s + uWarp * 0.03 * vec2(fbm(p * 2.0, r), fbm(p * 2.0 + 4.0, r));
  float w = mix(0.018, 0.045, uSoftness);
  float d = min(sdBox(q - vec2(0.0, -0.05), vec2(w, 0.36)),
                sdBox(q - vec2(0.0, 0.14), vec2(0.17, w)));
  float breathe = 1.0 + 0.1 * uMotion * sin(loopAngle());
  float core = (1.0 - smoothstep(-0.01, mix(0.004, 0.03, uSoftness), d));
  float glow = exp(-max(d, 0.0) * mix(30.0, 5.0, uP2)) * breathe;
  float haze = 0.5 + 0.5 * fbm(p * 1.3, r);
  vec3 col = uBg + ramp(0.25) * haze * 0.18 * uIntensity * exp(-length(p) * 2.0);
  col += ramp(0.65) * glow * uIntensity * 0.9;
  col += ramp(0.95) * core * uIntensity * 0.85;
  return col;
}

// 14 Chrome: a slow, glossy metal surface reflecting a soft studio light.

float progressValue(){ return clamp(params.timer.x,0.,1.); }
float reveal(){ return params.timer.z * progressValue(); }
vec2 stagePoint(vec2 uv){ return (uv-0.5)*vec2(uRes.x/uRes.y,-1.); }
float spot(vec2 v,float radius){return exp(-dot(v,v)/max(0.000001,radius*radius));}
float pixel(){ return 1.2/(uRes.y*max(uScale,.05)); }
float below(float edge,float v){ float w=pixel(); return 1.-smoothstep(edge-w,edge+w,v); }
float lineMask(float d,float w){return below(w,abs(d));}
mat2 turn(float a){ float c=cos(a),s=sin(a); return mat2(c,s,-s,c); }
float starLight(vec2 v,float size){
  v/=size;
  return spot(v,.09)+spot(v*vec2(1.,12.),.6)+spot(v*vec2(14.,1.),1.)+.35*spot(v,.85);
}
// Three depths of sparse particles. `fall` counts whole pattern heights per loop, so every loop closes.
float particles(vec2 p,float turns,float cells,float fall,float density,float radius,vec2 stretch,float seed){
  float sum=0.,a=TAU*turns;
  for(int j=0;j<3;j++){
    float fj=float(j),s=cells*(1.+fj*.8);
    vec2 q=(fall==0.?turn(.5+fj*1.1)*p:p)*s+fj*7.7;
    float period=ceil(s*1.3)+1.;
    float column=floor(q.x);
    q.y+=period*(hash12(vec2(column,seed+fj*31.))+fall*turns);
    vec2 id=vec2(column,mod(floor(q.y),period))+seed*1.7+fj*57.;
    vec2 k=hash22(id+3.3),m=hash22(id.yx+91.7);
    if(m.x>density) continue;
    float r=radius*(.3+.7*k.x*k.y+.25*m.y);
    vec2 wander=.13*vec2(sin(a+k.x*TAU),cos(a+k.y*TAU));
    vec2 d=fract(q)-.5-(k-.5)*.46-wander;
    float twinkle=.55+.45*sin(a*(1.+floor(3.*m.y))+k.y*17.);
    sum+=spot(d*stretch,r)*twinkle*(.35+.65*k.y)/(1.+fj*.35);
  }
  return sum;
}
float stars(vec2 p,float seed){
  return particles(p,uPhase*uCycles,13.,0.,.42,.05,vec2(1.),seed)+.5*particles(p+3.,uPhase*uCycles,31.,0.,.4,.07,vec2(1.),seed+5.);
}

vec3 lava(vec2 p,float a){
  float field=0.; vec2 grad=vec2(0.);
  float wide=.5*uRes.x/uRes.y/max(uScale,.05);
  float total=6.+floor(8.99*uP1);
  for(int i=0;i<16;i++){
    float fi=float(i);
    if(fi>=total) break;
    // Every blob draws its own column, start, pace, travel and size, so no line or wave forms.
    vec2 h=hash22(vec2(fi*7.+1.,uSeed*1.37+2.)),k=hash22(vec2(fi*3.+40.,uSeed*2.11+8.)),m=hash22(vec2(fi*5.+90.,uSeed*.71+4.));
    float phase=a*(1.+floor(1.6*k.y))*(m.y<.5?1.:-1.)+h.y*TAU;
    float middle=mix(-.3,.34,m.x),reach=mix(.12,.6,k.x);
    vec2 c=vec2(wide*1.04*(2.*(fi+h.x)/total-1.),middle+reach*min(uMotion*1.4,1.)*sin(phase+.35*sin(phase)));
    c.x+=.07*sin(phase*1.+k.x*9.);
    float speed=cos(phase);
    vec2 d=(p-c)*vec2(1.+.12*abs(speed),1.-.16*abs(speed));
    float size=mix(.0016,.026,h.y*h.y*(.35+.65*m.x)), q=dot(d,d)+.003;
    field+=size/q; grad-=2.*size*d/(q*q);
  }
  // Wax resting at the bottom, uneven and slowly heaving.
  float pool=.045*snoise(vec3(p.x*2.1,uSeed,.45*uMotion*sin(a)));
  float rest=1.25*exp(-(p.y+.47-pool)*15.);
  field+=rest; grad.y-=15.*rest;
  float w=.02+.2*uP2;
  float body=smoothstep(1.-w,1.+w*.35,field);
  float dome=1.-1./max(field,1.);
  // Dividing by the squared field gives every blob the even curvature of a drop.
  vec2 slope=-grad/max(field*field,.5);
  slope/=sqrt(dot(slope,slope)+110.);
  vec3 n=vec3(slope,sqrt(1.-dot(slope,slope)));
  float key=max(dot(n,normalize(vec3(-.45,.65,.6))),0.);
  float rim=pow(1.-n.z,2.);
  float heat=smoothstep(.6,-.55,p.y);
  vec3 wax=ramp(.2+.42*heat+.16*dome)*(.5+.75*key)+mix(uC1,uC2,.6)*rim*.4;
  wax+=uC3*pow(key,30.)*.24;
  vec3 back=mix(uBg,uC0,.25+.75*heat)+uC1*.3*min(field,1.)*heat+uC1*.28*spot((p+vec2(0.,.62))*vec2(.5,1.),.55);
  return mix(back,wax,body);
}

float clothHeight(float x,float y,float a){
  float u=x*(34.+uP1*60.);
  u+=2.1*snoise(vec3(x*4.2,y*.12,uSeed))+.7*snoise(vec3(x*11.,y*.45,uSeed+4.));
  u+=uMotion*.4*sin(a+x*4.+y*1.6)*(.6-y);
  float h=sin(u)+.48*sin(u*2.17+1.3+.6*snoise(vec3(x*3.,y*.4,9.)))+.2*sin(u*4.9+y*.8);
  return h/1.68;
}
vec3 velvet(vec2 p,float a,vec2 light){
  float openWidth=uP2+smoothstep(.93,1.,reveal());
  float wide=.5*uRes.x/uRes.y/max(uScale,.05)+.05;
  float rise=clamp(p.y+.5,0.,1.);
  float edge=openWidth*wide*(.92-.62*rise*rise);
  float side=p.x<0.?-1.:1.;
  float x=openWidth>.001?(abs(p.x)-edge)/max(wide-edge,.02)*wide:abs(p.x);
  float cloth=side*x+(openWidth>.001?side*3.:0.);
  float e=.0016;
  float h=clothHeight(cloth,p.y,a);
  float slope=(clothHeight(cloth+e,p.y,a)-h)/e*.017;
  vec3 n=normalize(vec3(-slope,.0,1.));
  vec2 to=light-p;
  float tone=.62+.55*snoise(vec3(cloth*5.5,p.y*.2,uSeed+7.));
  vec3 l=normalize(vec3(to.x*.55+.3,0.,.8));
  float lit=max(dot(n,l),0.);
  float valley=smoothstep(-.95,.55,h);
  float sheen=pow(1.-n.z,1.6)*lit;
  float weave=1.+.05*snoise(vec3(cloth*240.,p.y*9.,2.))+.05*snoise(vec3(cloth*70.,p.y*1.4,5.));
  float pool=.1+1.05*exp(-dot(to*vec2(.95,.8),to*vec2(.95,.8))*1.9);
  float level=valley*(.12+.62*lit*lit+.5*sheen)*weave*pool*(.55+.75*tone);
  vec3 col=ramp(clamp(level*.92,0.,1.))*(.18+1.25*level);
  col+=uC3*pow(max(level-.42,0.),2.)*.9;
  if(openWidth<=.001) return col;
  float gap=abs(p.x)-edge;
  vec3 behind=uBg*.6+uC1*.12*spot(p*vec2(.8,1.),.45);
  behind*=.35+.65*smoothstep(0.,-.12,gap);
  col*=.35+.65*smoothstep(0.,.025,gap);
  return mix(behind,col,1.-below(0.,gap));
}

vec3 flame(vec2 q,float blur,float power){
  // q is measured in flame heights from the wick.
  float y=q.y;
  float yy=clamp(y,0.,1.);
  float width=.40*pow(yy+.015,.55)*pow(1.-yy,.85)+.012;
  float outside=max(max(-y,y-1.)*2.2,0.);
  float d=abs(q.x)/width-1.+outside*9.;
  float soft=.16+blur*2.2;
  float body=1.-smoothstep(-soft,soft,d);
  float core=(1.-smoothstep(-.75-soft,.1,d))*smoothstep(.02,.34,y);
  float wick=spot((q-vec2(0.,.07))*vec2(1.3,1.),.12);
  vec3 col=mix(uC2,mix(uC3,vec3(1.,.97,.88),.6),core)*body*(1.-.55*wick);
  col+=vec3(.12,.26,.75)*body*spot((q-vec2(0.,.02))*vec2(1.,1.2),.15)*.8;
  return col*power;
}
vec3 candles(vec2 p,float a){
  float wide=uRes.x/uRes.y/max(uScale,.05);
  float table=-.27;
  float grain=octaves(p*vec2(1.5,22.),uSeed,3);
  vec3 c=mix(uBg,uC0,.35*spot(p+vec2(0.,.2),.6));
  // Distant, out-of-focus candlelight.
  for(int i=0;i<9;i++){
    float k=float(i)*2.399+uSeed;
    vec2 at=vec2(wide*(fract(float(i)*.618+.21)-.5),.02+.23*hash12(vec2(float(i),4.)));
    float r=.022+.03*hash12(vec2(float(i),8.));
    float disc=1.-smoothstep(r*.72,r*1.12,length(p-at));
    c+=mix(uC1,uC2,.55)*disc*(.14+.03*uMotion*sin(a*float(2+i%3)+k));
  }
  if(p.y<table) c=mix(uBg,uC0,.55)*(.75+.25*grain)*(.5+.5*smoothstep(-.6,table,p.y));
  int total=1+int(uP1*10.99);
  for(int i=0;i<12;i++){
    if(i>=total) break;
    float fi=float(i),k=fi*2.399+uSeed;
    float depth=total==1?1.:fi/float(total-1);
    vec2 h=hash22(vec2(fi+2.,uSeed+5.));
    float s=mix(.62,1.18,depth);
    float x=total==1?0.:wide*.92*(fract(fi*.618+.31)-.5)+(h.x-.5)*.05;
    float base=mix(table+.015,-.47,depth);
    float w=s*(.04+.016*h.x),tall=s*(.12+.17*h.y);
    float top=base+tall;
    float blur=uP2*.03*abs(depth-.72)*1.5+pixel();
    float flick=uMotion*(.5*sin(9.*a+k)+.3*sin(14.*a+2.*k)+.2*sin(23.*a+3.*k));
    float power=1.+.09*flick;
    float fh=s*(.092+.022*h.x)*(1.+.07*flick);
    vec2 q=p-vec2(x,top);
    // Light on the table, then the candle itself.
    if(p.y<table+.02){
      vec2 g=(p-vec2(x,base))*vec2(1.,2.6);
      c+=uC1*spot(g,.24*s)*.34*power*(.8+.2*grain);
      vec2 mirrorQ=vec2(p.x-x+.004*grain,base-p.y);
      c+=uC2*spot((mirrorQ-vec2(0.,tall*.55))*vec2(1.,.32),.026*s)*.28*power;
    }
    float lip=.16*w*sqrt(max(1.-q.x*q.x/(w*w),0.));
    float wobble=.12*w*snoise(vec3(q.x/w*1.6,k,1.));
    float foot=-tall-lip*1.3;
    float body=(1.-smoothstep(w-blur,w+blur,abs(q.x)))*(1.-smoothstep(-blur,blur,q.y-lip-wobble))*smoothstep(-blur,blur,q.y-foot);
    float across=clamp(q.x/w,-1.,1.);
    float round=sqrt(max(1.-across*across,0.));
    vec3 ivory=mix(uC3,vec3(1.,.93,.8),.35);
    float through=exp(min(q.y,0.)/(s*.055));
    vec3 wax=ivory*(.07+.13*round)+mix(uC2,ivory,.35)*through*(.55+.3*round)*power;
    wax+=ivory*.06*smoothstep(.55,1.,-across);
    float drip=smoothstep(.55,.95,snoise(vec3(across*2.3,k,3.)))*smoothstep(-tall*.65,0.,q.y);
    wax*=1.+.22*drip;
    float dish=1.-smoothstep(.7,1.,length((q-vec2(0.,wobble))/vec2(w*.92,lip+.0001*s+.13*w)));
    wax=mix(wax,mix(uC2,ivory,.55)*1.05*power,dish*.85);
    c=mix(c,wax,body);
    vec2 wq=q-vec2(.0015*s*sin(q.y*180.),.0);
    float wick=(1.-smoothstep(.0016*s,.0016*s+blur,abs(wq.x)))*step(-.002,q.y)*(1.-smoothstep(.017*s,.017*s+blur,q.y));
    c=mix(c,uBg*.5,wick);
    vec2 f=(q-vec2(0.,.011*s))/fh;
    f.x-=(.09*flick+.05*uMotion*sin(3.*a+k))*f.y*f.y;
    vec3 light=flame(f,blur/fh*2.,power);
    float cover=clamp(max(light.r,max(light.g,light.b)),0.,1.);
    c=c*(1.-cover*.85)+light;
    vec2 halo=q-vec2(0.,fh*.55);
    c+=uC2*spot(halo,.075*s)*.24*power+uC1*spot(halo,.23*s)*.3*power;
  }
  return c;
}

// Mirror tiles sit in latitude rows; each row holds as many whole tiles as fit around it.
vec4 mirrorTile(vec3 n,float rows,float spin){
  float v=(asin(clamp(n.y,-1.,1.))/3.14159265+.5)*rows;
  float row=clamp(floor(v),0.,rows-1.);
  float lat=((row+.5)/rows-.5)*3.14159265;
  float columns=max(floor(rows*2.*cos(lat)),4.);
  float u=fract(atan(n.x,n.z)/TAU+spin)*columns;
  return vec4(fract(u)-.5,fract(v)-.5,floor(u)+row*131.,((floor(u)+.5)/columns-spin)*TAU);
}
vec3 disco(vec2 p,float a,vec2 light){
  vec2 v=p-stagePoint(params.points.zw)/max(uScale,.05);
  float radius=.07+.21*uP1;
  float rows=12.+floor(uP2*22.);
  float spin=uPhase*uCycles;
  vec3 lamps[3]=vec3[3](normalize(vec3(light-v,.55)),normalize(vec3(.8,.35,.6)),normalize(vec3(-.25,-.75,.65)));
  vec3 tints[3]=vec3[3](uC3,uC2,mix(uC1,uC2,.5));
  float d=length(v);
  vec3 col=uBg+uC0*.55*spot(v,.75)+uC1*.1*spot(p-light,.6);
  // Each lamp throws the ball's tile pattern onto the wall; the patterns turn with the ball.
  vec3 wall=normalize(vec3(v,.55));
  for(int i=0;i<3;i++){
    float count=floor(rows*(.8+.22*float(i)));
    vec4 tile=mirrorTile(wall,count,(i==1?-spin:spin)+.13*float(i));
    float k=postHash(vec2(tile.z,3.+float(i)));
    vec2 off=(vec2(postHash(vec2(tile.z,7.)),postHash(vec2(tile.z,11.)))-.5)*.3;
    float soft=.1+.22*uSoftness;
    vec2 box=abs(tile.xy-off);
    float beam=1.-smoothstep(.17-soft*.5,.17+soft,length(max(box-.05,0.))+.05);
    col+=tints[i]*beam*smoothstep(.35,1.,k)*(i==0?.62:.36)*smoothstep(radius*.8,radius*2.2,d)*exp(-d*.7);
  }
  if(params.studio.y>.5) return col;
  col+=uC1*.22*exp(-max(d-radius,0.)*9.);
  col=mix(col,uC0*.8+uC1*.25,lineMask(v.x,.0016)*step(radius*.98,v.y));
  float cover=below(radius,d);
  if(cover<=0.) return col;
  vec2 s=v/radius;
  vec3 n=vec3(s,sqrt(max(0.,1.-dot(s,s))));
  vec4 tile=mirrorTile(n,rows,spin);
  float lat=asin(clamp(n.y,-1.,1.));
  float rowLat=((floor((lat/3.14159265+.5)*rows)+.5)/rows-.5)*3.14159265;
  vec2 jitter=(vec2(postHash(vec2(tile.z,1.)),postHash(vec2(tile.z,2.)))-.5)*.13;
  float lon=tile.w+jitter.x,la=rowLat+jitter.y;
  vec3 face=vec3(sin(lon)*cos(la),sin(la),cos(lon)*cos(la));
  vec3 r=reflect(vec3(0.,0.,-1.),face);
  // The room each mirror sees: a dim gradient, a few large soft panels, and the lamps.
  float room=.5+.5*snoise(vec3(r.xy*1.9,r.z*1.9+uSeed));
  vec3 mirrorColor=ramp(.2+.62*room*room)*(.22+.85*room);
  for(int i=0;i<3;i++){
    float hit=max(dot(r,lamps[i]),0.);
    mirrorColor+=tints[i]*(pow(hit,60.)*2.6+pow(hit,7.)*.75);
  }
  float polish=postHash(vec2(tile.z,5.));
  mirrorColor*=.55+.75*polish;
  mirrorColor+=uC3*.55*smoothstep(.9,.97,polish);
  mirrorColor*=1.+.12*(tile.y-tile.x);
  // Grout keeps a constant width on the ball and fades out where a tile shrinks below a few pixels.
  float across=rows*2.*pixel()/(TAU*radius)/max(n.z,.08);
  float down=rows*pixel()/(3.14159265*radius)/max(sqrt(1.-min(n.y*n.y,.99)),.12);
  vec2 aa=vec2(across,down);
  vec2 seam=smoothstep(vec2(.455)-aa,vec2(.455)+aa,abs(tile.xy));
  float grout=max(seam.x,seam.y)*(1.-smoothstep(.35,.9,max(across,down)));
  mirrorColor=mix(mirrorColor,uBg*.4,grout*.9);
  mirrorColor*=.35+.65*smoothstep(0.,.45,n.z);
  return mix(col,mirrorColor,cover);
}

vec3 skyColor(vec2 p,float horizon,vec2 sun){
  float y=p.y-horizon;
  vec2 off=(p-sun)*vec2(.7,1.5);
  // The sky warms towards the light, so one palette gives a cool and a warm side.
  vec3 low=ramp(.2+.3*uP2+.34*exp(-dot(off,off)*3.2));
  vec3 sky=mix(low,mix(uBg,uC0,.4),smoothstep(-.05,.6,y));
  sky+=uC2*spot((p-sun)*vec2(.75,1.),.36)*(.16+.4*uP2);
  return sky+uC3*spot(p-sun,.13)*.3;
}
float ridgeLine(float x,float seed,int count){
  float s=0.,amp=.5,f=1.3;
  for(int i=0;i<count;i++){
    float n=1.-abs(snoise(vec3(x*f+seed*3.1,seed*7.7,float(i)*3.)));
    s+=amp*n*n; amp*=.47; f*=2.07;
  }
  return s;
}
vec3 mountains(vec2 p){
  vec2 sun=vec2(.2,.2);
  float base=-.1+.3*(uP1-.5);
  vec3 col=skyColor(p,base,sun);
  col+=uC3*(1.-smoothstep(.036,.041,length(p-sun)))*.75;
  float veil=drift(p*vec2(1.1,3.2),vec2(.7*uMotion,0.),uPhase*uCycles,3.,4);
  col=mix(col,ramp(.55),smoothstep(.05,.9,veil)*.22*smoothstep(base,base+.3,p.y));
  vec3 air=ramp(.22+.33*uP2);
  for(int i=0;i<5;i++){
    float k=float(i)/4.;
    float x=p.x*(1.-.18*k)+float(i)*4.7+uSeed;
    float h=base+.13-.37*k+(ridgeLine(x,float(i)+1.,7)-.42)*mix(.42,.27,k);
    float under=h-p.y;
    vec3 rock=mix(mix(air,uC0,.35),uBg*.55,pow(k,.55));
    // Light catches the sun-facing slopes, broken up by gullies running down them.
    vec2 g=vec2(x*5.5,p.y*5.)+.35*snoise(vec3(x*3.,p.y*3.,float(i)));
    float facing=octaves(g+vec2(.09,.06),float(i),5)-octaves(g,float(i),5);
    rock*=1.+(1.-k*.45)*clamp(facing*1.1,-.4,.5);
    float fog=smoothstep(0.,.27,under)*(1.-k*.72);
    fog*=.62+.38*drift(vec2(p.x*1.3,p.y*3.)+float(i)*5.,vec2(.8*uMotion,0.),uPhase*uCycles,float(i),3);
    rock=mix(rock,air,clamp(fog,0.,1.)*.8);
    col=mix(col,rock,below(h,p.y));
  }
  return col;
}
vec3 ocean(vec2 p,float a){
  float horizon=-.02+.3*(uP1-.5);
  vec2 sun=vec2(0.,horizon+.21);
  vec3 sky=skyColor(p,horizon,sun);
  float cloud=drift(vec2(p.x*1.2,(p.y-horizon)*5.),vec2(.5*uMotion,0.),uPhase*uCycles,uSeed,5);
  sky=mix(sky,mix(uC0,uC2,.35+.4*spot(p-sun,.35)),smoothstep(.0,.8,cloud)*.5*smoothstep(.0,.12,p.y-horizon));
  sky+=uC3*(1.-smoothstep(.041,.047,length(p-sun)))*.9;
  float d=horizon-p.y;
  float dist=.34/max(d,.0012);
  vec2 world=vec2(p.x*dist,dist);
  float footprint=dist*dist*pixel()/.34;
  vec2 slope=vec2(0.);
  float lost=0.;
  world+=.12*vec2(snoise(vec3(world*.5,1.)),snoise(vec3(world*.5,8.)));
  for(int i=0;i<18;i++){
    float fi=float(i);
    float k=2.1*pow(1.24,fi);
    float angle=1.57+1.25*sin(fi*2.399+uSeed);
    vec2 dir=vec2(cos(angle),sin(angle));
    float speed=1.+floor(1.15*sqrt(k)*max(uMotion,.2));
    float amp=(.028+.075*uP2)*pow(1.24,-fi*.12);
    float keep=exp(-pow(k*footprint*.45,2.));
    float s=sin(dot(dir,world)*k+speed*a+fi*4.1);
    slope+=dir*amp*(s+.35*s*abs(s))*keep;
    lost+=amp*amp*(1.-keep);
  }
  vec3 view=normalize(vec3(p.x,-max(d,.0012),1.));
  vec3 n=normalize(vec3(-slope.x,1.,-slope.y));
  vec3 r=reflect(view,n); r.y=abs(r.y)+.004;
  vec2 seen=vec2(r.x/max(r.z,.15),horizon+min(r.y/max(r.z,.15),1.4)+sqrt(lost)*.7);
  float fresnel=.03+.97*pow(1.-max(dot(-view,n),0.),5.);
  vec3 deep=mix(uBg,uC0,.55)+uC1*.1*smoothstep(-.1,.25,slope.y);
  vec3 water=mix(deep,skyColor(seen,horizon,sun)*.85,clamp(fresnel,0.,1.));
  vec3 toSun=normalize(vec3(sun.x,sun.y-horizon,1.));
  float rough=.0016+lost*.55;
  vec3 miss=r-toSun;
  water+=uC3*exp(-(miss.x*miss.x*2.2+miss.y*miss.y*.55)/(rough*3.))*min(1.5,.012/sqrt(rough)+.45);
  water=mix(water,skyColor(vec2(p.x,horizon),horizon,sun),exp(-d*55.)*.6);
  return mix(sky,water,below(horizon,p.y));
}
float pineShape(vec2 q,float k){
  // q in tree heights, trunk at x=0; drooping tiers get narrower towards the top.
  if(q.y>1.02) return 0.;
  float y=clamp(q.y,0.,1.);
  float tiers=y*(8.+3.*k);
  float t=fract(tiers);
  float w=.235*pow(1.-y,.88)*(1.-.44*t)+.004;
  w*=1.+.3*snoise(vec3(q.y*34.,k*9.+step(0.,q.x)*4.,1.))*(1.-y*.4);
  float edge=pixel()*7.;
  float trunk=(1.-smoothstep(.013,.013+edge,abs(q.x)))*step(q.y,.12);
  return max((1.-smoothstep(w-edge,w+edge,abs(q.x)))*smoothstep(.035,.07,q.y),trunk);
}
vec3 pines(vec2 p,float a){
  float base=-.16+.2*(uP1-.5);
  vec2 sun=vec2(.14,.2);
  vec3 col=skyColor(p,base,sun);
  col+=uC3*stars(p,2.)*.8*smoothstep(base,base+.4,p.y);
  col+=mix(uC2,uC3,.7)*(1.-smoothstep(.043,.047,length(p-sun)))*(.8+.2*octaves(p*16.,1.,3));
  vec3 air=ramp(.18+.3*uP2);
  for(int i=0;i<4;i++){
    float k=float(i)/3.;
    float spacing=mix(.05,.17,k*k*.7+k*.3);
    float ground=base+.05-.33*k+.035*sin(p.x*2.6+float(i)*2.1+uSeed)+.012*sin(p.x*7.+float(i));
    vec3 ink=mix(mix(air,uBg,.3),uBg*.45,pow(k,.7));
    float cover=below(ground,p.y);
    float cell=floor(p.x/spacing);
    for(int j=-1;j<=1;j++){
      float id=cell+float(j);
      vec2 h=hash22(vec2(id,float(i)*13.+uSeed));
      float tall=spacing*(2.1+1.9*h.y);
      float x=(id+.5+(h.x-.5)*.7)*spacing;
      float foot=base+.05-.33*k+.035*sin(x*2.6+float(i)*2.1+uSeed)+.012*sin(x*7.+float(i))-.012;
      vec2 q=(p-vec2(x,foot))/tall;
      q.x+=.012*uMotion*sin(a+x*5.)*q.y*q.y;
      if(abs(q.x)<.4 && q.y>0.) cover=max(cover,pineShape(q,h.x));
    }
    float fog=smoothstep(.12,-.12,p.y-ground)*(1.-k)*.75;
    fog*=.65+.35*drift(p*vec2(1.6,3.5)+float(i)*3.,vec2(.8*uMotion,0.),uPhase*uCycles,float(i),3);
    ink=mix(ink,air,clamp(fog,0.,1.));
    col=mix(col,ink,cover);
  }
  return col;
}
vec3 bethlehem(vec2 p,float a){
  float ground=-.205+.012*sin(5.*p.x+1.)+.02*sin(2.2*p.x);
  vec2 star=vec2(0.,.23);
  vec3 sky=mix(ramp(.12+.3*uP2),mix(uBg,uC0,.3),smoothstep(-.25,.45,p.y));
  sky+=uC3*stars(p,1.)*.9*smoothstep(-.25,.1,p.y);
  sky+=uC2*spot(p-star,.3)*(.2+.25*uP2);
  // Far hills and the sleeping town give the stable some depth.
  float hill=-.13+.045*sin(p.x*3.1+.6)+.02*sin(p.x*7.3);
  float town=0.;
  float cell=floor(p.x*17.),h=hash12(vec2(cell,3.));
  float inside=abs(fract(p.x*17.)-.5);
  if(abs(p.x)>.33 && h>.3) town=hill+.012+.034*h*step(inside,.42)+.018*step(.72,h)*sqrt(max(0.,1.-pow(inside/.3,2.)));
  vec3 far=mix(uBg,uC1,.22);
  sky=mix(sky,far,max(below(hill,p.y),town!=0.?below(town,p.y):0.));
  vec2 w=vec2((fract(p.x*17.)-.5-(hash12(vec2(cell,9.))-.5)*.4)/17.,p.y-hill-.02);
  if(abs(p.x)>.33 && h>.55) sky+=uC3*spot(w*vec2(1.,.75),.0042)*.9;
  sky+=uC3*starLight(p-star,.07+.09*uP1+.12*reveal())*(.93+.07*sin(a*2.));
  sky+=uC2*.22*exp(-abs(p.x)*mix(26.,9.,clamp(.23-p.y,0.,1.)))*step(p.y,star.y)*smoothstep(-.3,.2,p.y);
  vec2 q=p-vec2(0.,-.215);
  float x=abs(q.x),roof=.215-.5*x;
  float room=below(roof,q.y)*below(.19,x);
  sky=mix(sky,mix(uC1,uC2,.55)*(.35+.9*spot(q-vec2(0.,.055),.13)),room*.8);
  sky+=uC3*spot(q-vec2(0.,.05),.05)*(1.+.5*reveal());
  float shape=lineMask(q.y-roof,.011)*below(.235,x)+lineMask(x-.185,.009)*below(roof,q.y);
  shape+=below(.021,length(vec2(x-.088,q.y-.098)))+below(.041,length(vec2(x-.104,(q.y-.032)*.55)));
  shape+=lineMask(q.y-.036,.012)*below(.04+q.y*.38,x)+lineMask(abs(q.y-.012)-x*.72,.004)*below(.032,x);
  float floorLine=ground-.004;
  vec3 land=mix(uBg*.35,uC1,.3*spot((p-vec2(0.,-.23))*vec2(1.,2.6),.3));
  sky=mix(sky,uBg*.3,clamp(shape,0.,1.)*step(-.03,q.y));
  return mix(sky,land,below(floorLine,p.y));
}
float hillCross(vec2 q,float tall){
  float t=tall*.034;
  return max(lineMask(q.x,t)*below(tall,q.y)*step(-.05,q.y),lineMask(q.y-tall*.7,t)*below(tall*.27,abs(q.x)));
}
float calvary(float x,float base){ return base+.1*exp(-x*x*9.)+.012*sin(x*9.+1.)+.018*sin(x*3.7); }
vec3 sunriseHill(vec2 p,float a){
  float base=-.27+.22*(uP1-.5);
  vec2 sun=vec2(0.,base+.17);
  vec3 col=skyColor(p,base,sun);
  float cloud=drift(vec2(p.x*1.1,p.y*4.5),vec2(.55*uMotion,0.),uPhase*uCycles,uSeed,5);
  col=mix(col,mix(uC1,uC3,.55*spot(p-sun,.5)),smoothstep(.05,.9,cloud)*.5*smoothstep(base,base+.25,p.y));
  vec2 v=p-sun;
  float ang=atan(v.y,v.x);
  float ray=.5+.25*sin(ang*13.+a)+.25*sin(ang*21.-a+1.3);
  col+=uC2*ray*ray*exp(-length(v)*3.2)*.42;
  col+=uC3*(spot(v,.1)+.4*spot(v,.24));
  float far=base+.015+.03*sin(p.x*2.7+2.);
  col=mix(col,mix(ramp(.25),uBg,.35),below(far,p.y));
  float shape=below(calvary(p.x,base),p.y);
  shape=max(shape,hillCross(p-vec2(0.,calvary(0.,base)),.27));
  shape=max(shape,hillCross(p-vec2(-.25,calvary(.25,base)),.19));
  shape=max(shape,hillCross(p-vec2(.25,calvary(.25,base)),.19));
  vec3 land=uBg*.45+uC1*.16*exp(-max(calvary(p.x,base)-p.y,0.)*34.)*exp(-abs(p.x)*2.5);
  return mix(col,land,shape);
}
vec3 village(vec2 p,float a){
  float base=-.17+.2*(uP1-.5);
  vec2 moon=vec2(-.42,.27);
  vec3 col=skyColor(p,base,moon)*.8;
  col+=uC3*stars(p,2.)*.8*smoothstep(base,base+.3,p.y);
  col+=mix(uC2,uC3,.75)*(1.-smoothstep(.034,.038,length(p-moon)))*.85;
  vec3 snow=mix(uC1,uC3,.24);
  for(int i=0;i<3;i++){
    float k=float(i)/2.;
    float spacing=mix(.115,.25,k);
    float shift=float(i)*3.3+uSeed;
    float cell=floor(p.x/spacing+.5);
    float x0=cell*spacing;
    float level=base+.07-.24*k;
    float groundHere=level+.03*sin(p.x*3.+shift)+.012*sin(p.x*7.1+shift);
    float foot=level+.03*sin(x0*3.+shift)+.012*sin(x0*7.1+shift)-.006;
    vec2 h=hash22(vec2(cell+20.,float(i)*7.+uSeed));
    vec2 q=(p-vec2(x0+(h.x-.5)*spacing*.2,foot))/spacing;
    bool church=i==1 && cell==1.;
    float glow=.9+.1*sin(a*2.+cell*1.9);
    vec3 warm=mix(uC3,vec3(1.,.74,.36),.72)*glow;
    vec3 wall=mix(uBg,uC0,.55)*(.65+.5*(1.-k));
    if(h.y>.14 || church){
      float half_=church?.26:.24+.08*h.x, wallTop=church?.34:.24+.13*h.y, pitch=church?1.15:.8;
      float roof=wallTop+(half_-abs(q.x))*pitch+.02;
      float w=pixel()/spacing;
      float body=(1.-smoothstep(half_-w,half_+w,abs(q.x)))*(1.-smoothstep(roof-w,roof+w,q.y));
      if(!church){
        vec2 c=q-vec2(half_*.5,wallTop+half_*pitch*.72);
        float stack=(1.-smoothstep(.028,.028+w,abs(c.x)))*(1.-smoothstep(.12,.12+w,abs(c.y)));
        col=mix(col,wall*.8,stack);
        col=mix(col,snow,(1.-smoothstep(.036,.036+w,abs(c.x)))*(1.-smoothstep(.018,.018+w,abs(c.y-.125))));
      } else {
        float spire=1.28-q.y;
        float tower=(1.-smoothstep(.09,.09+w,abs(q.x)))*(1.-smoothstep(.86,.86+w,q.y));
        float tip=(1.-smoothstep(spire*.27,spire*.27+w,abs(q.x)))*step(.84,q.y)*step(q.y,1.28);
        col=mix(col,wall*.9,tower); col=mix(col,snow*.9,tip);
        col=mix(col,snow,max((1.-smoothstep(.008,.008+w,abs(q.x)))*step(1.24,q.y)*step(q.y,1.42),(1.-smoothstep(.04,.04+w,abs(q.x)))*(1.-smoothstep(.008,.008+w,abs(q.y-1.36)))));
        col=mix(col,warm,(1.-smoothstep(.03,.03+w,abs(q.x)))*(1.-smoothstep(.055,.055+w,abs(q.y-.72))));
      }
      col=mix(col,wall,body);
      vec2 pane=vec2(abs(q.x)-half_*.47,q.y-wallTop*.56);
      float lit=(1.-smoothstep(.048,.048+w,abs(pane.x)))*(1.-smoothstep(.062,.062+w,abs(pane.y)));
      float bars=max(1.-smoothstep(.004,.004+w,abs(pane.x)),1.-smoothstep(.004,.004+w,abs(pane.y)));
      col=mix(col,mix(warm,wall,bars*.8),lit);
      col+=warm*.2*(1.-lit)*exp(-dot(pane,pane)*70.)*step(h.x,.85);
      float slab=q.y-roof;
      float over=half_+.05;
      float cap=(1.-smoothstep(over-w,over+w,abs(q.x)))*smoothstep(-.055-w,-.055+w,slab)*(1.-smoothstep(.022-w,.022+w,slab));
      col=mix(col,snow*(q.x<0.?1.08:.78),cap);
    }
    vec3 field=mix(snow*(.62-.14*k),mix(uBg,uC0,.6),smoothstep(0.,.3,groundHere-p.y));
    field*=1.+.1*octaves(p*vec2(5.,16.)+shift,1.,3);
    field+=warm*.2*exp(-pow((p.x-x0)/spacing*3.2,2.))*exp(-abs(groundHere-p.y)/spacing*5.);
    col=mix(col,field,below(groundHere,p.y));
  }
  return col;
}

float lancet(vec2 q,float half_,float spring){
  // Two arcs meeting in a point above the spring line; negative inside.
  if(q.y<=spring) return abs(q.x)-half_;
  float r=half_*1.75;
  return length(vec2(abs(q.x)+r-half_,q.y-spring))-r;
}
vec3 stainedGlass(vec2 q,float seed,float density,out float lead){
  vec2 g=q*density,cell=floor(g),f=fract(g);
  float near=9.,second=9.; vec2 owner=vec2(0.);
  for(int y=-1;y<=1;y++) for(int x=-1;x<=1;x++){
    vec2 o=vec2(float(x),float(y));
    vec2 k=hash22(cell+o+seed);
    float d=length(o+.15+.7*k-f);
    if(d<near){second=near;near=d;owner=cell+o;}else second=min(second,d);
  }
  lead=smoothstep(.035,.085,second-near);
  vec2 k=hash22(owner+seed+40.);
  return mix(ramp(.28+.62*k.x),ramp(.75),.25*k.y)*(.55+.75*k.y);
}
vec3 cathedral(vec2 p,float a,vec2 light){
  float stone=octaves(p*7.,2.,4);
  vec3 col=mix(uBg,uC0,.32)*(.55+.18*stone);
  float glowing=0.; vec3 spill=vec3(0.);
  for(int i=-2;i<=2;i++){
    float fi=float(i),outer=abs(fi);
    vec2 q=p-vec2(fi*.325,.06-.05*outer);
    float half_=.118,spring=.16-.03*outer;
    float d=max(lancet(q,half_,spring),-.40+.04*outer-q.y);
    float lead;
    float shine=.4+.85*spot(p-light*vec2(1.,.6),.55)+.12*sin(a+fi*1.4);
    // Medallions down the middle, small leaded panes around them.
    vec2 m=vec2(q.x,mod(q.y+.3,.19)-.095);
    float disc=length(m)-.066;
    float density=13.+uP1*17.;
    vec3 glass=stainedGlass(disc<0.?m*turn(.4)+fi:q,fi*13.+uSeed+(disc<0.?70.:0.),density*(disc<0.?1.25:1.),lead);
    if(disc<0.) glass=mix(glass,uC3,.32*spot(m,.05)+.1);
    lead*=smoothstep(.0025,.0055,abs(disc))*smoothstep(.002,.005,abs(d+.013));
    glass*=(.86+.2*snoise(vec3(q*70.,fi)))*lead*shine*(.75+.75*uP2);
    float frame=1.-smoothstep(0.,.022,d);
    col=mix(col,mix(uBg,uC0,.6)*(.7+.9*smoothstep(.022,.0,d)*.5),frame);
    col=mix(col,glass+uBg*.2,below(0.,d));
    float below_=max(-.34-q.y,0.);
    spill+=mix(uC1,uC2,.5+.2*fi*.5)*exp(-max(d,0.)*13.)*.2;
    // Coloured light falling through the haze.
    vec2 b=p-vec2(fi*.325,-.05); b.x-=b.y*.35;
    float shaft=1.-smoothstep(.05,.17,abs(b.x));
    spill+=mix(uC1,uC2,.4)*shaft*smoothstep(.12,-.45,p.y)*(.10+.05*sin(a+fi*2.))*uP2;
  }
  return col+spill*(.4+.6*uP2);
}
vec3 windowLight(vec2 p,float a,vec2 light){
  vec3 wall=mix(uBg,uC0,.5);
  float plaster=1.+.07*octaves(p*9.,3.,4)+.05*octaves(p*46.,8.,2);
  vec2 q=p-light*.45;
  q.y+=q.x*.24; q.x+=q.y*.3;
  float size=.75+.55*uP1;
  q/=size;
  float blur=.006+.05*uSoftness*(.6+.8*clamp(.35-q.y,0.,1.));
  vec2 half_=vec2(.44,.36);
  vec2 rim=1.-smoothstep(half_-blur,half_+blur,abs(q));
  vec2 pane=abs(fract(q/vec2(.293,.36)+vec2(.5,0.))-.5)*vec2(.293,.36);
  vec2 bar=smoothstep(vec2(.009)-blur*.3,vec2(.009)+blur*.8,vec2(.1465,.18)-pane);
  float lit=rim.x*rim.y*bar.x*bar.y;
  // Leaves outside the window sway in front of the light.
  vec2 sway=.03*uMotion*vec2(sin(a+q.y*4.),.6*cos(a+q.x*3.));
  float leaves=octaves((q+sway)*vec2(2.3,3.1)+uSeed,2.,3);
  float shade=smoothstep(-.45-uSoftness*.4,.6+uSoftness*.4,leaves-.65*(q.x+q.y)+.22);
  lit*=.24+.76*shade;
  vec3 col=wall*plaster*(.5+.55*spot(q,.9));
  col+=mix(uC1,uC2,.55)*spot(q,.62)*.2;
  col+=mix(uC2,uC3,.55*lit)*lit*plaster*.82;
  float shaft=.5+.5*snoise(vec3((p.x*.9-p.y*.55)*5.,uSeed,.4*sin(a)));
  return col+uC2*uP2*.13*shaft*spot(q-vec2(-.3,.3),.8);
}
float silkHeight(vec2 p,float a){
  vec2 w=.22*uMotion*vec2(cos(a),sin(a));
  float bend=snoise(vec3(p*.75+w,uSeed));
  float bend2=snoise(vec3(p*1.5-w.yx+4.,uSeed+2.));
  float u=(p.y*.95-p.x*.42)*(4.5+13.*uP1)+3.*bend+.9*bend2;
  return (sin(u)+.3*sin(u*1.7+2.*bend+.8)+.07*sin(u*3.3-bend2*2.))/(4.5+13.*uP1);
}
vec3 silk(vec2 p,float a){
  float e=.0025;
  float h=silkHeight(p,a);
  vec2 g=vec2(silkHeight(p+vec2(e,0.),a)-h,silkHeight(p+vec2(0.,e),a)-h)/e;
  vec3 n=normalize(vec3(-g*.62,1.));
  vec3 l=normalize(vec3(-.4,.75,.5));
  float diffuse=max(dot(n,l),0.);
  float gloss=pow(max(dot(n,normalize(l+vec3(0.,0.,1.))),0.),26.);
  float fill=pow(max(dot(n,normalize(vec3(.6,-.6,.5))),0.),3.);
  float crest=.5+.5*clamp(h*(4.5+13.*uP1)/1.2,-1.,1.);
  float level=.03+.42*pow(diffuse,2.2)+.26*crest*crest+.1*fill;
  vec3 col=ramp(level)*(.3+.85*diffuse);
  col+=mix(uC2,uC3,.6)*gloss*(.12+.55*uP2);
  return col+uC1*fill*.12;
}
vec3 galaxy(vec2 p,float a){
  vec2 q=turn(-.42)*p*vec2(1.,1.75);
  float r=length(q),arms=floor(2.+3.*uP1),twist=2.+3.*uP2;
  float cloud=octaves(p*3.2+uSeed,1.+.12*sin(a),5);
  float ang=atan(q.y,q.x)*arms+twist*arms*.62*log(r+.045)*1.4+a+cloud*.9;
  float arm=pow(.5+.5*cos(ang),1.7);
  float lane=pow(.5+.5*cos(ang+1.25),5.);
  float disk=exp(-r*3.3);
  float fine=octaves(p*11.+uSeed,3.,4);
  float gas=disk*(.16+1.15*arm*(.72+.5*cloud+.3*fine));
  gas*=1.-.62*lane*smoothstep(.05,.18,r)*(.6+.5*fine);
  vec3 col=mix(uBg,uC0,.22+.25*octaves(p*1.4,6.,4));
  col+=ramp(.3+.62*clamp(gas,0.,1.))*max(gas,0.)*1.25;
  col+=uC2*arm*disk*pow(max(fine,0.),2.)*1.1;
  col+=mix(uC3,vec3(1.,.93,.82),.45)*(.95*spot(q,.075)+.4*spot(q,.17));
  col+=uC3*stars(p,2.)*(.65+.5*arm*disk);
  return col;
}
vec3 danceFloor(vec2 p,float a){
  float horizon=.2,d=horizon-p.y;
  vec3 haze=mix(uBg,uC1,.32*exp(-abs(d)*7.));
  float ang=atan(p.x,.62-p.y);
  for(int i=0;i<6;i++){
    float at=(float(i)-2.5)*.27+.1*uMotion*sin(a+float(i)*1.9);
    haze+=ramp(.35+.11*float(i))*exp(-pow((ang-at)*24.,2.))*.24*smoothstep(-.35,.5,p.y);
  }
  float z=.42/max(d,.002);
  float count=2.2+uP1*3.6;
  vec2 grid=vec2(p.x*z,z)*count;
  vec2 id=floor(grid),f=abs(fract(grid)-.5);
  float px=pixel()*z*count;
  vec2 foot=vec2(px,px*z/.42);
  vec2 edge=smoothstep(vec2(.455)-foot,vec2(.455)+foot,f);
  float seam=max(edge.x,edge.y);
  vec2 k=hash22(id+uSeed);
  // Tiles swell in a wave from the middle, each with its own offset.
  float beat=pow(.5+.5*sin(a*(2.+floor(2.*k.x))+k.y*TAU-length(id)*.35),2.);
  vec3 tile=ramp(.2+.7*k.x)*(.1+beat*(.55+.65*uP2));
  tile*=.72+.38*(1.-smoothstep(0.,.6,length(fract(grid)-.5)));
  vec3 average=ramp(.5)*(.1+.36*(.55+.65*uP2));
  float far=smoothstep(.2,.9,max(foot.x,foot.y));
  vec3 floorColor=mix(mix(tile,uBg*.5,seam),average*.75,far);
  floorColor+=haze*.18;
  floorColor=mix(floorColor,haze,exp(-max(d,0.)*13.));
  return mix(haze,floorColor,below(horizon,p.y));
}
vec3 cloudscape(vec2 p){
  float t=uPhase*uCycles;
  vec2 travel=vec2(.75*uMotion,0.);
  vec2 q=p*vec2(1.25,1.9)+uSeed;
  float broad=drift(q,travel,t,1.,6);
  vec2 l=normalize(vec2(-.5,.8));
  float toward=drift(q+l*.16,travel,t,1.,4);
  float amount=mix(.45,-.35,uP1);
  float dens=smoothstep(amount-.12,amount+.55,broad);
  float lit=clamp(.5+(broad-toward)*1.25,0.,1.);
  vec3 sky=mix(ramp(.3+.2*uP2),mix(uBg,uC0,.75),smoothstep(-.5,.55,p.y));
  sky+=uC2*spot(p-vec2(-.45,.42),.6)*.35*uP2;
  vec3 cloud=mix(mix(uC0,uC1,.45),mix(uC2,uC3,.55),lit*lit*(3.-2.*lit));
  cloud*=1.-.35*smoothstep(.4,1.,dens)*(1.-lit);
  float rim=dens*(1.-dens)*4.;
  return mix(sky,cloud,dens*.94)+uC3*rim*lit*.1;
}
vec3 fireworks(vec2 p){
  vec3 c=mix(uBg,uC0,.45*smoothstep(.5,-.6,p.y));
  float wide=.5*uRes.x/uRes.y;
  for(int i=0;i<7;i++){
    float fi=float(i),k=fract(fi*.618+uSeed*.31);
    float clock=uPhase*uCycles*2.+fi/7.;
    float time=fract(clock);
    float shot=mod(floor(clock),2.*uCycles);
    vec2 h=hash22(vec2(fi*3.+shot*11.,uSeed+2.));
    vec2 at=vec2(wide*.82*(2.*fract(k+shot*.37)-1.),.02+.33*h.y);
    vec3 tint=ramp(.45+.5*h.x);
    if(time<.16){
      float u=time/.16;
      vec2 q=p-vec2(at.x,mix(-.6,at.y,1.-(1.-u)*(1.-u)));
      c+=uC3*spot(q*vec2(1.,step(0.,q.y)*.9+.1),.006)*(1.-u*.5);
      continue;
    }
    float t=(time-.16)/.84;
    float fade=pow(1.-t,1.6);
    float reach=(.13+.2*uP1)*(.75+.5*h.x)*(1.-exp(-t*4.2));
    c+=tint*spot(p-at,.24)*.38*exp(-t*9.);
    c+=uC3*spot(p-at,.035)*exp(-t*22.);
    for(int s=0;s<3;s++){
      float fs=float(s);
      vec2 q=p-at+vec2(0.,.15*t*t);
      float n=26.+floor(26.*uP2)-fs*7.;
      float ang=(atan(q.y,q.x)/TAU+.5)*n+fs*.37;
      float id=mod(floor(ang),n);
      vec2 j=hash22(vec2(id+fs*61.,fi+shot*5.));
      float r=length(q);
      // Shells are spheres, so the inner sparks travel at a slant and look slower.
      float tip=reach*(1.-fs*.27)*(.68+.36*j.x);
      float across=(fract(ang)-.5-(j.y-.5)*.45)/n*TAU*r;
      float along=(r-tip)/max(reach,.01);
      float trail=exp(along*mix(9.,4.5,uP2))*step(along,0.);
      float thin=spot(vec2(across,0.),.0014+.0012*fade);
      float glitter=.6+.4*sin(t*60.+j.x*40.);
      float head=spot(vec2(across,r-tip),.0042);
      c+=(tint*thin*trail*1.7+mix(tint,uC3,.6)*head*2.6)*fade*mix(1.,glitter,t);
    }
  }
  return c;
}

vec3 studioLook(vec2 p){
  float a=loopAngle();
  vec2 light=stagePoint(params.points.xy)/max(uScale,.05);
  if(uLook==19) return lava(p,a);
  if(uLook==20) return velvet(p,a,light);
  if(uLook==21) return candles(p,a);
  if(uLook==22) return bethlehem(p,a);
  if(uLook==23) return disco(p,a,light);
  if(uLook==24) return mountains(p);
  if(uLook==25) return ocean(p,a);
  if(uLook==26) return windowLight(p,a,light);
  if(uLook==27) return silk(p,a);
  if(uLook==28) return galaxy(p,a);
  if(uLook==29) return danceFloor(p,a);
  if(uLook==30) return pines(p,a);
  if(uLook==31) return sunriseHill(p,a);
  if(uLook==32) return cloudscape(p);
  if(uLook==33) return cathedral(p,a,light);
  if(uLook==34) return fireworks(p);
  return village(p,a);
}
vec4 garland(vec2 p,float size,float turns,vec3 tint,float seed){
  float spacing=mix(.06,.17,size);
  float cell=floor(p.x/spacing+.5),t=TAU*turns;
  float sag=.055+.006*sin(t+seed);
  float halo=0.,core=0.,cap=0.,radius=spacing*.085;
  // A glow reaches past its own cell, so the neighbours count too.
  for(int i=-2;i<=2;i++){
    float at=cell+float(i),x=at*spacing,k=postHash(vec2(at+50.,seed));
    vec2 q=vec2(p.x-x,p.y-sag*cos(7.*x+seed))/radius;
    q=turn(-.07*sin(t+at*1.7))*q;
    float power=.82+.18*sin(t*(1.+floor(2.*k))+k*TAU);
    float d=length((q+vec2(0.,2.))*vec2(1.,.74));
    core=max(core,(1.-smoothstep(.62,1.,d))*power);
    halo+=power*(.42*exp(-.55*d)+.16*exp(-.16*d));
    cap=max(cap,(1.-smoothstep(.36,.5,abs(q.x)))*step(-1.1,q.y)*step(q.y,.1));
  }
  float hardware=max(lineMask(p.y-sag*cos(7.*p.x+seed),.001),cap)*(1.-core);
  vec3 glow=mix(tint,vec3(1.,.97,.9),.8*core);
  return vec4(mix(glow,vec3(.05,.05,.04),hardware),max(hardware*.9,min(1.,core+halo)));
}

vec4 baubles(vec2 p,float size,float turns,vec3 tint,float seed){
  float spacing=mix(.2,.56,size);
  float cell=floor(p.x/spacing+.5);
  vec2 k=hash22(vec2(cell+20.,seed+2.));
  float len=.06+.2*k.x;
  float r=spacing*(.12+.1*k.y);
  float swing=.03*sin(TAU*turns+cell*1.83+seed);
  vec2 q=vec2(p.x-(cell+(k.y-.5)*.3)*spacing,p.y-.155);
  q=turn(-swing)*q;
  float thread=lineMask(q.x,.0006)*step(-len,q.y)*.6;
  q.y+=len;
  q/=r;
  float aa=1.4/(r*uRes.y);
  float cap=(1.-smoothstep(.13,.13+aa,abs(q.x)))*step(.95,q.y)*step(q.y,1.14);
  float eye=lineMask(length(q-vec2(0.,1.2))-.07,.02);
  float d=length(q);
  float disk=1.-smoothstep(1.-aa,1.,d);
  vec3 n=vec3(q,sqrt(max(0.,1.-d*d)));
  vec3 l=normalize(vec3(-.55,.7,.6));
  // Plain glass: a dark room, one window and the warm glow of the scene below.
  vec3 view=reflect(vec3(0.,0.,-1.),n);
  float diffuse=max(0.,dot(n,l));
  vec3 shell=tint*(.1+.75*diffuse*diffuse+.2*smoothstep(.2,1.,-view.y));
  shell+=tint*pow(1.-n.z,2.5)*.55;
  float window=spot(turn(.75)*(q-vec2(-.4,.46))*vec2(.62,1.7),.2);
  shell+=mix(tint,vec3(1.,.97,.9),.8)*(.6*window+.35*pow(max(0.,dot(n,normalize(l+vec3(0.,0.,1.)))),24.));
  vec3 metal=vec3(.8,.6,.3)*(.5+.5*cos(q.x*9.+.6));
  float glow=.12*exp(-max(d-1.,0.)*2.6)*(1.-disk);
  float solid=max(disk,max(thread,max(cap,eye)));
  return vec4(solid>glow?mix(metal,shell,disk):tint,max(solid,glow));
}

float layerMask(int kind,vec2 p,float size,float turns,float seed){
  float a=turns*TAU;
  float cells=mix(17.,4.,size);
  if(kind==1) return min(1.,particles(p,turns,cells,1.,.62,.13,vec2(1.),seed));
  if(kind==2) return .8*particles(p,turns,cells*.8,0.,.34,.06,vec2(1.),seed);
  if(kind==4) return particles(p,turns,cells*1.5,0.,.36,.06,vec2(1.),seed);
  if(kind==5) return .55*particles(vec2(p.x+p.y*.16,p.y),turns,cells*1.1,3.,.6,.2,vec2(17.,.55),seed);
  if(kind==8) return min(1.,1.3*particles(p,turns,cells,-1.,.4,.06,vec2(1.,.75),seed));
  if(kind==16) return 1.2*pow(particles(p,turns*2.,cells*1.7,0.,.4,.08,vec2(1.),seed),1.5);
  if(kind==6){
    float n=drift(p*vec2(1.,2.1)*mix(2.4,.9,size)+seed,vec2(1.,.12),turns,seed,5);
    return smoothstep(-.35,.95,n)*mix(1.,.3,smoothstep(-.4,.35,p.y));
  }
  if(kind==7) return spot(p, .08+.72*size);
  if(kind==10 || kind==15){
    // Beams fan out from above the frame; rays leave the layer's own position.
    vec2 q=kind==10?p-vec2(0.,.75):p;
    float ang=kind==10?atan(q.x,-q.y)*2.6:atan(q.y,q.x);
    float s=.5+.2*sin(ang*7.+a)+.17*sin(ang*12.-a+seed)+.13*sin(ang*19.+2.*a);
    return pow(clamp(s,0.,1.),mix(6.,1.8,size))*exp(-length(q)*(kind==10?1.1:2.));
  }
  if(kind==11) return 1.-smoothstep(.05,.4+size,length(p*vec2(.55,1.)));
  if(kind==12) return exp(-abs(length(p)-size*.48)*55.);
  if(kind==13) return starLight(p,size*.4+.025);
  if(kind==14) return .5+.5*sin((p.x*mix(34.,5.,size)+seed)*4.+a);
  // Confetti and bubbles: one whole pattern height per loop, tumbling paper or thin-walled rings.
  float sum=0.;
  for(int j=0;j<2;j++){
    float fj=float(j),s=cells*(1.+fj*.7);
    vec2 q=p*s+fj*5.3;
    float period=ceil(s*1.3)+1.,column=floor(q.x);
    q.y+=period*(hash12(vec2(column,seed+fj*19.))+(kind==3?1.:-1.)*turns);
    vec2 id=vec2(column,mod(floor(q.y),period))+seed+fj*37.;
    vec2 k=hash22(id),m=hash22(id.yx+51.);
    if(m.x>.55) continue;
    vec2 d=fract(q)-.5-(k-.5)*.4-vec2(.1*sin(a*2.+k.x*TAU),0.);
    float aa=pixel()*s;
    if(kind==3){
      d=turn(a*(1.+floor(2.*k.x))+k.y*TAU)*d;
      vec2 box=vec2(.075,.12*(.12+.88*abs(sin(a*(2.+floor(3.*m.y))+k.x*9.))));
      vec2 e=1.-smoothstep(box-aa,box+aa,abs(d));
      sum=max(sum,e.x*e.y*(.55+.45*m.y));
    }else{
      float r=.06+.13*k.x,l=length(d);
      float wall=(1.-smoothstep(r-aa,r+aa,l))*(.08+.75*pow(min(l/r,1.),6.));
      sum=max(sum,wall+.8*spot(d-vec2(-.35,.4)*r,r*.17));
    }
  }
  return sum;
}
float audioBand(float location){
  float at=clamp(location,0.,1.)*7.;
  int i=int(floor(at));
  int j=min(i+1,7);
  return mix(params.bands[i/4][i%4],params.bands[j/4][j%4],smoothstep(0.,1.,fract(at)));
}

float audioShape(int kind,vec2 p,float size,float turns){
  float scale=.09+size*.46;
  float aa=1.35/uRes.y,a=TAU*turns;
  // A faint idle swell shows that the shape is alive before any sound arrives.
  float idle=.05+.02*sin(a);
  if(kind==19 || kind==22){
    float angle=fract(atan(p.x,p.y)/TAU+.5);
    float count=kind==19?120.:72.;
    float bin=floor(angle*count);
    float energy=max(audioBand(1.-abs((bin+.5)/count*2.-1.)),idle);
    energy*=.72+.28*sin(bin*2.39+a);
    float radius=scale*(.62+.05*audioBand(.03));
    float d=length(p)-radius;
    float across=(fract(angle*count)-.5)*TAU*(radius+max(d,0.))/count;
    float height=scale*.42*energy;
    if(kind==22){
      float sum=0.;
      for(int i=0;i<3;i++) sum+=spot(vec2(across,d-height*(float(i)+.4)*.62),(.003+.006*energy)*(1.-.22*float(i)));
      return min(1.,sum)+.2*exp(-abs(d)*40.)*energy;
    }
    float width=TAU*radius/count*.26;
    float bar=length(vec2(across,d-clamp(d,0.,height)))-width;
    return (1.-smoothstep(-aa,aa,bar))+.5*lineMask(d+.012,.0011)+.34*exp(-abs(d)*22.)*(.25+energy);
  }
  float half_=scale*1.6;
  float x=p.x/half_;
  if(abs(x)>=1.) return 0.;
  if(kind==20){
    // Bass in the middle, treble at both ends, with a faint reflection underneath.
    float count=30.,cell=(floor(abs(x)*count)+.5)/count;
    float energy=max(audioBand(cell),idle)*(.7+.3*sin(cell*61.+a));
    float width=half_/count;
    float across=(fract(abs(x)*count)-.5)*width;
    float h=scale*.85*energy*(1.-.45*cell);
    float up=length(vec2(across,p.y-clamp(p.y,0.,h)))-width*.27;
    float down=length(vec2(across,-p.y-clamp(-p.y,.02,.02+h*.45)))-width*.27;
    float mirrored=(1.-smoothstep(-aa,aa,down))*.22*exp(p.y*9.);
    return max(1.-smoothstep(-aa,aa,up),p.y<-.008?mirrored:0.)+.16*energy*exp(-abs(p.y)*9.)*(1.-abs(x));
  }
  float ends=pow(max(1.-x*x,0.),2.),sum=0.;
  for(int i=0;i<5;i++){
    float fi=float(i);
    float energy=max(audioBand(.08+.2*fi),idle);
    float wave=sin(x*(3.2+1.7*fi)+a*(i%2==0?1.:-1.)+fi*1.3)+.35*sin(x*(8.+3.*fi)-a+fi);
    float d=abs(p.y-wave*energy*scale*.5*ends);
    sum+=(lineMask(d,.0014)+.3*exp(-d*60.))*(1.-.15*fi)*(.25+.75*ends);
  }
  return min(sum,1.);
}

vec3 lookAurora(vec2 p){
  float a=loopAngle();
  vec3 col=mix(uBg,uC0,.35*smoothstep(.6,-.5,p.y));
  col+=uC3*stars(p,4.)*.45*smoothstep(-.3,.3,p.y);
  for(int k=0;k<4;k++){
    float fk=float(k),near=fk/3.;
    // Each curtain hangs from a line that folds along x; rays run up from its bright lower hem.
    float x=p.x*(1.05-.3*near)+fk*2.7+uSeed;
    vec2 sway=.35*uMotion*vec2(cos(a+fk*1.9),sin(a+fk*1.9));
    float fold=snoise(vec3(x*.85+sway.x,fk*3.1,sway.y));
    float fine=snoise(vec3(x*2.1-sway.y,fk*5.3+7.,sway.x));
    float hem=.2-.17*fk+uWarp*(.2*fold+.05*fine);
    float d=p.y-hem;
    float bunch=x*5.+fold*4.5+fine*1.6;
    float rays=.5+.5*snoise(vec3(bunch*(.6+uP2),fk*9.,sway.x*1.3));
    float hair=.5+.5*snoise(vec3(bunch*(3.+6.*uP2)+d*.6,fk*4.,sway.y*1.6));
    float tall=mix(.12,.5,uP1)*(.55+.9*rays);
    float light=exp(-max(d,0.)/tall)*smoothstep(-.03-.07*uSoftness,.02,d);
    light*=(.35+.65*rays)*mix(.72+.28*hair,1.,clamp(d*2.,0.,1.));
    light*=.45+.55*smoothstep(-.7,.6,snoise(vec3(x*.6+4.,fk,sway.x*.8)));
    float h=clamp(d/(tall*2.2),0.,1.);
    vec3 tint=mix(mix(uC3,uC2,.75),uC1,smoothstep(0.,1.,h));
    col+=tint*light*uIntensity*(.78-.1*fk);
    col+=uC3*light*exp(-abs(d)*26.)*.16*uIntensity;
  }
  return col;
}

// Smooth folded liquid: a few rounds of sine warping never break up into marbling.
vec2 liquid(vec2 p){
  float a=loopAngle();
  vec2 q=p*2.3+uSeed*vec2(1.7,.9);
  float amount=.35+uWarp*.75;
  for(int i=1;i<5;i++){
    float k=float(i);
    float turnBy=a+k*2.1+uSeed;
    q+=amount/k*vec2(sin(k*1.25*q.y+k*1.3+.55*uMotion*sin(turnBy)),cos(k*1.1*q.x+k*2.2+.55*uMotion*cos(turnBy)));
  }
  return q;
}
float liquidHeight(vec2 p,float folds){
  vec2 q=liquid(p);
  return sin(q.x*folds+q.y*.7)+.35*sin(q.y*folds*1.4-q.x);
}
vec3 lookFlow(vec2 p){
  float folds=.55+1.3*uP2,e=.004;
  float h=liquidHeight(p,folds);
  vec2 g=vec2(liquidHeight(p+vec2(e,0.),folds)-h,liquidHeight(p+vec2(0.,e),folds)-h)/e;
  vec3 n=normalize(vec3(-g*mix(.16,.05,uSoftness),1.));
  vec3 l=normalize(vec3(-.45,.7,.6));
  vec2 q=liquid(p*.5+3.);
  float tone=.5+.5*sin(q.x*.9+q.y*.6);
  float lit=max(dot(n,l),0.);
  float v=clamp(.08+.5*tone+.28*(h/1.35),0.,1.);
  vec3 col=ramp(v*.95)*(.35+1.75*lit*lit);
  float gloss=pow(max(dot(n,normalize(l+vec3(0.,0.,1.))),0.),mix(70.,14.,uSoftness));
  col+=mix(uC2,uC3,.7)*gloss*uP1*.5;
  col+=uC1*pow(1.-n.z,2.)*.5;
  return mix(uBg,col,clamp(uIntensity,0.,1.5));
}

vec3 lookMesh(vec2 p){
  float a=loopAngle(),r=R();
  vec2 w=p+uWarp*.3*vec2(snoise(vec3(p*.7,uSeed+.35*r*sin(a))),snoise(vec3(p*.7+7.,uSeed+.35*r*cos(a))));
  vec3 col=mix(uBg,uC0,.75);
  float wide=uRes.x/uRes.y*.5;
  // Layered from the darkest to the lightest colour, so neighbours blend without turning grey.
  for(int i=0;i<6;i++){
    float fi=float(i);
    vec2 h=hash22(vec2(fi+1.,uSeed+9.));
    float turnBy=(i%2==0?a:-a)+h.x*TAU;
    vec2 c=vec2(wide*(2.*fract(fi*.382+.12+h.y*.1)-1.),.95*(h.x-.5))+uMotion*vec2(.3*cos(turnBy),.2*sin(turnBy));
    float size=mix(.56,.36,uP1)*(i>3?.55:1.)*(.8+.4*h.y);
    float d=length((w-c)*vec2(.8,1.));
    vec3 tint=i<2?uC1:i==2?mix(uC1,uC2,.5):i==3?uC2:i==4?uC0:mix(uC2,uC3,.35);
    col=mix(col,tint,exp(-pow(d/size,2.+uP1*2.))*(i>3?.7:.85));
  }
  col=mix(col,uBg,uP2*smoothstep(.25,1.15,length(p)));
  return col*uIntensity;
}

vec3 lookRays(vec2 p){
  float a=loopAngle();
  vec2 c=vec2(0.,mix(-.2,.75,uP2));
  vec2 d=p-c;
  float dist=length(d);
  vec2 dir=d/max(dist,1e-4);
  vec2 way=.45*uMotion*vec2(cos(a),sin(a));
  float broad=snoise(vec3(dir*(1.8+2.*uWarp),uSeed+way.x));
  float mid=snoise(vec3(dir*(5.+4.*uWarp),uSeed+3.+way.y));
  float fine=snoise(vec3(dir*(15.+9.*uWarp),uSeed+7.+way.x*1.4));
  float rays=clamp(.42+.42*broad+.26*mid+.13*fine,0.,1.);
  rays=pow(rays,mix(2.6,1.1,uSoftness));
  float fall=exp(-dist*mix(2.6,1.,clamp(uIntensity*.6,0.,1.)));
  float dust=.86+.14*drift(p*2.2,vec2(.3,.2)*uMotion,uPhase*uCycles,2.,3);
  vec3 col=uBg+uC0*.6*exp(-dist*1.2);
  col+=ramp(.92-.55*clamp(dist*.8,0.,1.))*rays*fall*dust*uIntensity*1.5;
  col+=uC3*exp(-dist*7.)*.7*uIntensity;
  float ring=exp(-pow((dist-uP1*.6)*mix(26.,7.,uSoftness),2.))*step(.02,uP1);
  return col+ramp(.8)*ring*.3*uIntensity;
}

vec3 lookBokeh(vec2 p){
  float a=loopAngle(),turns=uPhase*uCycles;
  float wide=.5*uRes.x/uRes.y/max(uScale,.05);
  vec3 col=mix(uBg,uC0,.55*smoothstep(.75,-.6,p.y+.25*snoise(vec3(p*.7,uSeed))));
  int total=6+int(uWarp*34.);
  for(int i=0;i<40;i++){
    if(i>=total) break;
    float fi=float(i);
    vec2 h=hash22(vec2(fi+1.,uSeed+3.)),k=hash22(vec2(fi+71.,uSeed+5.));
    // The largest discs are the furthest out of focus: faint and slow.
    float big=k.x*k.x;
    float radius=mix(.018,.13,big)*mix(.5,1.7,uP1);
    float reach=.5/max(uScale,.05)+radius*1.3;
    float y=mix(-reach,reach,fract(h.y+turns));
    float x=(2.*fract(fi*.618+h.x*.35)-1.)*(wide+.05)+.035*uMotion*sin(a+h.x*TAU);
    float d=length(p-vec2(x,y))/radius;
    float edge=.05+.75*uSoftness*(.4+.6*big);
    float disc=1.-smoothstep(1.-edge,1.+edge*.25,d);
    float rim=smoothstep(.62,.95,d)*disc;
    float glow=.7+.3*sin(a*(1.+floor(2.*k.y))+h.x*TAU);
    glow*=smoothstep(0.,.18,fract(h.y+turns))*smoothstep(1.,.82,fract(h.y+turns));
    col+=ramp(.38+.55*k.y)*(disc*.75+rim*.7*uP2)*glow*mix(.75,.2,sqrt(big))*uIntensity;
  }
  return col;
}

vec3 lookOrb(vec2 p){
  float a=loopAngle(),rad=mix(.15,.48,uP1);
  vec2 s=p/rad;
  s*=1.+.05*uWarp*snoise(vec3(s*.8,.4*uMotion*sin(a)));
  float d=length(s);
  vec3 col=uBg+uC0*.5*exp(-d*.55);
  col+=mix(uC1,uC2,.6)*exp(-max(d-1.,0.)*mix(5.,1.4,uP2))*.55*uIntensity*smoothstep(.9,1.02,d);
  float body=1.-smoothstep(1.-mix(.012,.3,uSoftness),1.+pixel()/rad,d);
  vec3 n=vec3(s,sqrt(max(1.-d*d,0.)));
  vec2 way=.5*uMotion*vec2(cos(a),sin(a));
  float swirl=snoise(vec3(n.xy*.7+way*.5+.35*snoise(vec3(n.xy*.8-way*.5,uSeed)),n.z*.5+uSeed));
  vec3 l=normalize(vec3(-.5+.35*uMotion*cos(a),.65,.55));
  float lit=.5+.5*dot(n,l);
  vec3 inside=ramp(clamp(.12+.62*lit*lit+.24*swirl,0.,1.));
  inside+=mix(uC2,uC3,.6)*pow(1.-n.z,2.6)*.75;
  inside+=uC3*pow(max(dot(n,normalize(l+vec3(0.,0.,.8))),0.),34.)*.28;
  return mix(col,inside,body*clamp(uIntensity,0.,1.));
}

// 9 Bands: nested arcs of light, each with its own bright side slowly turning.
vec3 lookBands(vec2 p){
  float a=loopAngle(),d=length(p),ang=atan(p.y,p.x);
  vec3 col=uBg+uC0*.6*exp(-d*2.2);
  float first=mix(.12,.36,uP1);
  int count=2+int(uP2*9.99);
  for(int i=0;i<12;i++){
    if(i>=count) break;
    float fi=float(i),k=hash12(vec2(fi+2.,uSeed+4.));
    float radius=first*(1.+fi*.36);
    float direction=i%2==0?1.:-1.;
    float side=.5+.5*cos(ang-direction*a-k*TAU+uWarp*.8*sin(ang*2.+k*9.));
    side=mix(.07,1.,pow(side,3.));
    float width=mix(.0025,.012,uSoftness)*(1.+.25*fi);
    float gap=d-radius;
    float line=exp(-pow(gap/width,2.));
    // Light spills to the inside only, which gives each arc a crisp outer edge.
    float spill=exp(-abs(gap)/(.05+.04*fi))*(gap<0.?1.:.22);
    float dim=1./(1.+.16*fi);
    col+=(mix(uC2,uC3,side)*line*1.05+ramp(.34+.4*side)*spill*.5)*side*dim*uIntensity;
  }
  return col;
}

// 10 Vortex: silky streaks of light drawn into a turning centre.
vec3 lookVortex(vec2 p){
  float a=loopAngle(),d=length(p)+1e-4;
  float twist=mix(.8,3.4,uP2);
  float ang=atan(p.y,p.x)+twist*log(d+.03)-a;
  float arms=1.+floor(uP1*3.99);
  vec2 dir=vec2(cos(ang),sin(ang));
  float broad=snoise(vec3(dir*(.7+.35*arms),log(d+.06)*.55+uSeed));
  float mid=snoise(vec3(dir*(2.2+arms),log(d+.06)*.9+uSeed+5.));
  float fine=snoise(vec3(dir*(8.+3.*arms),log(d+.06)*1.3+uSeed+9.));
  float s=clamp(.4+.55*broad+.28*mid+.14*fine*(1.+uWarp),0.,1.3);
  s=pow(s,mix(2.6,1.2,uSoftness));
  float fall=exp(-d*mix(3.4,1.5,clamp(uIntensity*.6,0.,1.)));
  vec3 col=uBg+uC0*.5*exp(-d*1.6);
  col+=ramp(clamp(.18+.62*s*fall+.35*exp(-d*5.),0.,1.))*s*fall*uIntensity*1.5;
  return col+uC3*exp(-d*11.)*.55*uIntensity;
}

// 11 Sphere: a rotating globe made of evenly spread points of light.
vec3 lookSphere(vec2 p){
  float size=.34,d=length(p)/size;
  float a=loopAngle();
  vec3 col=uBg+mix(uC0,uC1,.35)*exp(-abs(d-.9)*2.4)*.45*uIntensity;
  float rim=exp(-abs(d-1.)*22.)*.3+exp(-max(d-1.,0.)*5.)*.14*step(1.,d);
  col+=ramp(.62)*rim*uIntensity*(.5+.5*(p.x*-.6+p.y)/size);
  if(d>=1.) return col;
  float z=sqrt(1.-d*d),rows=floor(mix(14.,44.,uP1)),dotSize=mix(.16,.42,uP2);
  float tilt=.35+uWarp*.3;
  for(int side=0;side<2;side++){
    vec3 n=vec3(p/size,side==0?z:-z);
    n.yz=turn(tilt)*n.yz;
    vec4 tile=mirrorTile(n,rows,uPhase*uCycles);
    float k=postHash(vec2(tile.z,3.));
    float grow=.75+.45*sin(a*(1.+floor(2.*k))+k*TAU);
    float r=length(tile.xy),aa=rows*pixel()/size*.55/max(z,.15)+.04*uSoftness;
    float dots=1.-smoothstep(dotSize*grow-aa,dotSize*grow+aa,r);
    dots*=1.-smoothstep(.25,.7,aa);
    float shade=side==0?.35+.65*clamp(.4+dot(vec3(p/size,z),vec3(-.4,.6,.5)),0.,1.):.14;
    col+=ramp(.42+.5*k*k)*dots*shade*uIntensity;
  }
  return col;
}

// 12 Pools: sunlight focused through moving water.
vec3 lookPools(vec2 p){
  float a=loopAngle();
  vec2 way=.3*uMotion*vec2(cos(a),sin(a));
  // Bright threads run where two slowly moving wave patterns cross zero.
  vec2 q=p*1.5+.45*vec2(snoise(vec3(p*1.1+way,uSeed)),snoise(vec3(p*1.1-way.yx+6.,uSeed)))*(.5+uWarp);
  float first=abs(snoise(vec3(q*1.25+way,uSeed+way.y)));
  float second=abs(snoise(vec3(q*2.3-way.yx+3.,uSeed+4.+way.x)));
  float sharp=mix(26.,7.,uSoftness);
  float web=(exp(-first*sharp*.7)+.6*exp(-second*sharp)+1.4*exp(-(first+second)*sharp*.45))*mix(.4,1.,uP1);
  float depth=.5+.5*snoise(vec3(p*.8+uSeed,.35*sin(a)));
  vec3 col=mix(uBg,uC0,.55+.45*depth)+uC1*(.22+.3*uP2)*smoothstep(-.7,.7,p.y+depth*.3);
  col+=ramp(.5+.42*clamp(web,0.,1.))*web*(.35+.75*depth)*uIntensity;
  return col;
}

// 13 Beams: shafts of light falling diagonally through haze.
vec3 lookBeams(vec2 p){
  float a=loopAngle();
  vec2 q=turn(-.62)*(p-vec2(-.25,.5));
  float ang=q.x/(1.6-q.y);
  float count=5.+floor(uP1*6.99);
  vec3 col=mix(uBg,uC0,.5*smoothstep(-.8,.6,p.y));
  float haze=.7+.3*drift(p*1.6,vec2(.35,.1)*uMotion,uPhase*uCycles,uSeed,4);
  for(int i=0;i<12;i++){
    float fi=float(i);
    if(fi>=count) break;
    vec2 h=hash22(vec2(fi+4.,uSeed+2.));
    float at=mix(-.95,.95,(fi+.25+.5*h.x)/count)+.035*uMotion*sin(a+h.y*TAU);
    float width=mix(.05,.17,h.y)*(4.5/(2.5+count*.5));
    float x=(ang-at)/width;
    float soft=.04+.5*uSoftness;
    // Crisp on one side, fading on the other, as light past an edge.
    float beam=smoothstep(-soft*.4,soft*.25,x)*exp(-max(x,0.)*1.7);
    float power=.6+.4*sin(a*(1.+floor(2.*h.x))+h.y*TAU);
    float reach=exp(-max(-q.y+.1,0.)/mix(.3,1.5,uP2));
    col+=ramp(.5+.4*h.x)*beam*power*reach*haze*1.7*uIntensity;
  }
  return col+uC2*.22*spot(p-vec2(-.6,.6),.8)*uIntensity;
}

// 14 Chrome: liquid metal under a few studio softboxes.
vec3 lookChrome(vec2 p){
  float e=.004,h=liquidHeight(p*.62,1.5);
  vec2 g=vec2(liquidHeight((p+vec2(e,0.))*.62,1.5)-h,liquidHeight((p+vec2(0.,e))*.62,1.5)-h)/e;
  vec3 n=normalize(vec3(-g*mix(.62,.2,uSoftness),1.));
  vec3 r=reflect(vec3(0.,0.,-1.),n);
  float soft=.05+.35*uSoftness;
  float sky=smoothstep(-.5,.9,r.y);
  float top=smoothstep(.42-soft,.42+soft,r.y)*(1.-smoothstep(.86-soft,.86+soft,r.y));
  float side=smoothstep(.5-soft,.5+soft,-r.x)*(1.-smoothstep(.8-soft,.8+soft,-r.x));
  float low=smoothstep(.55-soft,.55+soft,-r.y)*(1.-smoothstep(.75-soft,.75+soft,-r.y));
  vec3 col=ramp(.14+.62*sky*sky)*(.4+.75*sky);
  col+=mix(uC2,uC3,.75)*top*mix(.35,1.1,uP1)+uC2*side*.45*uP1+uC1*low*.6;
  col+=ramp(.5+.5*sin(r.x*3.+r.y*4.+h))*uP2*.22*(1.-n.z);
  return mix(uBg,col,clamp(uIntensity,0.,1.));
}

// 15 Horizon: first light along the curve of a planet.
vec3 lookHorizon(vec2 p){
  float a=loopAngle();
  float y0=mix(-.42,.12,uP1),radius=1.9;
  float d=length(p-vec2(0.,y0-radius))-radius;
  float along=exp(-p.x*p.x*mix(3.2,.8,uSoftness));
  float breathe=1.+.07*uMotion*sin(a);
  vec3 col=uBg+uC3*stars(p,3.)*.5*smoothstep(.02,.4,d);
  float up=max(d,0.),reach=mix(.05,.3,uP2)*(.55+.6*along)*breathe;
  col+=ramp(.2+.5*exp(-up/reach)*along)*exp(-up/reach)*(.25+.95*along)*uIntensity;
  col+=uC1*exp(-up/(reach*3.))*.3*along*uIntensity;
  col+=mix(uC2,uC3,along)*exp(-pow(d/mix(.004,.012,uSoftness),2.))*(.18+.95*along)*uIntensity;
  // Below the limb the ground only catches a thin band of that light.
  vec3 ground=uBg*.45+ramp(.55)*exp(d/.035)*(.1+.6*along)*uIntensity;
  float land=octaves(vec2(p.x*2.6,p.y*7.)+uSeed+uMotion*.06*sin(a),2.,4);
  ground*=.75+.35*land;
  return mix(col,ground,below(0.,d));
}

// 16 Wave: translucent sheets of light folding over each other.
vec3 lightWave(vec2 p){
  float a=loopAngle();
  vec3 col=mix(uBg,uC0,.5*smoothstep(-.7,.5,p.y));
  int count=3+int(uP2*5.99);
  for(int i=0;i<9;i++){
    if(i>=count) break;
    float fi=float(i),k=fi/float(count-1);
    float way=i%2==0?1.:-1.;
    float x=p.x*(.8+.7*k)+fi*1.9+uSeed;
    float swing=sin(x*1.7+way*uMotion*.9*sin(a+fi)+fi)+.45*sin(x*3.1-.7*uMotion*cos(a+fi*1.7)+fi*2.);
    float y=mix(.3,-.34,k)+swing*(.05+.15*uWarp)*(.6+uP1);
    float d=p.y-y;
    float fill=exp(-max(-d,0.)*mix(9.,3.4,uSoftness))*step(d,0.);
    float edge=exp(-abs(d)/mix(.002,.009,uSoftness))+.35*exp(-abs(d)*26.);
    float shine=.45+.55*sin(x*2.3+a*way+fi*2.4);
    shine=mix(.18,1.,shine*shine);
    col+=ramp(.3+.5*k)*fill*(.28+.5*shine)*uIntensity*.9;
    col+=mix(uC2,uC3,.6)*edge*shine*.55*uIntensity;
  }
  return col;
}
// 17 Ripple: drops falling on still, dark water.
float rippleHeight(vec2 p){
  float h=0.,turns=uPhase*uCycles;
  float wide=.5*uRes.x/uRes.y/max(uScale,.05);
  for(int i=0;i<9;i++){
    float fi=float(i),clock=turns+fi/9.;
    float t=fract(clock),shot=mod(floor(clock),uCycles);
    vec2 k=hash22(vec2(fi*5.+shot*13.+1.,uSeed+6.));
    vec2 at=mix((2.*k-1.)*vec2(wide,.5),vec2(0.),uP2);
    float d=length((p-at)*vec2(1.,1.35));
    float front=t*1.25*max(uMotion,.25);
    float x=d-front;
    float packet=exp(-pow(x/(.09+.12*t),2.))*pow(1.-t,1.5)*smoothstep(0.,.05,t);
    h+=sin(x*mix(38.,95.,uP1))*packet/(1.+4.*d);
  }
  return h;
}
vec3 ripples(vec2 p){
  float e=.003,a=loopAngle();
  float h=rippleHeight(p);
  vec2 g=vec2(rippleHeight(p+vec2(e,0.))-h,rippleHeight(p+vec2(0.,e))-h)/e*.026;
  g+=(.035+.09*uWarp)*vec2(snoise(vec3(p*1.7,.5*uMotion*sin(a))),snoise(vec3(p*1.7+8.,.5*uMotion*cos(a))));
  vec2 seen=p+g*1.3;
  float glow=exp(-dot(seen-vec2(.1,.42),seen-vec2(.1,.42))*2.3);
  vec3 col=mix(uBg,uC0,.7)+ramp(.25+.4*glow)*glow*.75*uIntensity;
  float glint=clamp(dot(g,normalize(vec2(-.4,.9))),0.,1.);
  col+=mix(uC2,uC3,.6)*pow(glint,1.4)*(.5+1.6*glow)*uIntensity;
  col*=1.-.55*clamp(-g.y*1.4,0.,1.);
  return col;
}
// 18 Grid: a wall of small lamps with slow swells of light running through it.
vec3 lampWall(vec2 p){
  float a=loopAngle();
  float cell=mix(.026,.075,uP1);
  vec2 q=p/cell,id=floor(q)+.5,c=id*cell;
  vec2 way=.55*uMotion*vec2(cos(a),sin(a));
  float broad=snoise(vec3(c*1.05+way*.4,uSeed+way.y));
  float swell=.5+.5*sin(c.x*2.4+c.y*3.6+broad*2.6+a+uSeed);
  float level=mix(swell,.5+.5*broad,uP2);
  level=clamp(level+.12*(hash12(id+uSeed)-.5)*(1.+uWarp),0.,1.);
  float d=length(q-id);
  float aa=pixel()/cell;
  float radius=.13+.23*level;
  float lamp=1.-smoothstep(radius-aa-.12*uSoftness,radius+aa,d);
  vec3 tint=ramp(.12+.66*level);
  vec3 col=uBg+tint*level*level*.16*uIntensity;
  col+=tint*exp(-d*d*9.)*level*level*.5*uIntensity;
  return col+tint*lamp*(.08+.95*level*level)*uIntensity;
}
vec3 lookOrbit(vec2 p){
  if(uLook==16) return lightWave(p);
  if(uLook==17) return ripples(p);
  return lampWall(p);
}

vec3 composeLayers(vec3 col,vec2 p){
  for(int i=0;i<int(params.studio.w);i++){
    vec4 fx=params.layers[3*i];
    if(fx.y<=0.) continue;
    vec4 pos=params.layers[3*i+1];
    vec3 tint=params.layers[3*i+2].rgb;
    vec2 local=p-stagePoint(pos.xy);
    float seed=float(i)*17.+uSeed;
    float alpha;
    if(fx.x==23.){
      if(tint.y<=0.)continue;
      float aspect=tint.x*tint.z/tint.y;
      vec2 uv=local*vec2(1./aspect,-1.)/max(.02,fx.z*2.)+.5;
      if(any(lessThan(uv,vec2(0.))) || any(greaterThan(uv,vec2(1.))))continue;
      vec4 texel=textureLod(sampler2DArray(mediaTexture,mediaSampler),vec3(uv*tint.xy,pos.w),0.);
      tint=texel.rgb;
      alpha=texel.a;
    }else if(fx.x>=19.){
      alpha=audioShape(int(fx.x),local,fx.z,uPhase*fx.w);
      tint=mix(uC2,tint,clamp(alpha,0.,1.));
    }else if(fx.x==17. || fx.x==18.){
      vec4 ornament;
      if(fx.x==17.) ornament=baubles(local,fx.z,uPhase*fx.w,tint,seed);
      else ornament=garland(local,fx.z,uPhase*fx.w,tint,seed);
      tint=ornament.rgb;
      alpha=ornament.a;
    }else{
      alpha=layerMask(int(fx.x),local,fx.z,uPhase*fx.w,seed);
    }
    vec3 blended=tint;
    if(pos.z==1.) blended=col+tint;
    if(pos.z==2.) blended=1.-(1.-col)*(1.-tint);
    if(pos.z==3.) blended=col*tint;
    col=mix(col,blended,clamp(fx.y*alpha,0.,1.));
  }
  return col;
}

vec3 look(vec2 p){
  // global transform: rotate, then scale
  float ca = cos(uAngle), sa = sin(uAngle);
  p = (mat2(ca, sa, -sa, ca) * p) / max(uScale, 0.05);
  if (uLook == 0) return lookAurora(p);
  if (uLook == 1) return lookFlow(p);
  if (uLook == 2) return lookMesh(p);
  if (uLook == 3) return lookRays(p);
  if (uLook == 4) return lookLines(p);
  if (uLook == 5) return lookBokeh(p);
  if (uLook == 6) return lookSmoke(p);
  if (uLook == 7) return lookOrb(p);
  if (uLook == 8) return lookCross(p);
  if (uLook == 9) return lookBands(p);
  if (uLook == 10) return lookVortex(p);
  if (uLook == 11) return lookSphere(p);
  if (uLook == 12) return lookPools(p);
  if (uLook == 13) return lookBeams(p);
  if (uLook == 14) return lookChrome(p);
  if (uLook == 15) return lookHorizon(p);
  if(uLook>=19) return studioLook(p)*uIntensity;
  return lookOrbit(p);
}

// -------------------------------------------------------------- finishes ---

// Every finish is written as "take n samples of the look, then combine them".
// There is exactly ONE call to look() below, inside a loop whose length comes
// from a uniform, so the compiled shader stays small no matter how many looks
// and finishes exist (each call site would otherwise inline every look).
vec3 finish(vec2 p){
  float amt = uFinishAmt;
  float cell = mix(0.012, 0.12, uFinishSize);
  int n = 1;
  if (uFinish == 2 || uFinish == 3 || uFinish == 9) n = 2;
  else if (uFinish == 4) n = 3;
  else if (uFinish == 7 || uFinish == 8) n = 9;

  // per-finish values shared by the sampling loop and the combine step
  float u = 0.0;
  vec2 htCenter = p, htCell = vec2(0.0);
  vec2 mosaicCenter = p, mosaicF = vec2(0.0);
  vec2 prismOff = vec2(0.0);
  vec2 mirrorQ = p;
  float wave = 0.0;
  float blurRad = 0.0;
  float edge = 1.0;
  vec2 panelOff = vec2(0.0);

  if (uFinish == 1){ u = fract(p.x / cell); }
  else if (uFinish == 2){
    mat2 rot = mat2(0.7071, 0.7071, -0.7071, 0.7071);
    vec2 gr = rot * (p / cell);
    htCell = fract(gr) - 0.5;
    htCenter = transpose(rot) * (floor(gr) + 0.5) * cell;
  }
  else if (uFinish == 3){ mosaicCenter = (floor(p / cell) + 0.5) * cell; mosaicF = fract(p / cell); }
  else if (uFinish == 4){ prismOff = normalize(p + 1e-4) * amt * 0.03 * (0.3 + length(p)); }
  else if (uFinish == 5){
    float d = length(p);
    wave = sin(d * mix(20.0, 70.0, 1.0 - uFinishSize) - loopAngle() * 2.0);
  }
  else if (uFinish == 6){ u = fract(p.y / (cell * 0.6)); }
  else if (uFinish == 7){ blurRad = amt * mix(0.015, 0.08, uFinishSize); }
  else if (uFinish == 8){ blurRad = mix(0.03, 0.12, uFinishSize); }
  else if (uFinish == 9){ mirrorQ = vec2(abs(p.x), uFinishSize >= 0.5 ? abs(p.y) : p.y); }
  else if (uFinish == 10){
    float w = mix(0.08, 0.4, uFinishSize);
    float id = floor(p.x / w);
    float uu = fract(p.x / w);
    panelOff = (vec2(hash12(vec2(id, 3.1)), hash12(vec2(id, 7.7))) - 0.5) * amt * vec2(0.08, 0.35);
    edge = smoothstep(0.0, 0.04, uu) * (1.0 - smoothstep(0.96, 1.0, uu));
  }

  vec3 first = vec3(0.0), rest = vec3(0.0);
  for (int i = 0; i < n; i++){
    float fi = float(i);
    vec2 q = p;
    vec3 w = vec3(1.0);
    if (uFinish == 1) q = p + vec2((u - 0.5) * cell * 2.5 * amt, 0.0);
    else if (uFinish == 2) q = i == 0 ? htCenter : p;
    else if (uFinish == 3) q = i == 0 ? mosaicCenter : p;
    else if (uFinish == 4){
      q = i == 0 ? p + prismOff : (i == 1 ? p : p - prismOff);
      w = i == 0 ? vec3(1.0, 0.0, 0.0) : (i == 1 ? vec3(0.0, 1.0, 0.0) : vec3(0.0, 0.0, 1.0));
    }
    else if (uFinish == 5){ float d = length(p); q = p + (p / max(d, 1e-3)) * wave * amt * 0.012; }
    else if (uFinish == 6) q = p + vec2(0.0, (u - 0.5) * cell * 1.2 * amt);
    else if (uFinish == 7){
      float a = fi * 2.39996;
      q = p + sqrt((fi + 0.5) / 9.0) * blurRad * vec2(cos(a), sin(a));
    }
    else if (uFinish == 8 && i > 0){
      float k = fi - 1.0;
      float a = k * 2.39996;
      q = p + sqrt((k + 0.5) / 8.0) * blurRad * vec2(cos(a), sin(a));
    }
    else if (uFinish == 9) q = i == 0 ? p : mirrorQ;
    else if (uFinish == 10) q = p + panelOff;

    vec3 c = look(q) * w;
    if (i == 0) first = c; else rest += c;
  }

  if (uFinish == 1){                       // Reeded glass (vertical flutes)
    float shade = 0.85 + 0.25 * sin(u * 3.14159) - 0.1 * smoothstep(0.92, 1.0, u);
    return first * mix(1.0, shade, min(amt * 2.0, 1.0));
  }
  if (uFinish == 2){                       // Halftone dots
    vec3 c = first;
    float lum = dot(c, vec3(0.299, 0.587, 0.114));
    float d = length(htCell);
    float dotR = sqrt(clamp(lum * 1.15, 0.0, 1.0)) * 0.62;
    float m = (1.0 - smoothstep(dotR - 0.04, dotR + 0.04, d));
    vec3 ht = mix(uBg * 0.6, c * 1.15, m);
    return mix(rest, ht, amt);
  }
  if (uFinish == 3){                       // Mosaic tiles
    if (amt <= 0.0) return rest;
    vec2 f = mosaicF;
    float e = min(min(f.x, 1.0 - f.x), min(f.y, 1.0 - f.y));
    float bevel = smoothstep(0.0, 0.12, e);
    vec3 c = first * (0.75 + 0.25 * bevel + 0.08 * (f.x - f.y));
    return c * amt + rest * (1.0 - amt);
  }
  if (uFinish == 4) return first + rest;   // Prism / chromatic split
  if (uFinish == 5) return first + wave * amt * 0.04;   // Water ripples
  if (uFinish == 6) return first * mix(1.0, 0.8 + 0.3 * sin(u * 3.14159), amt);   // Blinds
  if (uFinish == 7) return (first + rest) / 9.0;        // Frosted glass
  if (uFinish == 8){                       // Bloom: glow around the bright parts
    vec3 hi = max(rest / 8.0 - 0.5, 0.0);
    return first + hi * amt;
  }
  if (uFinish == 9) return mix(first, rest, amt);       // Mirror
  if (uFinish == 10) return first * mix(1.0, 0.82 + 0.18 * edge, amt);   // Panels
  return first;
}

// ------------------------------------------------------------------ post ---

void main(){
  vec2 frag = vec2(gl_FragCoord.x, uRes.y - gl_FragCoord.y);
  vec2 p = (frag - 0.5 * uRes) / uRes.y;
  vec3 col = composeLayers(finish(p),p);
  if (uRaw == 1){ outColor = vec4(max(col, 0.0), 1.0); return; }
  outColor = vec4(postProcess(col, frag, p), 1.0);
}
#endif
