// The layers of a background. Appended to scene.glsl; GROUP selects which looks this shader draws.
layout(location=1) flat in uint layerIndex;
layout(set=0,binding=1) uniform texture2DArray mediaTexture;
layout(set=0,binding=2) uniform sampler mediaSampler;

vec4 layerRow(int row){ return params.layers[int(layerIndex)*11+row]; }
float turns(){ return uPhase*uCycles; }
float halfWidth(){ return .5*uRes.x/uRes.y/max(uScale,.05); }
float aaStep(float edge,float v,float w){ return smoothstep(edge-w,edge+w,v); }
// Light on the background color: nothing is drawn where v is zero, so stacked layers stay clear.
vec3 lit(float v){ v=max(v,0.); return uBg+ramp(.12+.88*min(v,1.))*v; }
vec3 solid(float mask,float tone){ return mix(uBg,ramp(tone),clamp(mask,0.,1.)); }
vec3 voronoi(vec2 g,float wobble,out vec2 owner){
  vec2 cell=floor(g),f=fract(g);
  float near=9.,second=9.,a=loopAngle(); owner=cell; vec2 at=vec2(0.);
  for(int y=-1;y<=1;y++) for(int x=-1;x<=1;x++){
    vec2 o=vec2(float(x),float(y)),k=hash22(cell+o+uSeed*7.);
    vec2 c=o+.5+(k-.5)*.6+wobble*.2*vec2(sin(a+k.x*TAU),cos(a+k.y*TAU));
    float d=length(c-f);
    if(d<near){second=near;near=d;owner=cell+o;at=c-f;}else second=min(second,d);
  }
  return vec3(near,second-near,at.x);
}

