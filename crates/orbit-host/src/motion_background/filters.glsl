// The filters of a background. Appended to scene.glsl; each pass reads the picture so far.
layout(location=1) flat in uint filterIndex;
layout(set=0,binding=1) uniform texture2D pictureTexture;
layout(set=0,binding=2) uniform sampler pictureSampler;

float ratio(){ return uRes.x/uRes.y; }
vec3 src(vec2 p){
  // Outside the frame the picture continues mirrored.
  vec2 uv=1.-abs(1.-mod(vec2(p.x/ratio()+.5,.5-p.y),2.));
  return textureLod(sampler2D(pictureTexture,pictureSampler),uv,0.).rgb;
}
float luma(vec3 c){ return dot(c,vec3(.299,.587,.114)); }
float px(){ return 1./uRes.y; }
vec3 disc(vec2 p,float radius,int taps){
  vec3 sum=vec3(0.);
  for(int i=0;i<taps;i++){
    float a=float(i)*2.39996;
    sum+=src(p+sqrt((float(i)+.5)/float(taps))*radius*vec2(cos(a),sin(a)));
  }
  return sum/float(taps);
}
// The edges of a coarse grid stay sharp at every resolution.
float band(float edge,float v,float w){ return smoothstep(edge-w,edge+w,v); }

