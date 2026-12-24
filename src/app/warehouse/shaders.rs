//! GLSL for the hall. `Q` is the level: 0 light, 1 smooth, 2 high, 3 ultra.

/// Places on the maps that cover the hall floor: [`AIR_FS`] and [`GROUND_FS`].
/// Noise comes from a small texture: r, g = random values (g shifted, for a third dimension), b = three octaves added up.
pub const NOISE: &str = r#"
uniform sampler2D u_noise;
const float REACH = 40.0;
float noise(vec2 p){
  vec2 i=floor(p), f=fract(p);
  f=f*f*(3.0-2.0*f);
  return texture(u_noise,(i+f+0.5)/256.0).r;
}
float speck(vec3 p){
  vec3 i=floor(p), f=fract(p);
  f=f*f*(3.0-2.0*f);
  vec2 v=textureLod(u_noise,(i.xy+vec2(37.0,17.0)*i.z+f.xy+0.5)/256.0,0.0).rg;
  return mix(v.x,v.y,f.z);
}
float fbm(vec2 p){
  return texture(u_noise,p/64.0).b;
}
"#;
/// Light, shadow, dirt and ground fog, shared by the hall and its floor.
/// `u_air`: left half = light of the floor strips and (alpha) fog, right half = light of the lamps.
pub const LIT: &str = r#"
uniform vec3 u_eye;
uniform float u_time;
uniform float u_calm;
uniform mat4 u_svp;
uniform highp sampler2DShadow u_shadow;
uniform sampler2D u_air;
uniform vec4 u_lp[16];
uniform vec3 u_lc[16];
uniform int u_nl;
const vec3 L = vec3(-0.36, 0.80, 0.48);
const vec3 DARK = vec3(0.0009, 0.0011, 0.0013);
const vec3 RUST = vec3(0.095, 0.036, 0.013);
const vec3 DUST = vec3(0.080, 0.075, 0.067);
vec4 air(vec2 p, float half_){
  vec2 u=clamp(p/REACH+0.5,0.004,0.996);
  return texture(u_air,vec2((u.x+half_)*0.5,u.y));
}
float turn(){
  return fract(52.9829189*fract(dot(gl_FragCoord.xy,vec2(0.06711056,0.00583715))))*6.283;
}
float shadow(vec3 w, vec3 n){
  vec4 q=u_svp*vec4(w+n*0.05,1.0);
  vec3 p=q.xyz*0.5+0.5;
  p.z-=0.0015;
#if Q<2
  return texture(u_shadow,p);
#else
  const int N=Q==2?2:8;
  float s=0.0, a=turn();
  float R=Q==2?0.0009:0.0020;
  for(int i=0;i<N;i++){
    float b=a+float(i)*(Q==2?3.1416:2.3999), r=R*sqrt((float(i)+0.5)/float(N));
    s+=texture(u_shadow,p+vec3(cos(b)*r,sin(b)*r,0.0));
  }
  return s/float(N);
#endif
}
// how much of the soft light from above gets here: corners and floors under things stay dark
float open_sky(vec3 w, vec3 n, float sh){
#if Q<2
  return 0.50+0.50*sh;
#else
  vec4 q=u_svp*vec4(w+n*0.12,1.0);
  vec3 p=q.xyz*0.5+0.5;
  p.z-=0.004;
  const int N=Q==2?2:8;
  float s=0.0, a=turn()+1.6;
  for(int i=0;i<N;i++){
    float r=0.026*sqrt((float(i)+0.5)/float(N)), b=a+float(i)*(Q==2?3.1416:2.3999);
    s+=texture(u_shadow,p+vec3(cos(b)*r,sin(b)*r,0.0));
  }
  return 0.22+0.78*s/float(N);
#endif
}
vec3 lamps(vec3 w, vec3 n){
#if Q<2
  return air(w.xz,1.0).rgb*0.75/(1.0+w.y*w.y*0.25);
#else
  vec3 c=vec3(0.0);
  for(int i=0;i<u_nl;i++){
    vec3 d=u_lp[i].xyz-w;
    float r2=dot(d,d);
    c+=u_lc[i]*(0.25+0.75*max(dot(n,d)*inversesqrt(r2),0.0))/(0.6+r2*1.1);
  } return c;
#endif
}
// low fog on the ground. `light` = what shines on it, `keep` 0..1 = how much gets through anyway
vec3 mist(vec3 c, vec3 w, vec3 light, float keep){
  vec3 d=normalize(u_eye-w);
  float len=max(1.05-w.y,0.0)/max(d.y,0.18);
  float f=1.0-exp(-air(w.xz+d.xz*len*0.45,0.0).a*0.42*len);
  f=clamp(f,0.0,0.78)*(1.0-keep);
  c=mix(c,vec3(0.0034,0.0041,0.0046)+light*0.075,f);
  float far=smoothstep(12.5,25.0,length(w.xz*vec2(0.90,0.92)));
  return mix(c,DARK+light*0.01,far*0.94);
}
"#;
/// Small map of the hall, drawn anew for every picture: light of the strips, light of the lamps, fog with the wakes of the vehicles.
pub const AIR_FS: &str = r#"
in vec2 uv;
out vec4 o;
uniform float u_time;
uniform float u_calm;
uniform vec4 u_lp[16];
uniform vec3 u_lc[16];
uniform int u_nl;
uniform vec4 u_sg[32];
uniform vec3 u_sc[32];
uniform int u_ns;
uniform vec4 u_cr[8];
uniform int u_nc;
float seg(vec2 p, vec4 s){
  vec2 d=s.zw-s.xy, q=p-s.xy;
  q-=d*clamp(dot(q,d)/dot(d,d),0.0,1.0);
  return dot(q,q);
}
void main(){
  if(uv.x>0.5){
    vec2 p=vec2(uv.x*2.0-1.5,uv.y-0.5)*REACH;
    vec3 c=vec3(0.0);
    for(int i=0;i<u_nl;i++){
      vec2 d=u_lp[i].xz-p;
      c+=u_lc[i]/(0.6+(dot(d,d)+u_lp[i].y*u_lp[i].y)*1.1);
    } o=vec4(c,1.0);
    return;
  }
  vec2 p=vec2(uv.x*2.0-0.5,uv.y-0.5)*REACH;
  vec3 g=vec3(0.0);
  for(int i=0;i<u_ns;i++) g+=u_sc[i]/(1.0+seg(p,u_sg[i])*2.2);
  float t=u_time*(1.0-u_calm), k=1.0;
  vec2 q=p, bend=vec2(0.0);
  for(int i=0;i<u_nc;i++){
    vec2 r=q-u_cr[i].xy, h=u_cr[i].zw;
    float a=dot(r,h), b=dot(r,vec2(-h.y,h.x));
    float e=length(vec2(a<0.0?a*0.36:a,b));
    k*=mix(0.10,1.0,smoothstep(0.55,1.75,e));
    k+=0.65*exp(-pow((e-1.85)*2.6,2.0));
    bend+=vec2(-r.y,r.x)*exp(-e*1.1)*0.7;
  }
  q+=bend;
  float n=fbm(q*0.40+vec2(t*0.045,t*0.021))*0.65+noise(q*1.15-vec2(t*0.09,t*-0.05))*0.35;
  o=vec4(g,(0.04+0.62*smoothstep(0.36,0.74,n))*k);
}
"#;
/// The floor itself, drawn once: stained concrete slabs with joints, cracks and worn lane paint (square root of the colour), alpha = wet.
pub const GROUND_FS: &str = r#"
in vec2 uv;
out vec4 o;
uniform vec4 u_sg[32];
uniform int u_nb;
float line(float x,float w){
  float d=abs(fract(x-0.5)-0.5), f=fwidth(x);
  return 1.0-smoothstep(w,w+f*1.3,d);
}
void main(){
  vec2 p=(uv-0.5)*REACH;
  float n1=fbm(p*0.33), n2=fbm(p*1.7+3.0), n3=noise(p*9.0);
  vec3 a=vec3(0.0092,0.0094,0.0094)*(0.18+1.40*n1)*(0.55+0.80*n2)*(0.80+0.40*n3);
  a*=1.0-0.60*smoothstep(0.50,0.68,fbm(p*0.21+17.0));
  a=mix(a,vec3(0.0052,0.0020,0.0007),smoothstep(0.56,0.74,fbm(p*0.47+41.0))*0.6);
  vec2 warp=vec2(noise(p*1.3),noise(p*1.3+9.0))*0.9;
  float cr=noise(p*0.42+warp*0.55+5.0);
  float crack=(1.0-smoothstep(0.003,0.013,abs(cr-0.5)))*smoothstep(0.42,0.60,noise(p*0.30+50.0));
  float j=max(line(p.x/4.6+0.5,0.004),line(p.y/4.6+0.5,0.004));
  a*=(1.0-0.70*crack)*(1.0-0.60*j);
  float wet=smoothstep(0.575,0.615,fbm(p*0.27+vec2(31.0,4.0)))*(1.0-0.5*crack)*(1.0-0.5*j);
  a*=1.0-0.55*wet;
  float paint=0.0;
  for(int i=0;i<u_nb;i++){
    vec2 d=u_sg[i].zw-u_sg[i].xy, q=p-u_sg[i].xy;
    float e=length(q-d*clamp(dot(q,d)/dot(d,d),0.0,1.0));
    paint=max(paint,1.0-smoothstep(0.038,0.055,abs(e-0.97)));
  }
  paint*=smoothstep(0.38,0.62,fbm(p*2.3+70.0))*(1.0-crack);
  a=mix(a,vec3(0.050,0.046,0.034),paint*0.60);
  o=vec4(sqrt(a*16.0),wet);
}
"#;
pub const VS: &str = r#"
layout(location=0) in vec3 a_s;
layout(location=1) in vec3 a_n;
layout(location=2) in vec4 i_p;
layout(location=3) in vec4 i_h;
layout(location=4) in vec4 i_c;
layout(location=5) in vec4 i_k;
layout(location=6) in vec4 i_x;
uniform mat4 u_vp;
uniform float u_mirror;
uniform float u_time;
uniform float u_calm;
out vec3 v_w;
out vec3 v_n;
out vec3 v_l;
out vec3 v_ln;
flat out vec4 v_h;
flat out vec4 v_c;
flat out vec4 v_k;
flat out vec4 v_x;
void main(){
  float r=i_h.w;
  vec3 l=a_s*(i_h.xyz-r)+a_n*r;
  int k=int(i_k.x+0.5);
  if(k==9){
    float t=mix(1.0,i_k.z,l.y/i_h.y*0.5+0.5);
    l.xz-=sign(l.xz)*(1.0-t)*min(i_h.x,i_h.z);
  }
  // hulls get slanted sides
  float c=cos(i_p.w), s=sin(i_p.w), ct=cos(i_x.x), st=sin(i_x.x);
  mat3 m=mat3(c,0.0,-s, 0.0,1.0,0.0, s,0.0,c)*mat3(ct,st,0.0, -st,ct,0.0, 0.0,0.0,1.0);
  v_l=l;
  v_ln=a_n;
  v_w=m*l+i_p.xyz;
  if(k==14){
    float t=u_time*(1.0-u_calm)*0.10, e=i_k.y*6.283;
    v_w+=vec3(sin(t*1.3+e*3.0)*0.55,sin(t*0.9+e*5.0)*0.35-0.1,cos(t*1.1+e*7.0)*0.55);
  }
  v_n=m*a_n;
  v_h=i_h;
  v_c=i_c;
  v_k=i_k;
  v_x=i_x;
  vec3 w=v_w;
  w.y*=u_mirror;
  gl_Position=u_vp*vec4(w,1.0);
}
"#;
pub const FS: &str = r#"
in vec3 v_w;
in vec3 v_n;
in vec3 v_l;
in vec3 v_ln;
flat in vec4 v_h;
flat in vec4 v_c;
flat in vec4 v_k;
flat in vec4 v_x;
out vec4 o;
float rr(vec2 p, vec2 b, float r){
  vec2 d=abs(p)-b+r;
  return length(max(d,0.0))+min(max(d.x,d.y),0.0)-r;
}
float fill(float d){
  float w=fwidth(d)+1e-5;
  return clamp(0.5-d/w,0.0,1.0);
}
float band(float a, float lo, float hi){
  return step(lo,a)*step(a,hi);
}
vec3 tint(int t){
  return t==0?vec3(0.30,0.46,0.62):t==1?vec3(0.50,0.42,0.24):t==2?vec3(0.18,0.44,0.40):t==3?vec3(0.33,0.31,0.60):t==4?vec3(0.52,0.27,0.40):t==5?vec3(0.36,0.42,0.20):vec3(0.33,0.34,0.35);
}
// a tired tube: long steady stretches, now and then a slow dip (never faster than twice a second)
float tired(float s){
  float t=u_time*(1.0-u_calm)+s*13.0;
  float a=noise(vec2(t*0.35,s*7.0)), b=noise(vec2(t*2.0,s*3.0));
  return mix(1.0,0.30+0.70*b,smoothstep(0.55,0.75,a));
}
vec3 sky(vec3 r){
  return mix(vec3(0.003),vec3(0.050,0.058,0.064),smoothstep(-0.1,0.9,r.y))+vec3(0.34,0.40,0.44)*smoothstep(0.93,1.0,sin(r.x*5.0+r.z*2.3))*smoothstep(0.2,0.8,r.y)*0.30;
}
void main(){
  int k=int(v_k.x+0.5);
  vec3 n=normalize(v_n), ln=normalize(v_ln), a=v_c.rgb, e=vec3(0.0);
  vec3 h=v_h.xyz;
  float wear=v_x.y, t=u_time*(1.0-u_calm);
  // things made of light only
  if(k==4){
    float y=v_l.y/h.y*0.5+0.5;
    float sweep=exp(-pow((y-fract(t*0.22+v_w.z*0.13))*26.0,2.0));
    o=vec4(a*v_c.a*(0.10+0.55*pow(1.0-y,2.2)+0.55*sweep),1.0);
    return;
  }
  if(k==13){
    float y=v_l.y/h.y*0.5+0.5, x=abs(v_l.x/h.x);
    float w=mix(1.0,0.62,y);
    o=vec4(a*v_c.a*pow(max(1.0-x/w,0.0),1.6)*(0.35+0.65*y)*(0.75+0.5*noise(vec2(v_l.x*1.6+t*0.05,v_l.y*0.5-t*0.03))),1.0);
    return;
  }
  if(k==14){
    vec3 l=air(v_w.xz,1.0).rgb+air(v_w.xz,0.0).rgb*0.5/(1.0+v_w.y*v_w.y*3.0);
    o=vec4((l*0.30+vec3(0.006))*v_c.a,1.0);
    return;
  }
  if(k==11){
    // laser marks on the floor: 0 where it will stop, 1 scan fan of a safety scanner, 2 halted
    vec2 p=v_l.xz;
    float r=length(p), an=atan(p.y,p.x), deg=an*57.29578;
    int m=int(v_k.y+0.5);
    float g=0.0;
    if(m==0){
      g=fill(abs(r-0.86)-0.006)*0.8;
      float s5=abs(fract(deg/10.0+0.5)-0.5)*10.0, s45=abs(fract(deg/90.0+0.5)-0.5)*90.0;
      g+=fill(s5*0.01745*r-0.006)*band(r,0.92,0.98)*0.7;
      g+=fill(s45*0.01745*r-0.008)*band(r,0.98,1.20);
      g+=fill(abs(max(abs(p.x),abs(p.y))-0.16)-0.005)*step(0.07,min(abs(p.x),abs(p.y)))*0.9;
    } else if(m==1){
      float beam=sin(t*3.1+v_k.z)*1.05;
      float in_=smoothstep(1.25,1.15,abs(an));
      float far=1.0-r/h.x;
      g=in_*max(far,0.0)*(0.05+exp(-pow((an-beam)*16.0,2.0))*0.9*max(far,0.0)+fill(abs(r-h.x*0.86)-0.005)*0.5/max(far,0.05)*0.14);
    } else {
      g=fill(abs(r-1.26)-0.006)*0.8;
      float s=abs(fract(deg/15.0+0.5)-0.5)*15.0;
      g+=fill(s*0.01745*r-0.008)*band(r,1.31,1.40);
    }
    o=vec4(a*v_c.a*g*(0.50+0.5*noise(v_w.xz*7.0)),1.0);
    return;
  }
  if(k==3){
    vec3 c=a*v_c.a*(v_k.y>1.5?tired(v_k.y):1.0);
    o=vec4(mist(c,v_w,c*0.05,0.6),1.0);
    return;
  }
  if(k==7){
    // electroluminescent strip in the floor, worn where nobody drives any more
    float q=v_l.x+v_k.z;
    float p=v_k.w*pow(0.5+0.5*sin(q*1.5-t*5.0),18.0);
    float worn=v_k.w>0.01||v_c.a>1.0?1.0:0.10+0.90*smoothstep(0.32,0.56,noise(v_w.xz*3.1));
    vec3 c=mix(a,vec3(1.0),0.08+0.5*p)*v_c.a*(1.0-0.25*v_k.w+1.5*p)*worn;
    o=vec4(mist(c,v_w,c*0.05,0.45),1.0);
    return;
  }
  if(k==12){
    // a dying screen: lines, a stain, one cursor
    vec2 p=v_l.xy/h.xy;
    if(ln.z>0.6){
      float sc=0.7+0.3*sin(v_l.y*260.0);
      float cur=band(p.x,-0.72,-0.60)*band(p.y,0.52,0.74)*step(0.5,fract(t*0.55)+u_calm);
      float hurt=smoothstep(0.62,0.70,noise(p*vec2(1.3,2.4)+v_k.y*9.0));
      o=vec4(mist(a*(0.055*sc*(1.0-0.35*dot(p,p))*(1.0-hurt)+cur*1.7)*v_c.a*tired(v_k.y),v_w,vec3(0.0),0.5),1.0);
      return;
    } a=vec3(0.012);
  }
  float gloss=0.12, metal=0.0;
  vec3 np=(k==1||k==2||k==9||k==10||k==15)?v_l+v_k.y*31.0:v_w;
  if(k==9){
    n=normalize(cross(dFdx(v_w),dFdy(v_w)));
    if(dot(n,u_eye-v_w)<0.0) n=-n;
    metal=0.75;
    gloss=0.7;
    float top=step(0.5,abs(v_ln.y)), side=step(0.5,abs(v_ln.z));
    if(v_k.y>0.01){
      // panel seams, screws and the maker's plate
      float s=abs(abs(v_l.x+0.06*h.x)-h.x*0.42);
      s=min(s,abs(abs(v_l.z)-h.z*0.66)+(1.0-top)*9.0);
      a*=1.0-0.75*fill(s-0.0045);
      vec2 q=abs(vec2(abs(v_l.x+0.06*h.x),abs(v_l.z)))-vec2(h.x*0.42,h.z*0.66);
      a*=1.0-0.6*top*fill(abs(length(q+0.045)-0.012)-0.004);
      vec2 u=(v_l.xy-vec2(-h.x*0.70,0.0))/vec2(0.085,0.030);
      float pl=side*step(max(abs(u.x),abs(u.y)),1.0);
      a=mix(a,vec3(0.16,0.165,0.17),pl);
      a*=1.0-pl*0.8*step(0.45,fract(u.y*2.0))*step(noise(vec2(floor(u.x*9.0),floor(u.y*2.0))),0.72)*step(abs(u.x),0.85);
    }
  } else if(k==1){
    // data cartridge: a metal slab with bezel, handle, label strip and one small light
    metal=0.45;
    gloss=0.35;
    int kd=int(v_k.z+0.5);
    a*=0.80+0.4*v_k.y;
    if(ln.z>0.7){
      vec2 p=v_l.xy;
      float in_=fill(rr(p,h.xy*vec2(0.88,0.90),0.02));
      a*=mix(1.35,0.80,in_);
      vec2 q=p-vec2(0.0,h.y*0.56);
      float hd=rr(q,vec2(h.x*0.52,h.y*0.105),h.y*0.09);
      a*=1.0-0.75*fill(rr(q+vec2(0.0,0.020),vec2(h.x*0.60,h.y*0.17),0.02));
      a=mix(a,vec3(0.21,0.215,0.22)*(0.75+0.5*smoothstep(-h.y*0.1,h.y*0.1,q.y)),fill(hd));
      vec2 b=vec2(h.x*0.52,h.y*0.30), c=vec2(-h.x*0.22,-h.y*0.18);
      vec2 u=(p-c)/b;
      float lab=fill(rr(p-c,b,0.012));
      vec3 lc=tint(kd)*(0.72+0.5*noise(p*38.0+v_k.y*50.0));
      float ink;
      if(kd==0) ink=max(fill(abs(u.x+0.15)*0.9+u.y-0.25),fill(abs(u.x-0.35)*0.9+u.y+0.05))*step(-0.6,u.y)+fill(length(u-vec2(0.45,0.45))-0.16);
      else if(kd==1) ink=step(abs(u.x),0.65)*fill(abs(u.y-0.45)-0.10)+step(abs(u.x),0.65)*fill(abs(u.y)-0.10)+step(abs(u.x+0.2),0.45)*fill(abs(u.y+0.45)-0.10);
      else if(kd==2) ink=fill(abs(abs(u.x)-0.62+abs(u.y)*0.7)-0.12)*step(abs(u.y),0.60)+fill(abs(u.x-u.y*0.25)-0.08)*step(abs(u.y),0.65);
      else if(kd==3) ink=step(abs(u.x),0.72)*fill(abs(u.y)-(0.18+0.45*abs(sin(floor((u.x+0.72)/0.29)*2.1+0.9))))*step(0.42,fract((u.x+0.72)/0.29));
      else if(kd==4) ink=fill(max(-u.x-0.35,abs(u.y)*1.1+u.x*0.75-0.45));
      else if(kd==5) ink=step(abs(u.y),0.8)*step(abs(u.x-0.14*sign(fract(u.y*2.0)-0.5)),0.13)+fill(abs(length(u-vec2(0.0,-0.55))-0.16)-0.05);
      else ink=fill(abs(max(abs(u.x),abs(u.y))-0.42)-0.08);
      lc=mix(lc,vec3(0.012),clamp(ink,0.0,1.0)*0.9);
      a=mix(a,lc,lab*(0.94-0.55*smoothstep(0.55,0.75,noise(p*13.0+v_k.y*90.0))*wear));
      metal*=1.0-lab;
      a*=1.0-0.7*step(h.x*0.44,p.x)*step(p.x,h.x*0.80)*step(p.y,h.y*0.16)*step(-h.y*0.30,p.y)*step(0.5,fract(p.y*42.0));
      vec2 ld=p-vec2(h.x*0.62,-h.y*0.62);
      float dead=step(0.86,fract(v_k.y*7.7));
      e+=mix(vec3(0.34,0.70,1.0),tint(kd)*2.2,0.45)*fill(length(ld)-0.017)*(1.0-dead)*(1.3+3.0*max(v_k.w,0.0));
      e+=vec3(0.10,0.22,0.32)*exp(-dot(ld,ld)*900.0)*(1.0-dead)*0.5;
    } else if(ln.y>0.7){
      a*=1.0-0.45*step(0.72,fract(v_l.x*14.0))*step(abs(v_l.z),h.z*0.8);
    } else a*=1.0-0.5*fill(abs(abs(v_l.y)-h.y*0.5)-0.008);
    a*=0.55+0.45*smoothstep(-h.y,h.y*0.3,v_l.y+max(ln.y,0.0)*9.0);
  } else if(k==2){
    metal=0.6;
    gloss=0.6;
    if(ln.y>0.7) a*=0.60+0.40*step(0.35,fract(v_l.z*11.0));
  } else if(k==5){
    // energy core, sunk into the deck
    float r=length(v_l.xz)/h.x, an=atan(v_l.z,v_l.x);
    float part=step(0.10,fract(an/6.28318*12.0));
    float run=0.55+0.45*pow(0.5+0.5*sin(an-t*2.2*v_k.w),6.0);
    a=vec3(0.010);
    metal=0.5;
    float ring=smoothstep(0.60,0.66,r)*(1.0-smoothstep(0.80,0.86,r));
    e=v_c.rgb*v_c.a*(ring*(0.35+0.65*part)*run+fill(abs(r-0.42)-0.02)*0.55+exp(-pow((r-0.73)*5.0,2.0))*0.14);
    a+=vec3(0.05)*fill(abs(r-0.95)-0.03)+vec3(0.035)*step(r,0.30)*(0.6+0.4*step(0.5,fract(an/6.28318*3.0)));
  } else if(k==6){
    float ribs=step(0.05,fract(v_w.x*0.55));
    a*=(0.45+0.9*fbm(v_w.xy*0.45))*(0.6+0.4*ribs);
    float run=smoothstep(0.55,0.8,noise(vec2(v_w.x*1.7,v_w.y*0.16)))*0.8;
    a=mix(a,RUST*0.34,run*0.7);
  } else if(k==8){
    // laser scanner: dark glass with a glint that sweeps
    float s=sin(t*3.1+v_k.y*6.0)*0.92;
    float g=exp(-pow((v_l.z/h.z-s)*4.0,2.0));
    e=v_c.rgb*(0.16+2.6*g)*v_c.a;
    a=vec3(0.004);
    metal=0.9;
    gloss=1.0;
  } else if(k==10){
    // wheel: tread, hub with bolts, a thin ring of light on the driven ones
    metal=0.4;
    if(abs(ln.z)>0.7){
      float r=length(v_l.xy)/h.x, an=atan(v_l.y,v_l.x)-v_k.z;
      e=v_c.rgb*v_c.a*fill(abs(r-0.60)-0.03);
      vec2 b=vec2(cos(an),sin(an))*r;
      float s=6.28318/6.0;
      float q=mod(an,s)-s*0.5;
      a=r>0.68?vec3(0.012):vec3(0.050)*(r<0.16?0.4:1.0)*(1.0-0.75*fill(length(vec2(r*cos(q)-0.36,r*sin(q)))-0.055))+vec3(0.012);
    } else a=vec3(0.013)*(0.5+0.5*step(0.4,fract((atan(v_l.y,v_l.x)-v_k.z)*4.0)));
  } else if(k==15){
    metal=0.2;
    gloss=0.3;
    float d=abs(ln.x)>0.6?v_l.z:v_l.x;
    float st=step(0.5,fract((d+v_l.y)*5.5));
    a=mix(vec3(0.014),vec3(0.36,0.235,0.035),st*(0.35+0.65*smoothstep(0.36,0.55,noise(vec2(d*9.0,v_l.y*22.0)+v_k.y*30.0))));
  }
  // rubber bumper with worn hazard stripes
  else if(k==16){
    a*=0.35+0.65*step(0.30,fract(max(abs(v_l.y)*step(h.x,h.y),abs(v_l.x)*step(h.y,h.x))*16.0));
  }
  // links of a cable chain, thread of a screw
  else e+=a*v_c.a;
#if Q>1
  float fine=wear>0.0?speck(np*6.7+5.3):0.5;
#else
  float fine=wear>0.0?speck(np*2.6+5.3):0.5;
#endif
#if Q>=2
  if(k==1||k==9){
    vec3 ed=h-abs(v_l);
    ed+=step(0.7,abs(v_ln))*9.0;
    float w=1.0-smoothstep(0.0,0.022,min(ed.x,min(ed.y,ed.z)));
    a+=(a*0.8+0.018)*w*(0.4+0.9*fine);
  }
  if(k==0&&h.y>1.0&&h.x<0.06&&abs(ln.y)<0.5){
    float hx=abs(ln.z)>0.5?v_l.x:v_l.z;
    a*=1.0-0.85*fill(length(vec2(hx,(fract(v_l.y*6.0)-0.5)/6.0))-0.014);
  }
#endif
  // years of neglect: rust in patches, scratches, dust on everything that faces up
  if(wear>0.0){
#if Q>1
    float g=speck(np*2.1)*0.62+fine*0.38;
#else
    float g=fine;
#endif
    float ru=smoothstep(0.52,0.74,g)*wear*(k==1?0.40:0.9);
    a=mix(a,RUST*(0.30+0.95*fine),ru*0.85);
    metal*=1.0-ru;
#if Q>1
    a+=vec3(0.034)*smoothstep(0.80,0.88,speck(np*vec3(4.0,55.0,4.0)))*wear*(1.0-ru);
#endif
    float du=smoothstep(0.25,0.85,n.y)*wear*(0.45+0.55*smoothstep(0.30,0.62,1.0-g));
    a=mix(a,DUST,du*0.55);
    metal*=1.0-du;
    gloss*=1.0-du;
  }
  vec3 V=normalize(u_eye-v_w), H=normalize(V+L);
  float sh=shadow(v_w,n);
  float nl=max(dot(n,L),0.0);
  float fr=pow(1.0-max(dot(n,V),0.0),4.0);
  vec3 c=a*(mix(vec3(0.010,0.012,0.015),vec3(0.082,0.095,0.108),n.y*0.5+0.5)*open_sky(v_w,n,sh)+vec3(1.62,1.72,1.80)*nl*sh);
  c+=vec3(0.75,0.82,0.86)*pow(max(dot(n,H),0.0),42.0)*gloss*0.30*sh;
  c+=sky(reflect(-V,n))*metal*(0.35+0.65*fr)*(0.45+0.55*sh);
  c+=vec3(0.06,0.075,0.085)*fr*0.35;
  vec3 g=air(v_w.xz,0.0).rgb/(1.0+v_w.y*v_w.y*1.7);
  vec3 lm=lamps(v_w,n);
  c+=(a+0.004)*g*0.36*(0.55-0.45*n.y);
  c+=(a+0.014)*lm*1.15;
  if(k!=5&&k!=10) c*=1.0+min(v_k.w,0.0)*0.80;
  c+=e;
  if(k!=5&&k!=10) c+=max(v_k.w,0.0)*(a*1.0+vec3(0.10,0.26,0.42)*(0.30+fr));
  o=vec4(mist(c,v_w,g*0.5+lm,0.0),1.0);
}
"#;
pub const FLOOR_VS: &str = r#"
layout(location=0) in vec3 a_s;
uniform mat4 u_vp;
out vec3 v_w;
void main(){
  v_w=vec3(a_s.x*70.0,0.0,a_s.y*70.0-10.0);
  gl_Position=u_vp*vec4(v_w,1.0);
}
"#;
pub const FLOOR_FS: &str = r#"
in vec3 v_w;
out vec4 o;
uniform sampler2D u_refl;
uniform sampler2D u_ground;
uniform vec2 u_size;
void main(){
  vec3 n=vec3(0.0,1.0,0.0);
  vec2 p=v_w.xz;
  float sh=shadow(v_w,n);
  vec4 t=texture(u_ground,p/REACH+0.5);
  float wet=t.a, fine=0.5;
#if Q>1
  fine=noise(p*13.0);
#endif
  vec3 a=t.rgb*t.rgb*0.0625*(0.75+0.5*fine);
  vec3 V=normalize(u_eye-v_w);
  vec3 g=air(p,0.0).rgb, lm=air(p,1.0).rgb;
  float m=max(g.r,max(g.g,g.b));
  // the strips' own glow lies close to them
  vec3 c=a*(vec3(0.62,0.70,0.78)*open_sky(v_w,n,sh)+vec3(2.5,2.62,2.7)*sh)+g*(0.0014+0.030*m*m)+lm*(0.011+a*2.2);
  float fr=0.035+0.35*pow(1.0-max(V.y,0.0),3.0);
  fr=mix(fr*0.55,0.30+fr,wet);
#if Q>=2
  vec2 uv=gl_FragCoord.xy/u_size+(vec2(fine,fract(fine*7.0))-0.5)*mix(0.008,Q==3?0.0018:0.0008,wet);
  vec3 r=textureLod(u_refl,uv-vec2(0.0,0.002),mix(3.0,Q==3?0.8:1.1,wet)).rgb;
#if Q==3
  r=r*0.6+textureLod(u_refl,uv-vec2(0.0,0.008),mix(4.2,2.0,wet)).rgb*0.4;
#endif
  c+=min(r,vec3(2.5))*fr;
#else
  c+=vec3(0.006,0.007,0.008)*fr+g*0.10*fr*wet;
#endif
  o=vec4(mist(c,v_w,g*0.5+lm,0.0),1.0);
}
"#;
pub const FULL_VS: &str = r#"
out vec2 uv;
void main(){
  uv=vec2((gl_VertexID<<1)&2,gl_VertexID&2);
  gl_Position=vec4(uv*2.0-1.0,0.0,1.0);
}
"#;
/// One small shader for shrinking and blurring.
pub const BLUR_FS: &str = r#"
in vec2 uv;
out vec4 o;
uniform sampler2D u_t;
uniform vec2 u_d;
vec3 s(vec2 p){
  return min(texture(u_t,p).rgb,vec3(6.0));
}
void main(){
  vec3 c=s(uv)*0.227;
  c+=(s(uv+u_d*1.385)+s(uv-u_d*1.385))*0.316;
  c+=(s(uv+u_d*3.231)+s(uv-u_d*3.231))*0.0705;
  o=vec4(c,1.0);
}
"#;
/// First step of the glow: half size (one look-up already averages four pixels), only what is bright.
pub const BRIGHT_FS: &str = r#"
in vec2 uv;
out vec4 o;
uniform sampler2D u_t;
void main(){
  vec3 c=min(texture(u_t,uv).rgb,vec3(6.0));
  o=vec4(c*smoothstep(0.62,1.36,max(c.r,max(c.g,c.b))),1.0);
}
"#;
/// Depth of field, at half size. First step: colour, and in alpha how far out of focus (pixels, negative = nearer).
/// `u_f`: distance in focus, strength in pixels, largest blur in pixels, range that stays sharp.
pub const FOCUS: &str = r#"
uniform highp sampler2D u_z;
uniform vec4 u_f;
float blur(vec2 p){
  float z=320.0/(161.0-(texture(u_z,p).r*2.0-1.0)*159.0);
  float b=(z-u_f.x)/z*u_f.y;
  return clamp(sign(b)*max(abs(b)-u_f.w,0.0),-u_f.z,u_f.z);
}
"#;
pub const SPLIT_FS: &str = r#"
in vec2 uv;
out vec4 o;
uniform sampler2D u_t;
void main(){
  o=vec4(min(texture(u_t,uv).rgb,vec3(5.0)),blur(uv));
}
"#;
/// Second step: the blur itself.
pub const GATHER_FS: &str = r#"
in vec2 uv;
out vec4 o;
uniform sampler2D u_t;
uniform vec2 u_px;
uniform int u_n;
void main(){
  vec4 m=texture(u_t,uv);
  float R=abs(m.a)*0.5+0.6, w=1.0;
  vec3 c=m.rgb;
  float a0=fract(52.9829189*fract(dot(gl_FragCoord.xy,vec2(0.06711056,0.00583715))))*6.283;
  for(int i=0;i<u_n;i++){
    float r=sqrt((float(i)+0.5)/float(u_n))*R, a=float(i)*2.39996+a0;
    vec4 q=texture(u_t,uv+vec2(cos(a),sin(a))*r*u_px);
    // what lies behind something sharp must not bleed over it
    float reach=q.a>m.a+0.6?min(abs(q.a),abs(m.a)):abs(q.a);
    float k=smoothstep(r-1.4,r+0.4,reach*0.5);
    c+=q.rgb*k;
    w+=k;
  }
  o=vec4(c/w,m.a);
}
"#;
/// Light that hangs in the air around the lamps; drawn very small, on top of the widest glow.
pub const HAZE_FS: &str = r#"
in vec2 uv;
out vec4 o;
uniform vec3 u_eye;
uniform mat4 u_ray;
uniform vec4 u_lp[16];
uniform vec3 u_lc[16];
uniform int u_nl;
void main(){
  vec2 q=uv*2.0-1.0;
  vec3 d=normalize(u_ray[0].xyz*q.x+u_ray[1].xyz*q.y+u_ray[2].xyz), c=vec3(0.0);
  for(int i=0;i<u_nl;i++){
    vec3 l=u_lp[i].xyz-u_eye;
    float r2=dot(l,l)-pow(dot(l,d),2.0);
    c+=u_lc[i]*0.050/(0.10+max(r2,0.0));
  } o=vec4(c,1.0);
}
"#;
pub const TONE: &str = r#"
vec3 tone(vec3 x){
  x*=1.12;
  x=(x*(2.51*x+0.03))/(x*(2.43*x+0.59)+0.14);
  return pow(clamp(x,0.0,1.0),vec3(1.0/2.2));
}
"#;
/// Glow, focus, grading, vignette, grain.
pub const FINAL_FS: &str = r#"
in vec2 uv;
out vec4 o;
uniform sampler2D u_t,u_b1,u_soft;
uniform float u_time;
uniform float u_soften;
void main(){
  vec3 c=texture(u_t,uv).rgb;
  if(u_soften>0.0) c=mix(c,texture(u_soft,uv).rgb,smoothstep(0.5,2.0,abs(blur(uv))));
  c+=texture(u_b1,uv).rgb*0.13;
  vec2 q=uv*2.0-1.0;
  float y=dot(c,vec3(0.25,0.62,0.13));
  float hi=max(c.r,max(c.g,c.b));
  float sat=(hi-min(c.r,min(c.g,c.b)))/(hi+1e-4);
  c=mix(vec3(y),c,0.62+0.38*smoothstep(0.35,0.75,sat));
  c*=vec3(1.02,1.0,0.965);
  c*=1.0-dot(q,q)*0.20;
  c=tone(c);
  c=mix(c,c*c*(3.0-2.0*c),0.30);
  float g=fract(sin(dot(gl_FragCoord.xy+floor(u_time*24.0)*vec2(17.0,9.0),vec2(12.9898,78.233)))*43758.5453)-0.5;
  c+=g*(0.026*(1.0-0.6*sqrt(max(c.g,0.0))));
  o=vec4(c,1.0);
}
"#;
/// The kept picture of the "still" level, and adding up the steps of the glow.
pub const COPY_FS: &str = r#"
in vec2 uv;
out vec4 o;
uniform sampler2D u_t;
uniform float u_gain;
void main(){
  o=vec4(texture(u_t,uv).rgb*u_gain,1.0);
}
"#;
/// Frosted pane: the blurred hall, a dark tint, a light edge, a sheen and the light of the mouse. `u_inv` leads from the screen to the flat pane.
pub const GLASS_FS: &str = r#"
in vec2 uv;
out vec4 o;
uniform sampler2D u_t;
uniform vec4 u_rect;
uniform vec2 u_size;
uniform float u_r;
uniform vec4 u_edge;
uniform vec2 u_off;
uniform mat3 u_inv;
uniform vec3 u_light;
uniform float u_glint;
void main(){
  vec3 l=u_inv*vec3(gl_FragCoord.xy,1.0);
  if(l.z<=0.0) discard;
  vec2 px=l.xy/l.z;
  vec2 h=(u_rect.zw-u_rect.xy)*0.5, p=px-(u_rect.xy+u_rect.zw)*0.5;
  vec2 d=abs(p)-h+u_r;
  float sd=length(max(d,0.0))+min(max(d.x,d.y),0.0)-u_r;
  float w=clamp(fwidth(sd),0.7,60.0);
  float cover=clamp(0.5-sd/w,0.0,1.0);
  vec2 q=p/h;
  float bend=smoothstep(-16.0,0.0,sd);
  vec2 at=(gl_FragCoord.xy-normalize(p+0.001)*bend*14.0-u_off)/u_size;
  vec3 b=tone(texture(u_t,at).rgb*1.25);
  vec3 c=b*0.46+vec3(0.020,0.028,0.041);
  c+=vec3(0.030,0.040,0.054)*smoothstep(0.2,1.0,q.y)*(0.6-0.4*q.x);
  float rim=clamp(1.0-abs(sd+0.8*w)/w,0.0,1.0);
  float li=0.13+0.30*pow(clamp(q.y*0.6-q.x*0.4,0.0,1.0),1.5)+0.10*pow(clamp(-q.y*0.6+q.x*0.4,0.0,1.0),2.0);
  // light that glides along with the mouse: a soft spot, a slanted band, a brighter edge nearby
  vec2 m=gl_FragCoord.xy-u_light.xy;
  float spot=u_light.z*exp(-dot(m,m)/42000.0);
  float band=u_light.z*exp(-pow((m.x+m.y*0.45)/46.0,2.0))*exp(-dot(m,m)/110000.0);
  c+=vec3(0.45,0.68,1.0)*(spot*0.045+band*0.030);
  li+=spot*0.55+u_glint*0.9;
  c+=vec3(0.55,0.78,1.0)*u_glint*0.16*exp(-pow((q.x-0.9+u_glint*1.4+q.y*0.25)*2.2,2.0));
  c+=mix(vec3(0.72,0.86,1.0)*li,u_edge.rgb*0.75,u_edge.a)*rim;
  c+=u_edge.rgb*u_edge.a*0.10*smoothstep(-26.0,0.0,sd);
  float shade=(1.0-cover)*0.38*exp(-max(sd,0.0)*0.16);
  o=vec4(c*cover,cover+shade);
}
"#;