#if GROUP == 3
// ------------------------------------------------------ light and fluid ---
vec3 drape(vec2 p){
  float a=loopAngle();
  float x=p.x*(9.+14.*uP1)+1.1*snoise(vec3(p.x*1.6,p.y*.8,uSeed+.3*uMotion*sin(a)));
  x+=(.5+uWarp)*.6*sin(p.y*3.+p.x*4.+a*1.)*uMotion;
  float fold=.5+.5*sin(x*2.);
  float edge=pow(fold,mix(5.,1.8,uSoftness));
  float tone=.55+.45*snoise(vec3(p.x*2.1,p.y*.5+uMotion*.3*cos(a),uSeed+4.));
  return lit(edge*(.35+.75*tone)*mix(1.,.55+.6*p.y,uP2));
}
vec3 flareWall(vec2 p){
  float a=loopAngle(),wide=.35*uMotion;
  float base=snoise(vec3(p.x*2.4,uSeed+wide*sin(a),wide*cos(a)));
  float fine=snoise(vec3(p.x*13.,uSeed+5.+wide*cos(a),1.4*wide*sin(a)));
  float hair=snoise(vec3(p.x*46.,uSeed+9.,2.*wide*sin(a)));
  float tall=mix(.1,.42,uP1)*(1.+.55*base+.4*fine+.18*hair);
  float up=p.y+.5/max(uScale,.05);
  return lit(1.25*exp(-max(up,0.)/max(tall,.02)*1.5)*(.8+.2*hair)+.5*exp(-up*7.));
}
vec3 glowBlobs(vec2 p){
  float a=loopAngle(),v=0.,wide=halfWidth();
  for(int i=0;i<4;i++){
    float fi=float(i); vec2 k=hash22(vec2(fi+3.,uSeed*1.7+1.));
    float turnBy=(i%2==0?a:-a)+k.x*TAU;
    vec2 c=vec2(wide*(2.*fract(fi*.618+.2)-1.)*.9,(k.y-.5)*.8)+uMotion*vec2(.22*cos(turnBy),.14*sin(turnBy));
    v+=(i==0?1.:.35+.4*k.y)*spot(p-c,mix(.12,.42,k.x)*(.5+uP1));
  }
  return lit(.85*(1.-exp(-1.3*v)));
}
vec3 spots(vec2 p){
  float a=loopAngle(),v=0.,wide=halfWidth();
  int count=2+int(uP1*5.99);
  for(int i=0;i<8;i++){
    if(i>=count) break;
    float fi=float(i),k=hash12(vec2(fi+2.,uSeed+1.));
    float t=(fi+.5)/float(count);
    vec2 from=vec2(wide*(2.*t-1.)*.8,.56/max(uScale,.05));
    float ang=.75*uMotion*sin(a*(1.+floor(2.*k))+fi*2.1)-(t-.5)*1.3;
    vec2 q=turn(-ang)*(p-from); float len=max(-q.y,0.);
    float width=.012+len*mix(.05,.2,uP2);
    float beam=exp(-pow(q.x/width,2.)*(2.6-1.6*uSoftness))*step(q.y,0.);
    v+=beam*exp(-len*1.15)*(.75+.25*k);
  }
  float haze=.8+.2*drift(p*2.,vec2(.4,.1)*uMotion,turns(),uSeed,3);
  return lit(v*haze);
}
vec3 haze(vec2 p){
  float n=drift(p*1.5,vec2(.7,.15)*uMotion,turns(),uSeed,5);
  float m=drift(p*3.1+.6*n,vec2(-.6,.3)*uMotion,turns(),uSeed+8.,4);
  return lit(smoothstep(-.55+.4*(.5-uP1),.95,n*.75+.5*m)*.85);
}
vec3 tubes(vec2 p){
  float a=loopAngle(),count=mix(5.,17.,uP1),x=p.x*count,id=floor(x),k=hash12(vec2(id,uSeed+3.));
  float d=abs(fract(x)-.5)/count;
  float power=.25+.75*pow(.5+.5*sin(a*(1.+floor(2.*k))+k*TAU),2.);
  float reach=mix(1.,smoothstep(.0,.12,.5-abs(p.y)+.1*(k-.5)),uP2);
  return lit((lineMask(d,.0016)*1.1+.4*exp(-d*60.))*mix(1.,power,min(uMotion,1.))*reach);
}
vec3 lightPass(vec2 p){
  vec2 q=turn(.28)*p;
  float reach=halfWidth()+.55,width=mix(.05,.2,uP1),soft=mix(.004,.09,uSoftness);
  float x=q.x-mix(-reach,reach,fract(turns()+.32));
  float core=(1.-smoothstep(width*.5-soft,width*.5+soft,abs(x)));
  return lit(core*(1.-.3*abs(x)/width)+.4*exp(-max(abs(x)-width*.5,0.)*mix(24.,8.,uP2)));
}
vec3 lensStreaks(vec2 p){
  float v=0.,reach=halfWidth()+.5;
  int count=2+int(uP1*5.99);
  for(int i=0;i<8;i++){
    if(i>=count) break;
    float fi=float(i); vec2 k=hash22(vec2(fi+9.,uSeed+2.));
    float y=(fi+.5+.5*(k.x-.5))/float(count)-.5;
    float t=fract(k.y+turns()*(k.x<.5?1.:-1.));
    vec2 d=p-vec2(mix(-reach,reach,t),y*.85);
    v+=spot(d*vec2(1.,1.),.012)*1.2+.8*exp(-abs(d.y)*260.)*exp(-abs(d.x)*4.5)+.3*spot(d*vec2(.5,1.),.05);
  }
  return lit(v);
}
vec3 water(vec2 p){
  vec2 owner,q=p+.05*(1.+uWarp)*vec2(snoise(vec3(p*3.,uSeed+.4*uMotion*sin(loopAngle()))),snoise(vec3(p*3.+7.,uSeed+.4*uMotion*cos(loopAngle()))));
  vec3 v=voronoi(q*mix(4.,9.,uP1),uMotion,owner);
  float web=exp(-v.y*mix(26.,9.,uSoftness));
  return uC0*.5+lit(web*(.55+.45*uP2+.3*snoise(vec3(p*2.,uSeed)))+.08*v.x);
}
vec3 ink(vec2 p){
  float n=drift(p*2.+uSeed,vec2(.5,.2)*uMotion,turns(),uSeed,3);
  n+=.45*drift(p*4.5+1.4*n*(.5+uWarp),vec2(-.6,.4)*uMotion,turns(),uSeed+6.,4);
  float edge=n-mix(.35,-.35,uP1),w=.012+.08*uSoftness;
  float body=smoothstep(-w,w,edge);
  return solid(body,.72+.28*smoothstep(0.,.5,edge))+uC1*.5*exp(-abs(edge)*22.)*(1.-body);
}
vec3 marble(vec2 p){
  float n=drift(p*1.6,vec2(.4,.15)*uMotion,turns(),uSeed,4);
  float m=drift(p*2.6+(.8+uWarp)*vec2(n,-n),vec2(-.35,.3)*uMotion,turns(),uSeed+3.,3);
  float vein=exp(-abs(m)*mix(30.,11.,uSoftness))+.45*exp(-abs(m-.28)*44.)*uP2*1.6;
  return uC0*(.3+.3*n)+lit(vein*(.55+.7*smoothstep(-.6,.6,n)));
}
vec3 flameWall(vec2 p){
  float up=(p.y+.5)*max(uScale,.05);
  float n=drift(vec2(p.x*3.4,p.y*1.7),vec2(0.,1.5),turns(),uSeed,4);
  float m=drift(vec2(p.x*7.+n,p.y*3.),vec2(0.,3.),turns(),uSeed+5.,4);
  float tall=mix(.35,.95,uP1);
  float heat=1.-up/tall+.55*n+.28*m;
  float v=smoothstep(0.,mix(.35,1.,uSoftness),heat);
  return mix(uBg,ramp(clamp(.15+.85*heat*(1.1-.5*up),0.,1.)),v);
}
vec3 molten(vec2 p){
  float field=0.,a=loopAngle(),wide=halfWidth();
  int count=6+int(uP1*9.99);
  for(int i=0;i<16;i++){
    if(i>=count) break;
    float fi=float(i); vec2 k=hash22(vec2(fi+5.,uSeed+7.)),j=hash22(vec2(fi+31.,uSeed));
    float way=(i%2==0?a:-a);
    vec2 c=vec2(wide*(2.*fract(fi*.618+.3*k.x)-1.),.9*(k.y-.5))+uMotion*vec2(.3*sin(way+j.x*TAU),.24*cos(way*(1.+floor(1.6*j.y))+j.y*TAU));
    field+=pow(mix(.05,.13,j.x),2.)/(dot(p-c,p-c)+1e-4);
  }
  float w=.03+.4*uSoftness,body=smoothstep(1.-w,1.+w,field);
  return lit(body*(.75+.25*min(field*.3,1.))+.32*field*(1.-body)*uP2);
}
vec3 cellSpots(vec2 p){
  vec2 owner; vec3 v=voronoi(p*mix(5.,13.,uP1),uMotion,owner);
  float k=hash12(owner+3.),pulse=.7+.3*sin(loopAngle()*(1.+floor(2.*k))+k*TAU);
  return lit(exp(-v.x*v.x*mix(16.,6.,uSoftness))*(.45+.6*k)*pulse+.1*uP2*smoothstep(.0,.4,v.y));
}
float terrain(vec2 p){
  float a=loopAngle(),z=.35*uMotion;
  return snoise(vec3(p*1.7+z*vec2(cos(a),sin(a)),uSeed+z*sin(a)))+.35*snoise(vec3(p*3.7,uSeed+z*cos(a)));
}
vec3 contours(vec2 p){
  float n=terrain(p),rings=mix(2.,7.,uP1),e=.004;
  float slope=length(vec2(terrain(p+vec2(e,0.))-n,terrain(p+vec2(0.,e))-n))/e*rings;
  float d=abs(fract(n*rings)-.5)/max(slope,.6);
  return lit(lineMask(d,.0015+.004*uP2)*(.6+.4*n));
}
vec3 ridges(vec2 p){
  float a=loopAngle(); vec3 col=mix(uBg,uC0,.5);
  for(int i=0;i<7;i++){
    float k=float(i)/6.,way=i%2==0?1.:-1.;
    float x=p.x*(1.6+k)+float(i)*3.1+uSeed;
    float h=.34-.72*k+mix(.03,.11,uP1)*(sin(x*1.9+way*a*min(uMotion*2.,1.))+.5*sin(x*3.7-way*a+1.));
    h+=.02*snoise(vec3(x*2.4,uSeed,k*9.))*uP2*2.;
    float under=h-p.y,mask=aaStep(0.,under,pixel());
    col=mix(col,ramp(.12+.72*k)*(.7+.5*exp(-under*7.)),mask);
  }
  return col;
}
vec3 patternLook(vec2 p){
  if(uLook==40) return drape(p);
  if(uLook==41) return flareWall(p);
  if(uLook==42) return glowBlobs(p);
  if(uLook==43) return spots(p);
  if(uLook==44) return haze(p);
  if(uLook==45) return tubes(p);
  if(uLook==46) return lightPass(p);
  if(uLook==47) return lensStreaks(p);
  if(uLook==48) return water(p);
  if(uLook==49) return ink(p);
  if(uLook==50) return marble(p);
  if(uLook==51) return flameWall(p);
  if(uLook==52) return molten(p);
  if(uLook==53) return cellSpots(p);
  if(uLook==54) return contours(p);
  return ridges(p);
}
#elif GROUP == 4
// --------------------------------------------------- geometry and words ---
vec3 ringLight(vec2 p){
  float r=mix(.12,.42,uP1),d=abs(length(p)-r),side=.65+.35*sin(atan(p.y,p.x)-loopAngle());
  return lit((lineMask(d,mix(.002,.012,uP2))+.55*exp(-d*mix(40.,12.,uSoftness)))*side);
}
vec3 arches(vec2 p){
  float w=.42; vec2 q=vec2(mod(p.x+w*.5,w)-w*.5,p.y-.1);
  float d=q.y>0.?length(q):abs(q.x);
  float count=3.+floor(uP1*5.99),step_=.19/count,ring=d/step_-turns()*0.;
  float id=floor(ring),v=lineMask((fract(ring)-.5)*step_,step_*mix(.12,.3,uP2))*step(d,.19);
  return lit(v*(.55+.45*sin(loopAngle()-id*.9)));
}
vec3 lineGrid(vec2 p){
  float cell=mix(.14,.045,uP1); vec2 d=abs(fract(p/cell)-.5); d=(.5-d)*cell;
  float near=min(d.x,d.y);
  float swell=.6+.4*snoise(vec3(floor(p/cell+.5)*cell*1.6+.4*uMotion*vec2(cos(loopAngle()),sin(loopAngle())),uSeed));
  return lit((lineMask(near,.0012+.002*uP2)+.18*exp(-near*90.))*swell);
}
vec3 gridFloor(vec2 p){
  float horizon=mix(.2,-.1,uP1),d=horizon-p.y,glow=exp(-abs(d)*mix(16.,6.,uP2));
  vec3 col=lit(.75*glow);
  if(d<=0.) return col;
  float z=.3/max(d,.002),px=pixel();
  vec2 g=vec2(p.x*z*4.,z*3.+turns()*2.),w=vec2(px*z*4.,px*z*z*10.)*.9+.012;
  vec2 f=.5-abs(fract(g)-.5);
  vec2 line=(1.-smoothstep(w*.6,w*1.6,f))*clamp(.35/w,0.,1.);
  return col+ramp(.75)*max(line.x,line.y)*smoothstep(0.,.12,d)*.9;
}
vec3 chevrons(vec2 p){
  float w=mix(.16,.05,uP1),y=(p.y-abs(p.x)*1.35)/w+turns()*1.;
  float v=1.-aaStep(.25+.15*uP2,abs(fract(y)-.5),pixel()/w*1.4);
  return solid(v,.62+.38*smoothstep(-.5,.5,p.y));
}
float cellTone(vec2 id){
  float k=hash12(id+uSeed*3.);
  return .5+.5*sin(loopAngle()*(1.+floor(2.*hash12(id+9.)))+k*TAU);
}
vec3 hexes(vec2 p){
  vec2 g=p*mix(8.,22.,uP1),s=vec2(1.,1.7320508);
  vec2 a=mod(g,s)-s*.5,b=mod(g-s*.5,s)-s*.5;
  vec2 q=dot(a,a)<dot(b,b)?a:b,id=g-q;
  vec2 e=abs(q); float d=max(e.x,dot(e,vec2(.5,.8660254)));
  float tone=cellTone(floor(id*2.+.5));
  return solid(1.-aaStep(.46,d,pixel()*mix(8.,22.,uP1)),.1+.75*tone*tone);
}
vec3 tileWall(vec2 p){
  float cell=mix(.1,.03,uP1); vec2 q=p/cell,id=floor(q);
  vec2 way=.5*uMotion*vec2(cos(loopAngle()),sin(loopAngle()));
  float n=.5+.5*snoise(vec3(id*cell*2.2+way,uSeed));
  n=clamp(n+.5*(cellTone(id)-.5)*uP2*1.4,0.,1.);
  vec2 d=abs(fract(q)-.5); float aa=pixel()/cell;
  return lit((1.-aaStep(.42,max(d.x,d.y),aa))*n*n*1.1);
}
vec3 facets(vec2 p){
  float size=mix(.26,.09,uP1); vec2 g=vec2(p.x-p.y*.57735,p.y*1.1547)/size;
  vec2 id=floor(g),f=fract(g); float upper=step(1.,f.x+f.y);
  float tone=cellTone(id*2.+upper);
  float n=.5+.5*snoise(vec3((id+.33+.33*upper)*size*1.3,uSeed));
  return mix(uBg,ramp(.12+.8*(mix(n,tone,.35+.4*uP2))),.95);
}
vec3 barsLight(vec2 p){
  float count=mix(18.,60.,uP1),x=p.x*count*.6,id=floor(x),a=loopAngle();
  float h=.5+.5*snoise(vec3(id*.21,uSeed+.6*uMotion*sin(a),.6*uMotion*cos(a)));
  h=mix(.05,.75,h*h*(.7+.6*hash12(vec2(id,uSeed))))+.02;
  float up=(p.y+.5),bar=1.-aaStep(.36,abs(fract(x)-.5),pixel()*count*.6);
  return lit(bar*(1.-aaStep(h,up,pixel()))*(.4+.6*up/h)+.1*uP2*exp(-up*5.));
}
vec3 stripes(vec2 p){
  float w=mix(.16,.035,uP1); vec2 q=turn(.55)*p;
  float x=q.x/w+turns();
  return solid(1.-aaStep(.25+.12*uP2,abs(fract(x)-.5),pixel()/w),.6+.4*smoothstep(-.6,.6,p.y+p.x*.4));
}
vec3 dotScreen(vec2 p){
  float cell=mix(.045,.014,uP1); vec2 q=p/cell,id=floor(q)+.5;
  vec2 way=.4*uMotion*vec2(cos(loopAngle()),sin(loopAngle()));
  float n=.5+.5*snoise(vec3(id*cell*1.8+way,uSeed+way.x));
  float r=.46*sqrt(clamp(n*(.6+.8*uP2),0.,1.));
  return lit((1.-aaStep(r,length(q-id),pixel()/cell))*(.35+.65*n));
}
vec3 sunburst(vec2 p){
  float n=8.+floor(uP1*16.),ang=(atan(p.y,p.x)+loopAngle()/n)/TAU*n,r=length(p);
  float v=1.-aaStep(.25,abs(fract(ang)-.5),pixel()*n/(TAU*max(r,.01)));
  return solid(v*mix(1.,1.-smoothstep(.1,1.,r),uP2),.95-.4*smoothstep(0.,.9,r));
}
vec3 weave(vec2 p){
  float cell=mix(.05,.016,uP1); vec2 q=p/cell,id=floor(q),f=abs(fract(q)-.5);
  bool over=mod(id.x+id.y,2.)<.5; float across=over?f.y:f.x,along=over?f.x:f.y;
  float thread=(1.-aaStep(.36,across,pixel()/cell))*(1.-.75*along)*(1.-1.2*across);
  float n=.55+.45*snoise(vec3(id*cell*1.5,uSeed+.5*uMotion*sin(loopAngle())));
  return lit(thread*n*(over?1.:.72));
}
vec3 stainedWall(vec2 p){
  float lead; vec3 glass=stainedGlass(p,uSeed,mix(4.,11.,uP1),lead);
  float shine=.65+.35*snoise(vec3(p*1.5+.4*uMotion*vec2(cos(loopAngle()),sin(loopAngle())),uSeed));
  return mix(uBg*.4,glass*shine*(.8+.5*uP2),lead);
}
vec3 wheel(vec2 p){
  float r=length(p)/.46,n=8.+2.*floor(uP1*5.),ang=fract((atan(p.y,p.x)+loopAngle()/n)/TAU*n)-.5,px=pixel()/.46;
  float line=0.;
  line=max(line,1.-aaStep(.012,abs(r-.98),px)); line=max(line,1.-aaStep(.01,abs(r-.72),px)); line=max(line,1.-aaStep(.01,abs(r-.24),px));
  float spoke=abs(ang)/n*TAU*r;
  line=max(line,(1.-aaStep(.008,spoke,px))*step(.24,r)*step(r,.72));
  vec2 petal=vec2(ang/n*TAU*.85,r-.85); line=max(line,1.-aaStep(.008,abs(length(petal)-.1),px));
  float inner=(.18+.25*uP2)*step(r,.98)*(.6+.4*cos(ang*TAU));
  return lit(line+inner*(1.-line));
}
vec3 spiralLook(vec2 p){
  float r=length(p)+1e-4,arms=1.+floor(uP1*3.99),k=mix(1.,2.6,uP2);
  float x=(atan(p.y,p.x)*arms-loopAngle())/TAU+k*log(r);
  float w=pixel()*(arms/(TAU*r)+k/r);
  return solid((1.-aaStep(.25,abs(fract(x)-.5),w))*clamp(.4/w,0.,1.),.98-.45*smoothstep(0.,.8,r));
}
vec3 slats(vec2 p){
  float count=mix(9.,34.,uP1),y=p.y*count,id=floor(y);
  float k=.5+.5*sin(loopAngle()-id*.55+uSeed),d=abs(fract(y)-.5);
  float width=mix(.06,.4,k*mix(.6,1.,uP2));
  return lit((1.-aaStep(width,d,pixel()*count))*(.25+.8*k)*(1.-.35*smoothstep(0.,.9,abs(p.x))));
}
vec3 squares(vec2 p){
  float v=0.;
  int count=3+int(uP1*4.99);
  for(int i=0;i<8;i++){
    if(i>=count) break;
    float fi=float(i),s=.36*pow(.707,fi);
    vec2 q=turn(.785398*fi+(i%2==0?1.:-1.)*uPhase*uCycles*1.570796)*p;
    float d=abs(sdBox(q,vec2(s)));
    v+=lineMask(d,.0022+.003*uP2)+.2*exp(-d*70.);
  }
  return lit(v);
}
vec3 mandala(vec2 p){
  float r=length(p)/.45,n=8.+2.*floor(uP1*4.99),v=0.,ang=atan(p.y,p.x),px=pixel()/.45;
  for(int i=0;i<4;i++){
    float fi=float(i),size=.28+.22*fi;
    float t=ang*n*.5+fi*1.570796+(i%2==0?1.:-1.)*loopAngle()*.5*n/n*0.;
    float petal=size*(.62+.38*abs(sin(t)));
    float d=abs(r-petal);
    v+=1.-aaStep(.008+.01*uP2,d*.75,px)+.14*exp(-d*26.);
  }
  return lit(v*(.75+.25*sin(loopAngle()-r*7.)));
}