vec3 filtered(int kind,vec2 p,float amt,float size){
  float cell=mix(.012,.12,size),a=loopAngle();
  vec2 frame=vec2(.5*ratio(),.5);
  if(kind==1){ // fluted glass
    float u=fract(p.x/cell),shade=.85+.25*sin(u*3.14159)-.1*smoothstep(.92,1.,u);
    return src(p+vec2((u-.5)*cell*2.5*amt,0.))*mix(1.,shade,min(amt*2.,1.));
  }
  if(kind==2){ // halftone
    mat2 rot=mat2(.7071,.7071,-.7071,.7071);
    vec2 gr=rot*(p/cell),center=transpose(rot)*(floor(gr)+.5)*cell;
    vec3 c=src(center); float r=sqrt(clamp(luma(c)*1.15,0.,1.))*.62,w=max(.04,px()/cell);
    return mix(src(p),mix(uBg*.6,c*1.15,1.-band(r,length(fract(gr)-.5),w)),amt);
  }
  if(kind==3){ // mosaic
    vec2 f=fract(p/cell); float e=min(min(f.x,1.-f.x),min(f.y,1.-f.y));
    return mix(src(p),src((floor(p/cell)+.5)*cell)*(.75+.25*smoothstep(0.,.12,e)+.08*(f.x-f.y)),amt);
  }
  if(kind==4){ // prism
    vec2 off=normalize(p+1e-4)*amt*mix(.01,.06,size)*(.3+length(p));
    return vec3(src(p+off).r,src(p).g,src(p-off).b);
  }
  if(kind==5){ // ripples
    float d=length(p),wave=sin(d*mix(70.,20.,size)-a*2.);
    return src(p+p/max(d,1e-3)*wave*amt*.012)+wave*amt*.04*luma(src(p));
  }
  if(kind==6){ // blinds
    float u=fract(p.y/(cell*.6));
    return src(p+vec2(0.,(u-.5)*cell*1.2*amt))*mix(1.,.8+.3*sin(u*3.14159),amt);
  }
  if(kind==7){ // frosted glass: blur with a fine grain of its own
    vec2 k=hash22(floor(p*mix(420.,160.,size)))-.5;
    return disc(p+k*amt*mix(.012,.04,size),amt*mix(.01,.05,size),16);
  }
  if(kind==8) return src(p)+max(disc(p,mix(.03,.12,size),24)-.4,0.)*amt*1.3; // bloom
  if(kind==9) return mix(src(p),src(vec2(abs(p.x),size>=.5?abs(p.y):p.y)),amt); // mirror
  if(kind==10){ // vertical panels
    float w=mix(.08,.4,size),id=floor(p.x/w),u=fract(p.x/w);
    vec2 off=(vec2(hash12(vec2(id,3.1)),hash12(vec2(id,7.7)))-.5)*amt*vec2(.08,.35);
    return src(p+off)*mix(1.,.82+.18*smoothstep(0.,.04,u)*(1.-smoothstep(.96,1.,u)),amt);
  }
  if(kind==11){ // kaleidoscope
    float n=4.+floor(size*8.99),ang=atan(p.y,p.x),sector=TAU/n;
    ang=abs(mod(ang+sector*.5,sector)-sector*.5)+.5*sin(a)*uMotion;
    return mix(src(p),src(length(p)*vec2(cos(ang),sin(ang))),amt);
  }
  if(kind==12){ // tiles that each show another part of the picture
    float w=mix(.06,.25,size); vec2 g=p/w,id=floor(g),f=fract(g),k=hash22(id+3.)-.5;
    vec2 e=min(f,1.-f); float seam=smoothstep(0.,.02+1.5*px()/w,min(e.x,e.y));
    return src(p+k*amt*.35)*(1.+k.x*.5*amt)*mix(1.,seam,min(amt*1.5,1.));
  }
  if(kind==13){ // slices
    float w=mix(.025,.14,size),id=floor(p.y/w),k=hash12(vec2(id,5.))-.5;
    return src(p+vec2(k*amt*(.4+.12*uMotion*sin(a+k*TAU)),0.));
  }
  if(kind==14) return src(p)*(1.-amt*.75*band(.25,abs(fract(p.y/mix(.008,.04,size))-.5),px()/mix(.008,.04,size))); // lines
  if(kind==15){ // strips: narrow lenses with dark gaps
    float w=mix(.012,.06,size),id=floor(p.x/w),u=fract(p.x/w);
    vec3 c=src(vec2((id+.5+(u-.5)*2.6)*w,p.y));
    return mix(src(p),c*(1.-band(.3,abs(u-.5),px()/w)),amt);
  }
  if(kind==16){ // seams
    float w=mix(.03,.16,size),u=abs(fract(p.y/w)-.5);
    return src(p)*(1.-amt*band(.5-.0035/w,u,px()/w));
  }
  if(kind==17){ // arches: a window in a dark wall
    float w=mix(.32,1.,size); vec2 q=vec2(mod(p.x+w*.5,w)-w*.5,p.y); float r=w*.43,spring=.36-r;
    float d=q.y>spring?length(q-vec2(0.,spring))-r:abs(q.x)-r;
    return src(p)*mix(1.,1.-band(0.,d,px()*1.5),amt);
  }
  if(kind==18){ // fade towards the edges
    vec2 e=frame-abs(p); float w=mix(.03,.35,size);
    return mix(uBg,src(p),mix(1.,smoothstep(0.,w,e.x)*smoothstep(0.,w,e.y),amt));
  }
  if(kind==19) return src(p)*mix(1.,1.-smoothstep(mix(.1,.5,size),mix(.7,1.2,size),length(p*vec2(.8,1.))),amt); // vignette
  if(kind==20){ // posterize
    vec3 c=src(p); float n=mix(9.,3.,size); float l=max(luma(c),.001);
    return c*mix(1.,floor(l*n+.5)/n/l,amt);
  }
  if(kind==21){ // iridescent highlights
    vec3 c=src(p); float l=luma(c),x=l*mix(1.5,5.,size)+p.x*.6+p.y*.4+uPhase*uCycles;
    vec3 hue=.5+.5*cos(TAU*(x+vec3(0.,.33,.67)));
    return mix(c,c*(.72+.6*hue)+.12*hue*l,amt*smoothstep(.25,.75,l));
  }
  if(kind==22){ // spotlight
    vec2 c=.3*uMotion*vec2(cos(a),.4*sin(a)); float r=mix(.15,.6,size);
    return src(p)*mix(1.,.05+1.1*(1.-smoothstep(r*.5,r*1.35,length(p-c))),amt);
  }
  if(kind==23){ // light trails
    vec3 c=src(p); vec2 way=vec2(.35,1.)*mix(.04,.3,size);
    for(int i=1;i<20;i++){ float t=float(i)/20.; c=max(c,src(p+way*t)*(1.-t)*amt); }
    return c;
  }
  if(kind==24){ // rain on glass
    vec2 off=vec2(0.); float rim=0.;
    for(int j=0;j<2;j++){
      float fj=float(j),s=mix(16.,6.,size)*(1.+fj*.8); vec2 g=p*s+fj*4.7;
      float column=floor(g.x),period=ceil(s)+1.,slide=j==0?1.:0.;
      g.y+=period*(hash12(vec2(column,fj+2.))+slide*uPhase*uCycles);
      vec2 id=vec2(column,mod(floor(g.y),period)),k=hash22(id+fj*31.); if(k.x>.55) continue;
      vec2 d=fract(g)-.5-(hash22(id+9.)-.5)*.5; d.y*=.8; float r=.08+.18*k.y,l=length(d)/r;
      if(l<1.){ off=-d/s*1.8*sqrt(max(0.,1.-l*l))-d/s*.6; rim=.28*smoothstep(.55,1.,l)*(d.y>0.?-1.:.8); }
    }
    vec3 plain=disc(p,.006*amt,8); return dot(off,off)>0.?mix(plain,src(p+off*4.)*(1.+rim)+max(rim,0.)*.15,amt):plain;
  }
  if(kind==25){ // heat shimmer
    float s=mix(26.,8.,size),t=TAU*uPhase*uCycles;
    vec2 off=vec2(snoise(vec3(p.x*s,p.y*s*.45-1.2*sin(t),cos(t))),snoise(vec3(p.x*s+9.,p.y*s*.45,1.2*sin(t))));
    return src(p+off*vec2(.018,.008)*amt);
  }
  if(kind==26){ // color split
    vec2 off=vec2(amt*mix(.004,.04,size),0.); return vec3(src(p-off).r,src(p).g,src(p+off).b);
  }
  if(kind==27){ // glowing border
    vec2 e=frame-abs(p); float d=min(e.x,e.y),along=atan(p.y,p.x);
    float power=.75+.25*sin(along*2.-a); vec3 light=mix(uC2,uC3,exp(-d*60.));
    return src(p)+light*amt*power*(exp(-d/mix(.02,.12,size))*.8+exp(-d*180.));
  }
  if(kind==28){ // old film
    float step_=floor(uPhase*uCycles*96.),k=hash12(vec2(step_,3.)); vec2 shake=(hash22(vec2(step_,8.))-.5)*.004*amt;
    vec3 c=src(p+shake); float l=luma(c); vec3 sepia=l*vec3(1.08,.93,.72)+vec3(.05,.035,.015);
    c=mix(c,sepia,amt*.85); c*=1.+amt*.12*(k-.5);
    float x=(hash12(vec2(floor(step_/6.),5.))-.5)*ratio(); c+=amt*.2*(1.-smoothstep(.0005,.002,abs(p.x-x)))*step(.45,k);
    vec2 id=floor(p*9.); vec2 h=hash22(id+step_*1.7); if(h.x>.985) c*=1.-amt*.7*(1.-smoothstep(.004,.012*(.5+size),length(p-(id+.2+.6*hash22(id+step_))/9.)));
    c+=amt*(hash12(gl_FragCoord.xy+step_*7.)-.5)*.12*(.4+size); return c*(1.-amt*.45*smoothstep(.35,.95,length(p*vec2(.8,1.))));
  }
  if(kind==29){ // scan lines
    float w=mix(.004,.018,size),beam=.5+.5*cos(p.y/w*TAU),roll=fract(p.y*.5+.5+uPhase*uCycles);
    vec3 c=vec3(src(p+vec2(.002*amt,0.)).r,src(p).g,src(p-vec2(.002*amt,0.)).b);
    return c*mix(1.,.45+.75*beam,amt)*(1.+amt*.18*exp(-roll*9.));
  }
  if(kind==30){ // LED wall
    float w=mix(.006,.022,size); vec2 g=p/w,f=fract(g); vec3 c=src((floor(g)+.5)*w);
    float third=f.x*3.; vec3 lamp=vec3(1.-smoothstep(.3,.5,abs(third-.5)),1.-smoothstep(.3,.5,abs(third-1.5)),1.-smoothstep(.3,.5,abs(third-2.5)));
    float fine=clamp(w*uRes.y/5.-.4,0.,1.); // below a few pixels the lamps only leave their average
    vec3 mask=mix(vec3(.62),lamp*2.1*(1.-smoothstep(.36,.48,abs(f.y-.5))),fine);
    return mix(src(p),c*mask,amt);
  }
  if(kind==31){ // two colors
    vec3 c=src(p); float l=smoothstep(mix(.0,.25,size),mix(1.,.65,size),luma(c));
    return mix(c,mix(mix(uBg,uC0,.6),uC3,l),amt);
  }
  // light leaks
  vec3 c=src(p); float left=snoise(vec3(p*.9+.5*uMotion*vec2(cos(a),sin(a)),2.)),right=snoise(vec3(p*.8-.5*uMotion*vec2(sin(a),cos(a))+4.,7.));
  float edge=smoothstep(mix(.7,.1,size),frame.x*1.1,abs(p.x)+.15*left);
  vec3 leak=mix(vec3(1.,.42,.12),vec3(1.,.15,.35),.5+.5*right)*(.55+.45*left)+uC2*.25;
  return 1.-(1.-min(c,1.))*(1.-clamp(leak*edge*amt*.85,0.,1.))+max(c-1.,0.);
}
void main(){
  vec4 f=params.filters[int(filterIndex)];
  uBg=params.background.rgb; uC0=params.color0.rgb; uC1=params.color1.rgb; uC2=params.color2.rgb; uC3=params.color3.rgb;
  uPhase=params.phase; uScale=params.scale; uP1=.5; uP2=.5; uSeed=params.seed; uLook=0;
  vec2 frag=vec2(gl_FragCoord.x,uRes.y-gl_FragCoord.y);
  outColor=vec4(max(filtered(int(f.x),(frag-.5*uRes)/uRes.y,f.y,f.z),0.),1.);
}
