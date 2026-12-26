// ---- colour: OKLCH in, sRGB out, contrast as the app counts it (themes/derive.rs)
const lin=c=>(c/=255)<=.04045?c/12.92:((c+.055)/1.055)**2.4, enc=c=>255*Math.min(1,Math.max(0,c<=.0031308?c*12.92:1.055*c**(1/2.4)-.055));
const lab2lin=([L,a,b])=>{const l=(L+.3963377774*a+.2158037573*b)**3,m=(L-.1055613458*a-.0638541728*b)**3,s=(L-.0894841775*a-1.291485548*b)**3;return[4.0767416621*l-3.3077115913*m+.2309699292*s,-1.2684380046*l+2.6097574011*m-.3413193965*s,-.0041960863*l-.7034186147*m+1.707614701*s]};
const rgb2lab=([r,g,b])=>{r=lin(r);g=lin(g);b=lin(b);const l=Math.cbrt(.4122214708*r+.5363325363*g+.0514459929*b),m=Math.cbrt(.2119034982*r+.6806995451*g+.1073969566*b),s=Math.cbrt(.0883024619*r+.2817188376*g+.6299787005*b);return[.2104542553*l+.793617785*m-.0040720468*s,1.9779984951*l-2.428592205*m+.4505937099*s,.0259040371*l+.7827717662*m-.808675766*s]};
const D=Math.PI/180;
const inGamut=l=>l.every(v=>v>=-.0005&&v<=1.0005);
function lch(L,C,H){ // the most chroma that sRGB still has
  const at=c=>lab2lin([L,c*Math.cos(H*D),c*Math.sin(H*D)]);
  if(!inGamut(at(C))){let a=0,b=C;for(let i=0;i<16;i++){const m=(a+b)/2;inGamut(at(m))?a=m:b=m}C=a}
  return at(C).map(enc);
}
function parse(s){ let m=/oklch\(([\d.]+)%? ([\d.]+) ([\d.-]+)(?: \/ ([\d.]+))?\)/.exec(s);
  if(m){const c=lch(+m[1],+m[2],+m[3]);if(m[4])c.a=+m[4];return c}
  s=s.replace('#','');if(s.length<6)s=[...s].map(x=>x+x).join('');const c=[0,2,4].map(i=>parseInt(s.slice(i,i+2),16));if(s.length>7)c.a=parseInt(s.slice(6),16)/255;return c}
const hex=c=>'#'+c.map(v=>Math.round(v).toString(16).padStart(2,'0')).join('');
const css=c=>c.a==null||c.a===1?hex(c):`rgba(${c.map(v=>Math.round(v)).join(',')},${+c.a.toFixed(3)})`;
const over=(c,g)=>c.a==null?c:c.map((v,i)=>v*c.a+g[i]*(1-c.a));
const lum=c=>.2126*lin(c[0])+.7152*lin(c[1])+.0722*lin(c[2]);
const contrast=(a,b)=>{a=lum(a);b=lum(b);return(Math.max(a,b)+.05)/(Math.min(a,b)+.05)};
const mixLab=(a,b,t)=>{a=rgb2lab(a);b=rgb2lab(b);return lab2lin(a.map((v,i)=>v+(b[i]-v)*t)).map(enc)};
const apart=(a,b)=>{a=rgb2lab(a);b=rgb2lab(b);return Math.hypot(...a.map((v,i)=>v-b[i]))};
const W=[255,255,255],K=[0,0,0];
// words that must be read on `ground`: the theme's own if they can be, else walked towards black or white
function readable(ink,ground,want=4.5){ if(contrast(ink,ground)>=want)return ink;
  const to=contrast(W,ground)>contrast(K,ground)?W:K;for(let t=.1;t<1;t+=.1){const c=mixLab(ink,to,t);if(contrast(c,ground)>=want)return c}return to}
// A bot gives a hue, nothing else. Talia finds the lightness: apart from the letter, apart from the ground,
// and with an eye (ground or letter, whichever shows better) that can be seen in it.
function slash(hue,ground,ink){
  const L0=lum(ground)<.179?.8:.6;let best=null,score=-9;
  for(let i=0;i<=30;i++)for(const s of i?[1,-1]:[1]){const l=L0+s*i*.02;if(l<.25||l>.95)continue;const c=lch(l,.2,hue),q=rgb2lab(c),ch=Math.hypot(q[1],q[2]);
    const a=contrast(c,ground),b=contrast(c,ink),v=1.3*Math.min(apart(c,ink)/.26,1)+Math.min(apart(c,ground)/.2,1)+Math.min(Math.max(a,b)/3,1)+.5*Math.min(a/3,1)+Math.min(ch/.13,1)*.5-i*.012;
    if(v>score){score=v;best=c}}
  return best}
// The closed cut of a sleeping letter is thin: there the hue itself counts most, so it never goes white or black.
function nap(hue,ground,idle){let best=null,score=-9;
  for(let l=.42;l<=.861;l+=.02){const c=lch(l,.2,hue),q=rgb2lab(c),ch=Math.hypot(q[1],q[2]);
    const v=1.6*Math.min(apart(c,idle)/.2,1)+Math.min(apart(c,ground)/.2,1)+1.8*Math.min(ch/.14,1)+.4*Math.min(contrast(c,ground)/3,1);
    if(v>score){score=v;best=c}}
  return best}
const eyeOn=(c,ground,ink)=>contrast(c,ground)>=Math.min(3,contrast(c,ink))?ground:ink;
if(typeof module!=='undefined')module.exports={parse,hex,css,over,lum,contrast,mixLab,apart,readable,nap,slash,eyeOn,lch,W,K,rgb2lab};