// Words come as a picture: rows that repeat sideways, or lines in the middle of the frame.
float glyphs(vec2 uv){
  vec4 at=layerRow(1);
  return textureLod(sampler2DArray(mediaTexture,mediaSampler),vec3(uv*layerRow(2).xy,at.w),0.).a;
}
// The length of a row in line heights.
float stripWidth(){ vec4 size=layerRow(2); return max(size.z*size.x*layerRow(1).z/max(size.y,1e-3),.1); }
float strip(float row,float u,float v){
  if(v<.02||v>.98) return 0.;
  float rows=max(layerRow(1).z,1.);
  return glyphs(vec2(fract(u),(mod(row,rows)+1.-v)/rows));
}
vec3 wordWall(vec2 p){
  float h=mix(.13,.05,uP1),row=floor(p.y/h),v=p.y/h-row;
  float u=p.x/(h*stripWidth())+turns()*(mod(row,2.)<.5?1.:-1.);
  return solid(strip(-row,u,v),mix(.95,.45+.5*hash12(vec2(row,3.)),uP2*2.*.5));
}
vec3 marquee(vec2 p){
  float h=mix(.16,.5,uP1),v=p.y/h+.5; if(v<0.||v>1.) return uBg;
  float x=p.x/(h*stripWidth())+turns()*layerRow(1).z/max(layerRow(3).w,1.);
  return solid(strip(floor(x),x,v),.98);
}
vec4 lineBlock(){ // slot height, top, lines
  float lines=max(layerRow(3).w,1.),slot=min(1./lines,.22);
  return vec4(slot,.5-.5*slot*lines,lines,0.);
}
vec2 frameUv(vec2 p){ return vec2(p.x*uRes.y/uRes.x+.5,.5-p.y); }
float inFrame(vec2 uv){ return step(0.,uv.x)*step(uv.x,1.)*step(0.,uv.y)*step(uv.y,1.); }
vec3 titleWords(vec2 p){
  vec2 uv=frameUv(p); float a=glyphs(uv)*inFrame(uv);
  float sweep=uv.x+uv.y*.3-fract(turns())*1.9+.3;
  return solid(a,.82+.18*exp(-sweep*sweep*40.));
}
vec3 wordRing(vec2 p){
  float h=.075,r=mix(.18,.4,uP1),v=(length(p)-r)/h; if(v<0.||v>1.) return uBg;
  float n=max(1.,floor(TAU*(r+h*.5)/(h*stripWidth())+.5));
  return solid(strip(0.,-atan(p.y,p.x)/TAU*n+turns(),v),.98);
}
vec3 wordVortex(vec2 p){
  float r=length(p)+1e-4,k=mix(3.2,7.,uP1),lr=log(r)*k-turns()*2.;
  float ring=floor(lr),v=lr-ring,rel=exp(1./k)-1.;
  float n=max(1.,floor(TAU/(rel*stripWidth())+.5));
  float u=-atan(p.y,p.x)/TAU*n+turns()*(mod(ring,2.)<.5?1.:-1.);
  float fade=smoothstep(2.,9.,r*rel*uRes.y*max(uScale,.05));
  return solid(strip(ring,u,v)*fade,.55+.45*smoothstep(0.,.6,r));
}
vec3 storyCrawl(vec2 p){
  vec4 block=lineBlock(); float tall=block.x*block.z;
  float up=clamp(p.y*max(uScale,.05)+.5,0.,1.),depth=1./(1.-.78*up);
  float y=(depth-1.)*.6,s=fract(turns())*(tall+2.2)-y;
  vec2 uv=vec2(p.x*uRes.y/uRes.x*depth*.34+.5,block.y+s);
  float a=(s<0.||s>tall)?0.:glyphs(uv)*step(0.,uv.x)*step(uv.x,1.);
  return solid(a*(1.-smoothstep(.55,.95,up)),.95-.4*up);
}
vec3 verseReveal(vec2 p){
  vec4 block=lineBlock(); vec2 uv=frameUv(p);
  float line=floor((uv.y-block.y)/block.x),t=fract(turns());
  float shown=smoothstep(0.,.1,t-.7*line/block.z)*(1.-smoothstep(.92,.99,t));
  uv.y+=(1.-shown)*.02;
  return solid(glyphs(uv)*inFrame(uv)*shown,mix(.98,.7,mod(line,2.)));
}
vec3 typewriter(vec2 p){
  vec4 block=lineBlock(); vec2 uv=frameUv(p);
  float line=floor((uv.y-block.y)/block.x),t=min(fract(turns())*1.3,1.)*block.z;
  float head=.05+.9*clamp(t-line,0.,1.);
  float a=glyphs(uv)*inFrame(uv)*step(uv.x,head);
  float at=uv.x-head,y=fract((uv.y-block.y)/block.x);
  bool active_=line==min(floor(t),block.z-1.);
  if(active_ && at>.004 && at<.012 && y>.2 && y<.8) a=step(.5,fract(uPhase*16.))+a;
  return solid(a*(1.-smoothstep(.95,1.,fract(turns()))),.97);
}
vec3 wordRain(vec2 p){
  float w=mix(.1,.04,uP1),x=p.x/w,col=floor(x),k=hash12(vec2(col,uSeed+2.));
  float u=-p.y/(w*stripWidth())-turns()*(k<.35?2.:1.)*-1.+k;
  float a=strip(floor(k*8.),u,x-col);
  float fall=fract(p.y*.8+turns()*(k<.35?2.:1.)+k*3.);
  return lit(a*(.12+.88*pow(1.-fall,1.6)));
}
vec3 patternLook(vec2 p){
  if(uLook==56) return ringLight(p);
  if(uLook==57) return arches(p);
  if(uLook==58) return lineGrid(p);
  if(uLook==59) return gridFloor(p);
  if(uLook==60) return chevrons(p);
  if(uLook==61) return hexes(p);
  if(uLook==62) return tileWall(p);
  if(uLook==63) return facets(p);
  if(uLook==64) return barsLight(p);
  if(uLook==65) return stripes(p);
  if(uLook==66) return dotScreen(p);
  if(uLook==67) return sunburst(p);
  if(uLook==68) return weave(p);
  if(uLook==69) return stainedWall(p);
  if(uLook==70) return wheel(p);
  if(uLook==71) return spiralLook(p);
  if(uLook==72) return slats(p);
  if(uLook==73) return squares(p);
  if(uLook==74) return mandala(p);
  if(uLook==75) return wordWall(p);
  if(uLook==76) return marquee(p);
  if(uLook==77) return titleWords(p);
  if(uLook==78) return wordRing(p);
  if(uLook==79) return wordVortex(p);
  if(uLook==80) return storyCrawl(p);
  if(uLook==81) return verseReveal(p);
  if(uLook==82) return typewriter(p);
  return wordRain(p);
}
#elif GROUP == 5
// ------------------------------------------ particles, space and nature ---
vec3 fireflies(vec2 p){
  float t=turns();
  return lit(1.6*particles(p,t,2.5+3.*uP1,0.,.6,.1,vec2(1.),uSeed)+.3*particles(p,t,2.5+3.*uP1,0.,.6,.34,vec2(1.),uSeed));
}
vec3 lightStreaks(vec2 p){
  return lit(1.6*particles(p,turns(),9.+14.*uP1,1.,.6,.3,vec2(14.,.42),uSeed));
}
vec3 warpLight(vec2 p){
  float r=length(p)+1e-3,v=0.;
  for(int i=0;i<3;i++){
    float fi=float(i),n=30.+30.*fi+floor(40.*uP1),ang=(atan(p.y,p.x)/TAU+.5)*n,id=floor(ang);
    vec2 k=hash22(vec2(id+fi*97.,uSeed+4.));
    float at=pow(fract(k.x+turns()*(1.+floor(2.*k.y))),2.)*1.3;
    float across=abs(fract(ang)-.5)/n*TAU*r,length_=.05+at*(.1+.3*uP2);
    float x=(at-r)/length_;
    v+=step(0.,x)*exp(-x*3.)*(1.-smoothstep(.001+.003*r,.003+.007*r,across))*smoothstep(.02,.2,r)*(.4+.6*k.y);
  }
  return lit(v*1.3);
}
vec3 starTravel(vec2 p){
  float v=0.,streak=mix(1.,.55,uP2);
  for(int i=0;i<9;i++){
    float fi=float(i),z=fract(fi/9.+turns()),s=mix(16.,.8,z)*(.7+.6*uP1);
    vec2 q=p*s+fi*13.7,id=floor(q),k=hash22(id+fi*31.+uSeed);
    if(k.x>.45) continue;
    vec2 d=fract(q)-.5-(hash22(id+7.)-.5)*.6;
    vec2 way=normalize(p+1e-4); float along=dot(d,way);
    d-=way*along*(1.-streak)*z;
    v+=spot(d,.02+.03*k.y*z)*sin(z*3.14159)*(.6+k.y)*1.6;
  }
  return lit(v);
}
vec3 milkyWay(vec2 p){
  vec2 q=turn(.5)*p; float a=loopAngle();
  float n=octaves(q*vec2(1.6,3.2)+uSeed,.2*uMotion*sin(a),5),fine=octaves(q*7.+uSeed,3.,4);
  float band=exp(-pow((q.y+.05*n)/mix(.08,.2,uP1),2.));
  float lane=smoothstep(.0,.5,fine+.6*n-abs(q.y)*7.+.2)*exp(-pow(q.y/.05,2.));
  float gas=band*(.45+.45*n+.25*fine)*(1.-.8*lane);
  return lit(max(gas,0.)*(.7+.8*uP2))+uC3*stars(p,3.)*(.5+1.3*band);
}
vec3 constellations(vec2 p){
  float cell=mix(.24,.12,uP1),a=loopAngle(),v=0.; vec2 q=p/cell,id=floor(q);
  vec2 pts[9]; bool on[9];
  for(int i=0;i<9;i++){
    vec2 at=id+vec2(float(i%3)-1.,float(i/3)-1.),k=hash22(at+uSeed*5.);
    pts[i]=at+.5+(k-.5)*.75+.05*uMotion*vec2(sin(a+k.x*TAU),cos(a+k.y*TAU));
    on[i]=hash12(at+uSeed+17.)>.25;
    if(on[i]) v+=spot((q-pts[i])*cell,.0035+.003*k.x)*(.8+.2*sin(a*2.+k.y*TAU))+.25*spot((q-pts[i])*cell,.014);
  }
  // Every line lies between neighbours, so each cell draws those that can cross it.
  for(int i=0;i<9;i++) for(int j=i+1;j<9;j++){
    vec2 span=pts[i]-pts[j];
    float key=hash12(floor(pts[i])+floor(pts[j])*1.7+uSeed);
    if(on[i] && on[j] && dot(span,span)<1.4 && key<.42+.4*uP2) v+=.42*lineMask(segmentDistance(q,pts[i],pts[j])*cell,.0007);
  }
  return lit(v)+uC2*.3*stars(p,8.);
}
vec3 nebula(vec2 p){
  float t=turns(),n=drift(p*1.4+uSeed,vec2(.3,.1)*uMotion,t,uSeed,5);
  float m=drift(p*2.4+1.1*n,vec2(-.25,.2)*uMotion,t,uSeed+5.,6);
  float ridge=pow(1.-abs(m),4.),gas=smoothstep(-.6+.5*(.5-uP1),.9,n+.4*m);
  return mix(uBg,uC0,gas)+ramp(.25+.6*gas)*(gas*.55+ridge*gas*(.35+.6*uP2))+uC3*stars(p,5.)*.8;
}
vec3 shootingStars(vec2 p){
  float v=.8*stars(p,3.),wide=halfWidth(); int count=1+int(uP1*5.99);
  for(int i=0;i<6;i++){
    if(i>=count) break;
    float fi=float(i),clock=turns()+fi/float(count),t=fract(clock)*2.2; if(t>1.) continue;
    vec2 k=hash22(vec2(fi+3.,uSeed+5.)),way=normalize(vec2(-1.,-.32-.2*k.y));
    vec2 q=p-(vec2(wide*mix(-.2,1.1,k.x),mix(.05,.5,k.y))+way*t*(.7+.5*uP2));
    float along=-dot(q,way),across=abs(dot(q,vec2(-way.y,way.x)));
    v+=(step(0.,along)*exp(-along*6.)*(1.-smoothstep(.001,.006,across))*1.3+spot(q,.011)*1.6)*sin(t*3.14159);
  }
  return lit(v);
}
vec3 starTrails(vec2 p){
  vec2 q=p-vec2(.08,.04); float r=length(q),v=0.,px=pixel();
  float count=mix(24.,60.,uP1),ring=floor(r*count);
  for(int i=-1;i<=1;i++){
    float id=ring+float(i); vec2 k=hash22(vec2(id,uSeed+3.));
    // The pattern repeats three times around, so a third of a turn closes the loop.
    float ang=fract(atan(q.y,q.x)/TAU*3.+k.x-turns());
    float arc=mix(.1,.75,uP2)*(.5+.5*k.y),d=abs(r-(id+.5+(k.y-.5)*.7)/count);
    v+=(1.-smoothstep(px*.6,px*1.8,d))*step(ang,arc)*smoothstep(0.,arc,ang)*(.35+.65*k.x);
  }
  return lit(v);
}
// Falling pieces that sway and tumble; kind 0 leaves, 1 petals.
vec3 fallers(vec2 p,int kind){
  float a=loopAngle(),t=turns(); vec3 col=uBg; float seed=uSeed+float(kind)*11.;
  for(int j=0;j<3;j++){
    float fj=float(j),s=mix(3.,6.5,uP1)*(1.+fj*.55); vec2 q=p*s+fj*5.3;
    float period=ceil(s*1.4)+1.,column=floor(q.x);
    q.y+=period*(hash12(vec2(column,seed+fj*19.))+t);
    vec2 id=vec2(column,mod(floor(q.y),period))+seed+fj*37.,k=hash22(id),m=hash22(id.yx+51.);
    if(m.x>.5) continue;
    vec2 d=fract(q)-.5-(k-.5)*.3-vec2(.16*sin(a*(1.+floor(2.*k.y))+k.x*TAU),0.);
    d=turn(k.y*TAU+.9*sin(a+k.x*TAU))*d;
    float flip=.35+.65*abs(cos(a*(1.+floor(2.*m.y))+k.x*7.)); d.x/=flip;
    float size=.15+.1*k.x,aa=pixel()*s/size; d/=size;
    float shape,vein=0.;
    if(kind==0){
      float w=.52*(1.-d.y*d.y)*(1.+.12*cos(d.y*19.)); shape=1.-aaStep(w,abs(d.x),aa); shape*=step(abs(d.y),1.);
      vein=(1.-aaStep(.03,abs(d.x),aa))*.5;
    }else{
      float w=.62*sqrt(max(0.,1.-d.y*d.y))*(1.+.35*d.y)-.2*spot(d-vec2(0.,1.),.28); shape=1.-aaStep(w,abs(d.x),aa); shape*=step(abs(d.y),1.);
      vein=.25*(1.-abs(d.x));
    }
    col=mix(col,ramp(.35+.55*m.y)*(.55+.45*flip-vein*.5),shape*(1.-fj*.22));
  }
  return col;
}
vec3 lanterns(vec2 p){
  float a=loopAngle(),t=turns(); vec3 col=mix(uBg,uC0,.4*smoothstep(.5,-.6,p.y));
  for(int j=0;j<3;j++){
    float fj=float(2-j),s=mix(2.6,5.,uP1)*(1.+fj*.8); vec2 q=p*s+fj*9.1;
    float period=ceil(s*1.4)+1.,column=floor(q.x);
    q.y+=period*hash12(vec2(column,uSeed+fj*23.))-period*t;
    vec2 id=vec2(column,mod(floor(q.y),period))+uSeed+fj*41.,k=hash22(id),m=hash22(id.yx+13.);
    if(m.x>.55) continue;
    vec2 d=fract(q)-.5-(k-.5)*.4-vec2(.07*sin(a+k.x*TAU),0.); float size=.1+.06*k.y,aa=pixel()*s/size; d/=size;
    float w=.62+.16*d.y,body=(1.-aaStep(w,abs(d.x),aa))*(1.-aaStep(.85,abs(d.y),aa));
    float flick=.88+.12*sin(a*3.+k.y*TAU);
    vec3 paper=mix(ramp(.55),ramp(.98),spot(d+vec2(0.,.55),.75))*flick;
    col+=uC1*spot(d,2.)*.3*flick/(1.+fj*.4);
    col=mix(col,paper,body*(1.-fj*.18));
  }
  return col;
}
vec3 flock(vec2 p){
  float v=0.,a=loopAngle(),wide=halfWidth()+.5; int count=8+int(uP1*24.);
  for(int i=0;i<32;i++){
    if(i>=count) break;
    float fi=float(i); vec2 k=hash22(vec2(fi+2.,uSeed+3.));
    float group=floor(fi/11.),t=fract(turns()+group*.37),row=mod(fi,11.)-5.;
    vec2 c=vec2(mix(-wide,wide,t)-abs(row)*.05+(k.x-.5)*.03,.12+.1*(group-1.)+row*.028+(k.y-.5)*.03+.03*sin(a+group));
    vec2 q=(p-c)/(.02+.012*k.x);
    float flap=.6*sin(a*8.+k.x*TAU),x=abs(q.x);
    float wing=q.y-flap*x*.7-.25*sin(min(x,1.)*3.1);
    v=max(v,(1.-smoothstep(.09,.28,abs(wing)))*step(x,1.)*(1.-.4*x));
  }
  return solid(v,.92);
}
vec3 skyLight(vec2 p){
  vec2 from=vec2(0.,.62),d=p-from; float a=loopAngle(),ang=atan(d.x,-d.y),r=length(d);
  vec2 way=.35*uMotion*vec2(cos(a),sin(a));
  float rays=.5+.32*snoise(vec3(ang*mix(3.,8.,uP1),uSeed+way.x,way.y))+.25*snoise(vec3(ang*17.,uSeed+4.+way.y,way.x));
  float cloud=drift(p*vec2(1.6,2.6),vec2(.4,0.)*uMotion,turns(),uSeed,5);
  float v=pow(clamp(rays,0.,1.),1.8)*exp(-r*1.15)*1.7+.9*exp(-r*r*9.);
  return mix(uBg,uC0,.5)+lit(v)*.95+uC1*smoothstep(.0,.8,cloud)*.45*smoothstep(-.1,.5,p.y)*(.4+uP2);
}
vec3 patternLook(vec2 p){
  if(uLook==84) return fireflies(p);
  if(uLook==85) return lightStreaks(p);
  if(uLook==86) return warpLight(p);
  if(uLook==87) return starTravel(p);
  if(uLook==88) return milkyWay(p);
  if(uLook==89) return constellations(p);
  if(uLook==90) return nebula(p);
  if(uLook==91) return shootingStars(p);
  if(uLook==92) return starTrails(p);
  if(uLook==93) return fallers(p,0);
  if(uLook==94) return fallers(p,1);
  if(uLook==95) return lanterns(p);
  if(uLook==96) return flock(p);
  return skyLight(p);
}
#elif GROUP == 6
// ---------------------------------------------------- symbols and sound ---
vec3 bethlehemStar(vec2 p){
  vec2 q=p-vec2(0.,.16); float a=loopAngle(),power=.93+.07*sin(a*2.);
  float v=1.2*starLight(q,mix(.08,.2,uP1))*power;
  float ang=atan(q.y,q.x); v+=.25*pow(.5+.5*cos(ang*8.),14.)*exp(-length(q)*7.);
  v+=.35*exp(-abs(q.x)*70.)*step(q.y,0.)*exp(q.y*1.4)*(.5+uP2);
  return lit(v)+uC3*.4*stars(p,2.);
}
vec3 candle(vec2 p,vec2 foot,float width,float tall,bool burning,float k,vec3 col){
  float a=loopAngle(),flick=uMotion*(.5*sin(6.*a+k)+.3*sin(11.*a+2.*k)); vec2 q=p-foot-vec2(0.,tall); float px=pixel();
  float body=(1.-aaStep(width,abs(q.x),px))*(1.-aaStep(0.,q.y,px))*aaStep(-tall,q.y,px);
  float across=clamp(q.x/width,-1.,1.),shade=.35+.5*sqrt(max(0.,1.-across*across));
  vec3 wax=ramp(.5)*shade+(burning?uC3*.55*exp(q.y*16.):vec3(0.)); col=mix(col,wax,body);
  col=mix(col,uBg*.5,(1.-aaStep(.0016,abs(q.x),px))*step(0.,q.y)*step(q.y,.014));
  if(!burning) return col;
  float fh=max(width*2.6,.03)*(1.+.08*flick); vec2 f=(q-vec2(0.,.008))/fh; f.x-=.09*flick*f.y*f.y;
  vec3 light=flame(f,px/fh*2.,1.+.08*flick);
  return col*(1.-.8*clamp(light.r,0.,1.))+light+uC2*.45*spot(q-vec2(0.,fh*.5),width*5.)+uC1*.2*spot(q-vec2(0.,fh*.5),width*13.);
}
vec3 adventCandles(vec2 p){
  // The number of burning candles follows the week.
  float burning=1.+floor(uP1*3.99); vec3 col=mix(uBg,uC0,.4*spot(p,.6));
  for(int i=0;i<4;i++){
    float fi=float(i); col=candle(p,vec2((fi-1.5)*.17,-.36+.02*uP2*mod(fi,2.)),.027,.36-.045*max(0.,burning-fi-1.),fi<burning,fi*2.4,col);
  }
  return col;
}
vec3 candleRow(vec2 p){
  float gap=mix(.17,.07,uP1),id=floor(p.x/gap); vec3 col=uBg;
  for(int i=-2;i<=2;i++){
    float at=id+float(i),k=hash12(vec2(at,uSeed+4.));
    col=candle(p,vec2((at+.5+(k-.5)*.2)*gap,-.5/max(uScale,.05)-.02),gap*.13,.07+.12*k*(.5+uP2),true,k*TAU,col);
  }
  return col;
}
vec3 emptyTomb(vec2 p){
  vec2 c=vec2(-.04,-.06),q=p-c; float a=loopAngle(),r=length(q),px=pixel(),ang=atan(q.y,q.x);
  float rays=.55+.25*sin(ang*11.+a)+.2*sin(ang*17.-a+1.);
  vec3 rock=mix(uBg,uC0,.6)*(.7+.45*octaves(p*4.,uSeed,5));
  vec3 col=rock+ramp(.7)*rays*exp(-max(r-.17,0.)*mix(6.,2.5,uP2))*.8;
  col=mix(col,mix(uC3,vec3(1.),.35),1.-aaStep(.17,r,px*2.));
  // The stone has rolled aside.
  vec2 s=p-c-vec2(.27,-.02); float d=length(s),stone=1.-aaStep(.18,d,px);
  vec3 face=mix(uC0,uC1,.35)*(.35+.3*octaves(s*7.,uSeed+3.,4))+uC2*.7*exp(-abs(d-.175)*50.)*smoothstep(.1,-.18,s.x);
  col=mix(col,face,stone);
  float ground=-.235+.012*snoise(vec3(p.x*4.,uSeed,1.));
  return mix(col,uBg*.6+uC2*.6*exp(-abs(p.x-c.x)*4.)*exp((p.y-ground)*9.),1.-aaStep(ground,p.y,px));
}
float frond(vec2 q,float tall){
  // A stem bending over, with narrow leaflets to both sides.
  float t=clamp(q.y/tall,0.,1.); q.x-=.32*tall*t*t;
  float stem=1.-smoothstep(.002,.005,abs(q.x));
  float reach=.34*tall*sin(3.14159*pow(1.-t*.92,.8)); float u=abs(q.x)/max(reach,.001);
  float leaf=fract((q.y-abs(q.x)*.75)/tall*15.); float w=.42*(1.-u);
  float blades=step(u,1.)*(1.-smoothstep(w,w+.14,abs(leaf-.5)));
  return max(stem,blades)*step(0.,q.y)*step(q.y,tall);
}
vec3 palms(vec2 p){
  float a=loopAngle(),v=0.; vec3 col=uBg+uC0*.6*spot(p+vec2(0.,.4),.8); float wide=halfWidth();
  for(int side=0;side<2;side++) for(int i=0;i<4;i++){
    float fi=float(i); vec2 q=vec2((side==0?p.x:-p.x)+wide*1.02,p.y+.55/max(uScale,.05));
    q=turn(.18+fi*.33+.04*uMotion*sin(a+fi+float(side)*2.))*q;
    float f=frond(q,mix(.45,.8,uP1)*(1.-.08*fi)); col=mix(col,ramp(.35+.17*fi)*(.6+.5*q.y),f);
  }
  return col;
}
vec3 tonguesOfFire(vec2 p){
  float a=loopAngle(); int count=5+int(uP1*6.99); vec3 col=uBg; float wide=.72;
  for(int i=0;i<12;i++){
    if(i>=count) break;
    float fi=float(i),x=(fi+.5)/float(count)*2.-1.,k=hash12(vec2(fi,uSeed+2.));
    float tall=.17+.07*k,flick=uMotion*(.5*sin(5.*a+k*TAU)+.3*sin(9.*a+k*13.));
    vec2 q=(p-vec2(x*wide,.02-.16*x*x+.02*sin(a+k*TAU)))/tall; q.y+=.45; q.x-=.14*flick*q.y*q.y;
    vec3 light=flame(q*vec2(1.25,1.),pixel()/tall*2.+.02*uP2,1.+.08*flick); col+=light+uC1*.3*spot(q-vec2(0.,.4),.9);
  }
  return col;
}
vec3 crown(vec2 p){
  vec2 q=p/mix(.6,1.2,uP1); float x=q.x/.24,px=pixel()/mix(.6,1.2,uP1); float bend=.03*(1.-x*x);
  float tooth=abs(fract((x+1.)*2.5)-.5)*2.; // five points
  float top=.02+(.13+.045*(1.-abs(x)))*pow(tooth<0.?0.:1.-tooth,1.2)-bend,base=-.12-bend;
  float inside=(1.-aaStep(1.,abs(x),px/.24))*(1.-aaStep(top,q.y,px*2.))*aaStep(base,q.y,px);
  float band=inside*(1.-smoothstep(.035,.04,q.y-base)),v=inside*(.5+.25*q.y*6.)+band*.2;
  float glow=0.,gleam=exp(-pow((q.x-mix(-.5,.5,fract(turns()))+q.y*.4)*9.,2.));
  for(int i=0;i<5;i++){
    float at=(float(i)*.4-.8); vec2 c=vec2(at*.24,.045+(.13+.045*(1.-abs(at)))-.03*(1.-at*at));
    float d=length(q-c); v=max(v,1.-aaStep(.015,d,px)); glow+=spot(q-c,.04);
    v+=.5*(1.-aaStep(.009,length(q-vec2(at*.24,base+.02)),px))*inside;
  }
  vec3 metal=ramp(clamp(.45+.4*v+.3*gleam,0.,1.))*clamp(v+gleam*.4*inside,0.,1.3);
  return uBg+metal+uC1*(.35*glow+.35*spot(q,.3)*(.4+uP2));
}
vec3 trinityKnot(vec2 p){
  float s=mix(.75,1.5,uP1); vec2 q=p/s+vec2(0.,.025); float px=pixel()/s,r=.19,v=0.,glow=0.,d[3];
  for(int i=0;i<3;i++) d[i]=length(turn(float(i)*2.0943951)*q-vec2(0.,-r*.57735))-r;
  // Three circles through each other's centers; only the parts inside a neighbour belong to the knot.
  for(int i=0;i<3;i++){
    int next=(i+1)%3,last=(i+2)%3; float inside=step(min(d[next],d[last]),.012);
    float under=(1.-aaStep(.021,abs(d[next]),px))*step(length(q),r*.8);
    v=max(v,(1.-aaStep(.011,abs(d[i]),px))*inside*(1.-under)); glow=max(glow,exp(-abs(d[i])*36.)*inside);
  }
  float circle=abs(length(q)-r*.72),over=smoothstep(.016,.024,min(min(abs(d[0]),abs(d[1])),abs(d[2])));
  v=max(v,(1.-aaStep(.007,circle,px))*over*uP2);
  return lit((v+.25*glow)*(.85+.15*sin(atan(q.y,q.x)-loopAngle())));
}
// A pane has its own phase and transmission. Only its illumination changes over time.
float paneLight(float pane,float band){
  vec2 seed=hash22(vec2(pane+17.,band+3.)+uSeed);
  float phase=TAU*seed.x;
  float t=loopAngle();
  float light=sin(phase+t)+.28*sin(2.*t+TAU*seed.y);
  return clamp(.45+.35*(seed.y-.5)+mix(.32*sin(phase),.97*light,uP2),0.,1.);
}

