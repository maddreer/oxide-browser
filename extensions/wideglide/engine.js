// WideGlide GPU engine: optical-flow frame interpolation, elastic stretch and picture grading (WebGL2).
'use strict';
var WGEngine = (() => {
  const VS = `#version 300 es
out vec2 uv; void main(){ vec2 p=vec2((gl_VertexID<<1)&2, gl_VertexID&2); uv=p; gl_Position=vec4(p*2.-1.,0.,1.); }`;
  const H = `#version 300 es
precision highp float; precision highp int; precision highp sampler2D; in vec2 uv; out vec4 o;
`;
  const LUMA = H + `uniform sampler2D A; uniform vec2 px;
void main(){ vec3 c=vec3(0.); // 16-tap box so large frames shrink without shimmer
 for(int y=0;y<4;y++)for(int x=0;x<4;x++) c+=texture(A,uv+(vec2(x,y)-1.5)*.25*px).rgb;
 o=vec4(vec3(dot(c/16.,vec3(.299,.587,.114))),1.); }`;
  // Coarse-to-fine block matching. Flow is in uv units, .b holds the match error.
  const FLOW = H + `uniform sampler2D A,B,P; uniform vec2 px; uniform float lod; uniform int first,rad;
float sad(vec2 f){ float s=0.; for(int y=-rad;y<=rad;y++)for(int x=-rad;x<=rad;x++){ vec2 q=uv+vec2(x,y)*px;
  s+=abs(textureLod(A,q,lod).r-textureLod(B,q+f,lod).r);} float n=float(2*rad+1); return s/(n*n); }
vec2 best; float bc, bs; vec2 pred;
void tryf(vec2 f){ float s=sad(f), c=s+.0008*length((f-pred)/px); if(c<bc){bc=c;bs=s;best=f;} }
void main(){ bc=1e9; bs=1.; best=vec2(0.); pred=vec2(0.);
 if(first==1){ tryf(vec2(0.)); for(int y=-6;y<=6;y++)for(int x=-6;x<=6;x++) tryf(vec2(x,y)*px); }
 else { pred=textureLod(P,uv,0.).rg; tryf(pred); tryf(vec2(0.));
  for(int y=-1;y<=1;y++)for(int x=-1;x<=1;x++) tryf(textureLod(P,uv+vec2(x,y)*px*2.,0.).rg);
  vec2 b=best; for(int y=-1;y<=1;y++)for(int x=-1;x<=1;x++) tryf(b+vec2(x,y)*px); }
 vec2 b=best; for(int y=-1;y<=1;y++)for(int x=-1;x<=1;x++) tryf(b+vec2(x,y)*px*.5);
 b=best; for(int y=-1;y<=1;y++)for(int x=-1;x<=1;x++) tryf(b+vec2(x,y)*px*.25);
 o=vec4(best,bs,1.); }`;
  const MEDIAN = H + `uniform sampler2D P;
void main(){ ivec2 s=textureSize(P,0)-1, p=ivec2(gl_FragCoord.xy); vec3 v[9]; int n=0;
 for(int y=-1;y<=1;y++)for(int x=-1;x<=1;x++) v[n++]=texelFetch(P,clamp(p+ivec2(x,y),ivec2(0),s),0).rgb;
 float m=1e9; vec3 r=v[4]; for(int i=0;i<9;i++){ float d=0.; for(int j=0;j<9;j++) d+=distance(v[i].rg,v[j].rg); if(d<m){m=d;r=v[i];} }
 o=vec4(r.rg,v[4].b,1.); }`;
  const INTERP = H + `uniform sampler2D A,B,F,G; uniform vec2 fs; uniform float t;
vec2 fa(vec2 p){return textureLod(F,p,0.).rg;} vec2 fb(vec2 p){return textureLod(G,p,0.).rg;}
float inside(vec2 p){ vec2 d=max(-p,p-1.); return 1.-smoothstep(0.,.004,max(d.x,d.y)); }
void main(){
 if(t<=.001){o=texture(A,uv);return;} if(t>=.999){o=texture(B,uv);return;}
 float cut=max(textureLod(F,vec2(.5),20.).b,textureLod(G,vec2(.5),20.).b);
 if(cut>.02){ o=t<.5?texture(A,uv):texture(B,uv); return; }
 vec2 a=uv,b=uv; for(int i=0;i<4;i++){ a=uv-t*fa(a); b=uv-(1.-t)*fb(b); }
 vec2 f=fa(a), g=fb(b);
 float ea=length((f+fb(a+f))*fs), eb=length((g+fa(b+g))*fs);
 float ca=exp(-ea*ea*.5)*inside(a), cb=exp(-eb*eb*.5)*inside(b);
 float wa=(1.-t)*ca+1e-4*(1.-t), wb=t*cb+1e-4*t;
 vec4 m=(texture(A,a)*wa+texture(B,b)*wb)/(wa+wb);
 vec4 still=mix(texture(A,uv),texture(B,uv),t);
 o=vec4(mix(still,m,smoothstep(.02,.25,max(ca,cb))).rgb,1.); }`;
  // AI motion (experimental): RIFE's motion map at the halfway point (F: motion to the earlier frame in .xy and to
  // the later one in .zw, in pixels of the map) and blend mask (M), stretched to any moment t, as in RIFE.
  const INTERP_AI = H + `uniform sampler2D A,B,F,M; uniform float t;
void main(){
 if(t<=.001){o=texture(A,uv);return;} if(t>=.999){o=texture(B,uv);return;}
 vec2 s=1./vec2(textureSize(F,0)); vec4 f=texture(F,uv);
 vec2 a=uv+f.xy*s*(2.*t), b=uv+f.zw*s*(2.*(1.-t));
 float m=texture(M,uv).r, wa=(1.-t)*m+1e-4*(1.-t), wb=t*(1.-m)+1e-4*t;
 o=vec4(((texture(A,a)*wa+texture(B,b)*wb)/(wa+wb)).rgb,1.); }`;
  // out: canvas pixels -> picture. rect = where the whole frame lands, act = visible part of the frame (uv).
  const FINAL = H + `uniform sampler2D A; uniform vec2 res,spx; uniform vec4 rect,act; uniform vec2 bend; uniform int elastic;
uniform float light,shadows,contrast,vib,sharp,pop;
vec2 ease1(vec2 u,vec2 k){ return k*u-(k-1.)*u*u*u; }
void main(){ vec2 p=vec2(uv.x,1.-uv.y); vec2 q;
 if(elastic==1){ vec2 u=p*2.-1.; q=act.xy+(ease1(u,bend)*.5+.5)*act.zw; }
 else q=(p*res-rect.xy)/rect.zw;
 if(any(lessThan(q,act.xy))||any(greaterThan(q,act.xy+act.zw))){ o=vec4(0.); return; }
 vec3 c=texture(A,q).rgb;
 if(sharp>0.){ vec3 n=texture(A,q-vec2(0.,spx.y)).rgb,s=texture(A,q+vec2(0.,spx.y)).rgb,e=texture(A,q+vec2(spx.x,0.)).rgb,w=texture(A,q-vec2(spx.x,0.)).rgb;
  vec3 lo=min(c,min(min(n,s),min(e,w))),hi=max(c,max(max(n,s),max(e,w)));
  vec3 d=c-(n+s+e+w)*.25; c=clamp(c+d*sharp*2.,lo-.06*sharp,hi+.06*sharp); }
 c=clamp(c,0.,1.); float L=dot(c,vec3(.2126,.7152,.0722));
 if(pop>0.){ float S=L*L*(3.-2.*L); float T=mix(L,S,.55*pop)+.10*pop*L*L; c*=T/max(L,1e-3); L=dot(c,vec3(.2126,.7152,.0722)); }
 c*=1.+light; c=(c-.5)*(1.+contrast)+.5;
 float dark=pow(clamp(1.-L,0.,1.),3.); c+=shadows*.35*dark*(shadows>0.?sqrt(clamp(c,0.,1.)):clamp(c,0.,1.));
 float mx=max(c.r,max(c.g,c.b)),mn=min(c.r,min(c.g,c.b)); float g=dot(c,vec3(.2126,.7152,.0722));
 float amt=vib+pop*.15; c=mix(vec3(g),c,1.+amt*(1.-clamp(mx-mn,0.,1.)*.7));
 o=vec4(clamp(c,0.,1.),1.); }`;

  class Engine {
    constructor(canvas) {
      const gl = this.gl = canvas.getContext('webgl2', { alpha: true, premultipliedAlpha: true, antialias: false, powerPreference: 'high-performance' });
      if (!gl) throw new Error('nogpu');
      this.canvas = canvas; this.hasFloat = !!gl.getExtension('EXT_color_buffer_float');
      this.vao = gl.createVertexArray(); gl.bindVertexArray(this.vao);
      this.fb = gl.createFramebuffer(); this.progs = {};
      this.frames = [this.tex(), this.tex()]; this.times = [0, 0]; this.count = 0; this.size = [0, 0]; this.flowReady = false;
      this.ai = null; this.aiTex = new Map(); this.ids = [0, 0, 0]; this.seq = 0;
    }
    prog(name, src) {
      if (this.progs[name]) return this.progs[name];
      const gl = this.gl, p = gl.createProgram();
      for (const [ty, s] of [[gl.VERTEX_SHADER, VS], [gl.FRAGMENT_SHADER, src]]) {
        const sh = gl.createShader(ty); gl.shaderSource(sh, s); gl.compileShader(sh);
        if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS) && !gl.isContextLost()) throw new Error(name + ': ' + gl.getShaderInfoLog(sh));
        gl.attachShader(p, sh);
      }
      gl.linkProgram(p); const u = {};
      for (let i = 0, n = gl.getProgramParameter(p, gl.ACTIVE_UNIFORMS); i < n; i++) { const a = gl.getActiveUniform(p, i); u[a.name] = [gl.getUniformLocation(p, a.name), a.type]; }
      return this.progs[name] = { p, u };
    }
    tex(w, h, fmt, mip) {
      const gl = this.gl, t = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, t);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE); gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR); gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, mip ? gl.LINEAR_MIPMAP_NEAREST : gl.LINEAR);
      if (w) gl.texStorage2D(gl.TEXTURE_2D, mip ? Math.floor(Math.log2(Math.max(w, h))) + 1 : 1, fmt, w, h);
      return t;
    }
    draw(name, src, target, w, h, uni) {
      const gl = this.gl, P = this.prog(name, src); gl.useProgram(P.p);
      if (target) { gl.bindFramebuffer(gl.FRAMEBUFFER, this.fb); gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, target, 0); }
      else gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      gl.viewport(0, 0, w, h); let unit = 0;
      for (const k in uni) {
        if (!P.u[k]) continue; const [loc, ty] = P.u[k], v = uni[k];
        if (ty === gl.SAMPLER_2D) { gl.activeTexture(gl.TEXTURE0 + unit); gl.bindTexture(gl.TEXTURE_2D, v); gl.uniform1i(loc, unit++); }
        else if (ty === gl.INT) gl.uniform1i(loc, v); else if (ty === gl.FLOAT) gl.uniform1f(loc, v);
        else if (ty === gl.FLOAT_VEC2) gl.uniform2fv(loc, v); else gl.uniform4fv(loc, v);
      }
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    }
    mip(t) { const gl = this.gl; gl.activeTexture(gl.TEXTURE0); gl.bindTexture(gl.TEXTURE_2D, t); gl.generateMipmap(gl.TEXTURE_2D); }
    freeFlow() { if (this.all) for (const t of this.all) this.gl.deleteTexture(t); else if (this.mid) this.gl.deleteTexture(this.mid); this.all = null; this.mid = null; }
    allocFlow(w, h) {
      const gl = this.gl; this.freeFlow();
      const fw = Math.min(480, w), fh = Math.max(32, Math.round(fw * h / w)); this.fs = [fw, fh];
      this.luma = [0, 1].map(() => this.tex(fw, fh, gl.RGBA8, true)); this.lv = [];
      for (let l = 0; l < 4; l++) { const a = Math.max(1, fw >> l), b = Math.max(1, fh >> l);
        this.lv.push({ w: a, h: b, raw: this.tex(a, b, gl.RGBA16F), f: this.tex(a, b, gl.RGBA16F, l === 0), g: this.tex(a, b, gl.RGBA16F, l === 0) }); }
      this.mid = this.tex(w, h, gl.RGBA8);
      this.all = [...this.luma, this.mid, ...this.lv.flatMap(x => [x.raw, x.f, x.g])]; this.flowReady = false;
    }
    makeLuma(i) { this.draw('luma', LUMA, this.luma[i], ...this.fs, { A: this.frames[i], px: [1 / this.fs[0], 1 / this.fs[1]] }); this.mip(this.luma[i]); }
    flow(A, B, key) {
      for (let l = 3; l >= 0; l--) { const L = this.lv[l], up = this.lv[l + 1];
        this.draw('flow', FLOW, L.raw, L.w, L.h, { A, B, P: up ? up[key] : this.frames[0], px: [1 / L.w, 1 / L.h], lod: l, first: up ? 0 : 1, rad: l === 0 ? 1 : 2 });
        this.draw('median', MEDIAN, L[key], L.w, L.h, { P: L.raw }); }
      this.mip(this.lv[0][key]);
    }
    // ---- AI motion (experimental) ----
    // With an AI helper attached, three frames are kept and the picture runs one more source frame late: the
    // pair on screen is frames[0] -> frames[1] while RIFE works on frames[1] -> frames[2].
    setAI(ai) {
      if (ai === this.ai) return;
      this.ai = ai; this.count = 0; this.size = [0, 0]; this.freeFlow(); this.freeAI(); this.fbFor = 0;
      this.frames.forEach(t => this.gl.deleteTexture(t));
      this.frames = ai ? [this.tex(), this.tex(), this.tex()] : [this.tex(), this.tex()];
      this.times = ai ? [0, 0, 0] : [0, 0]; this.ids = [0, 0, 0]; this.seq = 0; this.flowReady = false;
    }
    freeAI() { if (this.aiTex) for (const r of this.aiTex.values()) { this.gl.deleteTexture(r.f); this.gl.deleteTexture(r.m); } this.aiTex = new Map(); }
    // RIFE's answer for the pair that ends with frame `id`.
    aiResult(id, w, h, flow, mask) {
      const gl = this.gl; if (!this.ai) return;
      let r = this.aiTex.get(id);
      if (!r) {
        // Reuse the textures of the oldest answer once there are three.
        if (this.aiTex.size >= 3) { const [old, tex] = this.aiTex.entries().next().value; this.aiTex.delete(old); r = tex; }
        else r = { f: this.tex(w, h, gl.RGBA16F), m: this.tex(w, h, gl.R16F), w, h };
        if (r.w !== w || r.h !== h) { gl.deleteTexture(r.f); gl.deleteTexture(r.m); r = { f: this.tex(w, h, gl.RGBA16F), m: this.tex(w, h, gl.R16F), w, h }; }
        this.aiTex.set(id, r);
      }
      // Float32Array from the WebGPU helper, half floats (Uint16Array) from Oxide's native engine.
      const type = flow instanceof Uint16Array ? gl.HALF_FLOAT : gl.FLOAT;
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, r.f); gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, w, h, gl.RGBA, type, flow);
      gl.bindTexture(gl.TEXTURE_2D, r.m); gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, w, h, gl.RED, type, mask);
    }
    // Times for the clock in main.js: the pair a -> b goes on screen at `start` (the newest frame's time).
    timing() { const n = this.times.length; return this.ai ? { a: this.times[0], b: this.times[1], start: this.times[2] } : { a: this.times[0], b: this.times[1], start: this.times[n - 1] }; }
    canInterp() {
      if (!this.ai) return this.flowReady;
      const d = this.times[1] - this.times[0];
      return this.count >= 3 && d > 0.004 && d < 0.13;
    }
    // WideGlide's own motion for the pair on screen, made once per pair and only when the AI has no map for it.
    fallbackFlow() {
      const want = this.ids[1]; if (this.fbFor === want) return this.fbOk;
      this.fbFor = want; this.fbOk = false;
      const dt = this.times[1] - this.times[0]; if (!(dt > .004 && dt < .13) || !this.hasFloat) return false;
      if (!this.all) { this.allocFlow(...this.size); this.lumaIds = [0, 0]; }
      // The older frame's luma is usually the one made for the newer frame of the previous pair.
      if (this.lumaIds[1] === this.ids[0]) { this.luma.reverse(); this.lumaIds = [this.ids[0], 0]; }
      if (this.lumaIds[0] !== this.ids[0]) { this.makeLuma(0); this.lumaIds[0] = this.ids[0]; }
      this.makeLuma(1); this.lumaIds[1] = this.ids[1];
      this.flow(this.luma[0], this.luma[1], 'f'); this.flow(this.luma[1], this.luma[0], 'g');
      return (this.fbOk = true);
    }
    pushAI(source, w, h, mediaTime, wantFlow) {
      const gl = this.gl;
      if (w !== this.size[0] || h !== this.size[1]) { this.size = [w, h]; this.count = 0; this.freeAI(); this.freeFlow(); this.fbFor = 0; }
      this.frames.push(this.frames.shift()); this.times.push(this.times.shift()); this.ids.push(this.ids.shift());
      gl.activeTexture(gl.TEXTURE0); gl.bindTexture(gl.TEXTURE_2D, this.frames[2]);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, source);
      this.times[2] = mediaTime; this.ids[2] = ++this.seq; this.count++;
      if (wantFlow) this.ai.send(source, this.seq);
    }
    // source: video/canvas. mediaTime in seconds. Throws SecurityError when the site forbids reading the video.
    push(source, w, h, mediaTime, wantFlow) {
      const gl = this.gl; wantFlow = wantFlow && this.hasFloat;
      if (this.ai) return this.pushAI(source, w, h, mediaTime, wantFlow);
      if (w !== this.size[0] || h !== this.size[1]) { this.size = [w, h]; this.count = 0; this.freeFlow(); }
      this.frames.reverse(); this.times.reverse(); if (this.all) this.luma.reverse();
      gl.activeTexture(gl.TEXTURE0); gl.bindTexture(gl.TEXTURE_2D, this.frames[1]);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, source);
      this.times[1] = mediaTime; this.count++; const had = this.flowReady || this.lumaOk; this.flowReady = false;
      if (!wantFlow) { this.lumaOk = false; return; }
      if (!this.all) { this.allocFlow(w, h); this.lumaOk = false; }
      this.makeLuma(1);
      const dt = this.times[1] - this.times[0];
      if (this.count > 1 && dt > 0.004 && dt < 0.13) { if (!had || !this.lumaOk) this.makeLuma(0); this.flow(this.luma[0], this.luma[1], 'f'); this.flow(this.luma[1], this.luma[0], 'g'); this.flowReady = true; }
      this.lumaOk = true;
    }
    // t: 0 = previous frame, 1 = newest frame. With AI motion: 0..1 runs frames[0] -> frames[1], and 2 means the
    // newest frame (paused or seeking: show what's really there).
    render(t, v) {
      if (!this.count) return; const gl = this.gl, c = this.canvas; let src = this.frames[1];
      if (this.ai) {
        src = this.frames[t >= 1.5 || this.count < 3 ? 2 : t < .5 ? 0 : 1];
        const r = this.aiTex.get(this.ids[1]);
        if (t < 1.5 && this.count >= 3) {
          if (r) {
            this.draw('interpai', INTERP_AI, this.mid || (this.mid = this.tex(...this.size, gl.RGBA8)), ...this.size, { A: this.frames[0], B: this.frames[1], F: r.f, M: r.m, t: Math.max(0, Math.min(1, t)) });
            src = this.mid;
          } else if (this.fallbackFlow()) {
            // No AI map for this pair (the AI fell behind, or a size change): WideGlide's own motion instead of a jump.
            this.draw('interp', INTERP, this.mid, ...this.size, { A: this.frames[0], B: this.frames[1], F: this.lv[0].f, G: this.lv[0].g, fs: this.fs, t: Math.max(0, Math.min(1, t)) });
            src = this.mid;
          }
        }
        this.draw('final', FINAL, null, c.width, c.height, { A: src, res: [c.width, c.height], spx: [1 / this.size[0], 1 / this.size[1]], ...v });
        return;
      }
      if (this.flowReady && t < .999) {
        this.draw('interp', INTERP, this.mid, ...this.size, { A: this.frames[0], B: this.frames[1], F: this.lv[0].f, G: this.lv[0].g, fs: this.fs, t: Math.max(0, t) });
        src = this.mid;
      }
      this.draw('final', FINAL, null, c.width, c.height, { A: src, res: [c.width, c.height], spx: [1 / this.size[0], 1 / this.size[1]], ...v });
    }
    destroy() { const e = this.gl.getExtension('WEBGL_lose_context'); if (e) e.loseContext(); this.canvas.remove(); }
  }
  return Engine;
})();