vec3 tracery(vec2 p){
  p/=.47;
  float r=length(p),px=.54*pixel()/.47;
  float halo=exp(-abs(r-1.)*42.);
  vec3 wall=uBg+uC0*(.82*halo+.35*exp(-r*r))+.13*uC2*halo*halo;
  if(r>1.+px) return wall;

  // Fold into radial sectors with a second, staggered row of round windows.
  float count=6.+floor(10.*uP1+.5),stepAngle=TAU/count;
  float sector=atan(-p.y,-p.x)/stepAngle;
  float id=floor(sector+.5),a=abs(sector-id)*stepAngle;
  float b=.5*stepAngle-a;
  float side=r*sin(b),along=r*cos(a);
  float petalRadius=.43*sin(.5*stepAngle);
  float petal=length(vec2(r*sin(a),along-.43))/petalRadius;
  // The straight sides meet the cap at the tangent points.
  float petalEdge=r<.43*cos(.5*stepAngle)?side:(1.-petal)*petalRadius;
  float outerRadius=min(.164,.58*sin(.5*stepAngle));
  float outer=length(vec2(r*sin(b),r*cos(b)-.71))/outerRadius;
  float w=.0035+.015*layerRow(3).w;
  float seam=min(abs(r-.29),abs(r-.14));
  float transmission=0.,light=0.;
  float innerId=mod(id,count),outerId=mod(floor(sector),count);

  if(r<.14){
    seam=min(seam,min(abs(r-.045),abs(r-.079)));
    // The core and its ring dim together, with a small delay in the glass.
    transmission=r<.045?1.04:.91;
    float phase=loopAngle()+TAU*hash12(vec2(uSeed,6.));
    light=.67+.46*uP2*(2.-uP2)*cos(phase+(r<.045?0.:.45));
  }else if(r<.29){
    seam=min(seam,side);
    transmission=1.;
    light=.19+.84*paneLight(innerId,1.);
  }else if(petalEdge>=0.){
    seam=min(seam,min(petalEdge,abs(petal-.39)*petalRadius));
    transmission=petal<.39?.94:1.;
    light=.22+.88*paneLight(innerId,petal<.39?8.:2.);
  }else if(outer<1.){
    seam=min((1.-outer)*outerRadius,abs(outer-.45)*outerRadius);
    transmission=outer<.45?1.06:.93;
    light=.025+.94*paneLight(outerId,outer<.45?9.:3.);
  }else if(r<.886){
    // Each outer roundel sits inside a separate four-sided pane.
    seam=min(min(-petalEdge,(outer-1.)*outerRadius),min(.886-r,r*sin(a)));
    transmission=.44;
    light=paneLight(outerId,4.);
  }else{
    // Radial joints coincide with the boundaries of the independently lit tiles.
    const float tilesPerRoundel=2.;
    float tile=sector*tilesPerRoundel;
    float joint=r*sin(abs(fract(tile+.5)-.5)*stepAngle/tilesPerRoundel);
    seam=min(min(abs(r-.886),abs(r-.967)),joint);
    transmission=.79;
    light=paneLight(mod(floor(tile),count*tilesPerRoundel),5.);
  }

  // Spread a few split panes around each row. Variation selects their positions
  // independently of time, so the boundaries stay fixed throughout the loop.
  bool inner=r>.14 && (r<.29 || petalEdge>=0.);
  if(inner || outer<1.){
    float pane=inner?innerId:outerId;
    float splits=max(2.,floor(count*(inner?.30:.20)+.5));
    float variation=floor(layerRow(9).w*10.+.5);
    float offset=floor(count*fract(variation*(inner?.381966:.618034)+(inner?.27:.73)));
    if(mod(pane*splits+offset,count)<splits){
      // Follow the radial axis through both the inset and its surrounding glass.
      float axis=inner?id:floor(sector)+.5;
      float halfPane=aaStep(0.,r*sin((sector-axis)*stepAngle),px);
      float phase=loopAngle()+TAU*hash12(vec2(pane+uSeed,inner?11.:12.));
      float split=mix(cos(phase+2.35),cos(phase),halfPane);
      light=mix(light,.5+.5*split,uP2*(2.-uP2));
    }
  }

  // Light gathers inside the glass. Keep the lead silhouette at pixel resolution.
  float inset=max(seam-w,0.);
  float bevel=smoothstep(0.,.019+px,inset);
  float grain=hash12(floor(p*480.))-.5;
  float ripple=.045*snoise(vec3(p*33.,1.))+.024*snoise(vec3(p*89.,4.));
  float energy=transmission*light;
  float value=energy*(.54+.46*bevel+ripple+.04*grain);
  vec3 glass=mix(uC0*.62,uC1,smoothstep(.04,.44,value));
  glass=mix(glass,uC2,smoothstep(.22,.77,value));
  glass=mix(glass,uC3,smoothstep(.81,1.08,value));

  // A luminous band follows the centre of each annulus; smaller panes catch a fine reflection.
  float band=abs(inset-.022);
  if(r<.14 && r>.079) band=abs(r-.1095);
  else if(r>.29 && petalEdge>=0. && petal>.39) band=abs(petal-.695)*petalRadius;
  else if(r>.29 && petalEdge<0. && outer>.45 && outer<1.) band=abs(outer-.725)*outerRadius;
  float glow=exp(-band*48.);
  float glint=exp(-abs(inset-.009)*210.);
  vec3 radiance=mix(uC2,uC3,smoothstep(.35,1.,energy));
  glass+=(1.-glass)*radiance*min(energy,1.)*(.48*glow+.19*glint+.05*bevel);
  vec3 metal=uBg*.6+uC0*.21;
  vec3 col=mix(metal,glass,aaStep(w,seam,px));
  vec3 rim=mix(uC1,uC2,.4)*(.52+.48*exp(-abs(r-.985)*110.));
  col=mix(col,rim,aaStep(.97,r,px));
  return mix(col,wall,aaStep(1.,r,px));
}
vec3 pulseRings(vec2 p){
  float d=length(p),v=0.; int count=4+int(uP1*5.99);
  for(int i=0;i<10;i++){
    if(i>=count) break;
    float fi=float(i),t=fract(fi/float(count)+turns()),energy=max(audioBand(fi/float(count)),.25);
    v+=((1.-smoothstep(.001,.004+.012*energy*(.4+uP2),abs(d-t*.62)))+.25*exp(-abs(d-t*.62)*30.))*(1.-t)*energy*1.4;
  }
  return lit(v+.6*spot(p,.06+.08*audioBand(.05)));
}
vec3 waveField(vec2 p){
  vec3 col=uBg; float a=loopAngle();
  for(int i=0;i<16;i++){
    float k=float(i)/15.,y=mix(.12,-.5,pow(k,1.4)),x=p.x*(1.9-1.2*k);
    float energy=max(audioBand(abs(fract(x*.4+.5)-.5)*2.),.18);
    float h=(sin(x*7.+a+k*9.)*.5+sin(x*13.-a*2.+k*15.)*.35+.5)*energy*(.02+.075*k)*(.5+uP1);
    float d=p.y-y-h; col=mix(col,uBg+uC0*.2*k,1.-aaStep(0.,d,pixel()));
    col+=ramp(.35+.6*k)*(1.-smoothstep(.0008,.0018+.0025*k,abs(d)))*(.3+.8*k)+uC1*.1*uP2*exp(-abs(d)*50.)*k;
  }
  return col;
}
vec3 speaker(vec2 p){
  float bass=max(audioBand(.03),.06+.03*sin(loopAngle()*4.)),s=mix(.2,.42,uP1); vec2 q=p/s; float d=length(q),px=pixel()/s;
  float push=1.+.14*bass,v=0.;
  v+=(1.-aaStep(.03,abs(d-1.),px))*.9+(1.-aaStep(.012,abs(d-.84*mix(1.,push,.4)),px))*.6;
  float cone=(1.-aaStep(.8,d,px))*(.12+.2*d+.3*bass*(1.-d));
  cone*=.85+.15*cos(d*(60.+40.*uP2)*3.14159*.2/push); v+=cone;
  float cap=1.-aaStep(.27*push,d,px); v=mix(v,.55+.5*spot(q-vec2(-.08,.1),.16)+.4*bass,cap);
  return lit(v+.4*bass*exp(-abs(d-1.)*5.)*step(1.,d));
}
vec3 patternLook(vec2 p){
  if(uLook==98) return bethlehemStar(p);
  if(uLook==99) return adventCandles(p);
  if(uLook==100) return candleRow(p);
  if(uLook==101) return emptyTomb(p);
  if(uLook==102) return palms(p);
  if(uLook==103) return tonguesOfFire(p);
  if(uLook==104) return crown(p);
  if(uLook==105) return trinityKnot(p);
  if(uLook==106) return tracery(p);
  if(uLook==107) return pulseRings(p);
  if(uLook==108) return waveField(p);
  return speaker(p);
}
#endif

#if GROUP == 0
vec3 lookOf(vec2 p){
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
  return lookOrbit(p);
}
#elif GROUP == 1
vec3 lookOf(vec2 p){ return studioLook(p)*uIntensity; }
#elif GROUP >= 3
vec3 lookOf(vec2 p){ return patternLook(p)*uIntensity; }
#endif

vec2 turned(vec2 p){
  float a=layerRow(9).z,c=cos(a),s=sin(a);
  return mat2(c,s,-s,c)*p;
}
// The loudest part of all sound, the bass, the middle or the high tones.
float heard(int band){
  float bass=max(params.bands[0].x,params.bands[0].y);
  float mids=max(max(params.bands[0].z,params.bands[0].w),params.bands[1].x);
  float highs=max(max(params.bands[1].y,params.bands[1].z),params.bands[1].w);
  return clamp(band==1?bass:band==2?mids:band==3?highs:max(bass,max(mids,highs)),0.,1.);
}

#if GROUP == 2
// Effects with one color, sound shapes, images and video.
vec4 layerColor(vec2 p,vec4 fx,vec4 pos){
  vec3 tint=layerRow(2).rgb;
  vec2 local=turned(p-stagePoint(pos.xy));
  float alpha;
  if(fx.x==23.){
    if(tint.y<=0.) return vec4(0.);
    float aspect=tint.x*tint.z/tint.y;
    vec2 uv=local*vec2(1./aspect,-1.)/max(.02,fx.z*2.)+.5;
    if(any(lessThan(uv,vec2(0.))) || any(greaterThan(uv,vec2(1.)))) return vec4(0.);
    return textureLod(sampler2DArray(mediaTexture,mediaSampler),vec3(uv*tint.xy,pos.w),0.);
  }
  float pace=params.phase*fx.w;
  if(fx.x>=19.){
    alpha=audioShape(int(fx.x),local,fx.z,pace);
    tint=mix(uC2,tint,clamp(alpha,0.,1.));
  }else if(fx.x==17.){
    return baubles(local,fx.z,pace,tint,uSeed);
  }else if(fx.x==18.){
    return garland(local,fx.z,pace,tint,uSeed);
  }else{
    alpha=layerMask(int(fx.x),local,fx.z,pace,uSeed);
  }
  return vec4(tint,alpha);
}
#else
vec4 layerColor(vec2 p,vec4 fx,vec4 pos){
  // The layer's own size works on top of the scale of the whole design; the middle keeps it as it is.
  uScale=params.scale*exp2((fx.z-.5)*4.);
  float ca=cos(uAngle),sa=sin(uAngle);
  p=(mat2(ca,sa,-sa,ca)*turned(p-stagePoint(pos.xy)))/max(uScale,.05);
  return vec4(lookOf(p),1.);
}
#endif

void main(){
  vec4 fx=layerRow(0),pos=layerRow(1),look=layerRow(3),mood=layerRow(9),sound=layerRow(10);
  float index=float(layerIndex);
  uBg=layerRow(4).rgb; uC0=layerRow(5).rgb; uC1=layerRow(6).rgb; uC2=layerRow(7).rgb; uC3=layerRow(8).rgb;
  uLook=int(look.x); uP1=look.y; uP2=look.z;
  uPhase=fract(params.phase*fx.w);
  uScale=params.scale;
#if GROUP == 2
  uSeed=params.seed+(index-1.)*17.+mood.w;
#else
  uSeed=params.seed+index*5.3+mood.w;
#endif
  vec2 frag=vec2(gl_FragCoord.x,uRes.y-gl_FragCoord.y);
  vec4 color=layerColor((frag-.5*uRes)/uRes.y,fx,pos);
  color.rgb=mix(vec3(.5),color.rgb,mood.y)*mood.x;
  // Silence dims a reacting layer, sound lifts it. Only the light moves: scaling with sound reads as a glitch.
  color.rgb*=mix(1.,.3+1.3*heard(int(sound.y)),sound.x);
  outColor=vec4(max(color.rgb,0.),clamp(fx.y*color.a,0.,1.));
}
