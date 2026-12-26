// ---- faces of light with shapes: every bot has the same eyes, the same line and the same light, and its own outline and colour.
// Two ways to wear it: a neon line around the shape, or a neon band across it.
// The eyes carry the states: half shut at rest, open at work, wide when it needs you. Between two states only the class changes
const HUE={mia:2,rex:228,otto:300,vera:130,kit:54,juno:165,sol:98,bea:262,zoe:30,huck:330,max:196};
// yellow and green are bright by nature, the others are not
function neon(h){let best=null,score=-9;const want=.75+.11*Math.max(0,Math.cos((h-115)*D))**2;
  for(let l=.68;l<=.9;l+=.01){const c=lch(l,.4,h),q=rgb2lab(c),v=Math.hypot(q[1],q[2])-Math.abs(l-want)*.3;if(v>score){score=v;best=c}}
  return best}
const f2=v=>+v.toFixed(2);
// a polygon with soft corners
const soft=(p,r)=>p.map((c,i)=>{const go=q=>{const l=Math.hypot(q[0]-c[0],q[1]-c[1]),t=Math.min(r,l/2)/l;return f2(c[0]+(q[0]-c[0])*t)+' '+f2(c[1]+(q[1]-c[1])*t)};return(i?'L':'M')+go(p[(i+p.length-1)%p.length])+'Q'+c.join(' ')+' '+go(p[(i+1)%p.length])}).join('')+'Z';
// d = the outline, y = how high the eyes sit, s = how large they are (1 where there is room)
const SHAPES={
 mask:{n:'Mask',d:'M15 6H49Q60 6 59.500 17L57 38Q54.500 59 32 59T7 38L4.500 17Q4 6 15 6Z',y:30,s:1},
 horns:{n:'Horns',d:soft([[5,2],[20,14],[44,14],[59,2],[59,41],[43,60],[21,60],[5,41]],6),y:36,s:.94},
 ball:{n:'Ball',d:'M32 4.500A27.500 27.500 0 1 1 31.900 4.500Z',y:32,s:1},
 diamond:{n:'Diamond',d:soft([[32,-1],[65,32],[32,65],[-1,32]],11),y:32,s:.84},
 cut:{n:'Cut corners',d:soft([[20,5],[59,5],[59,44],[44,59],[5,59],[5,20]],4.500),y:32,s:1},
 arch:{n:'Arch',d:'M6 53V31A26 26 0 0 1 58 31V53Q58 59 52 59H12Q6 59 6 53Z',y:34,s:1},
 hex:{n:'Hexagon',d:soft([[32,1],[59.500,16.500],[59.500,47.500],[32,63],[4.500,47.500],[4.500,16.500]],7),y:32,s:1},
 pill:{n:'Capsule',d:'M20 11.500H44A20.500 20.500 0 0 1 44 52.500H20A20.500 20.500 0 0 1 20 11.500Z',y:32,s:.9},
 slant:{n:'Slant',d:soft([[14,9],[63,3],[50,57],[1,60]],6),y:32,s:.96},
 tri:{n:'Triangle',d:soft([[32,-2],[65,59],[-1,59]],12),y:41,s:.76},
 drop:{n:'Drop',d:'M32 4.500A27.500 27.500 0 0 1 32 59.500H10Q4.500 59.500 4.500 54V32A27.500 27.500 0 0 1 32 4.500Z',y:32,s:1},
};
const SHAPE={mia:'mask',rex:'horns',otto:'ball',vera:'diamond',kit:'cut',juno:'arch',sol:'hex',bea:'pill',zoe:'slant',huck:'tri',max:'drop'};
const blur=(k,s)=>`<filter id="${k}g" x="-70%" y="-70%" width="240%" height="240%"><feGaussianBlur stdDeviation="${s}"/></filter><linearGradient id="${k}w" x1="0" y1="0" x2="0" y2="1"><stop class="w1" offset=".08"/><stop class="w0" offset=".8"/></linearGradient>`;
const pair=(d,w,h,y,fill='')=>[32-d,32+d].map(x=>`<rect class="ge" x="${f2(x-w/2)}" y="${f2(y-h/2)}" width="${f2(w)}" height="${f2(h)}" rx="${f2(w/2)}"${fill}/>`).join('');
const seat=(y,s,up=s)=>`style="--y:${y}px;--go:${f2(.42*Math.min(s*s,1.4))}px;--up:${f2(-4*up)}px"`;
const glowEyes=(k,y,s)=>{const p=[11*s,14*s,25*s,y];return`<g class="gs" ${seat(y,s)}><g class="gl" filter="url(#${k}g)"><g class="lid">${pair(...p)}</g></g><g class="gt lid">${pair(...p)}</g><g class="gh lid">${pair(...p,` fill="url(#${k}w)"`)}</g></g>`};
// the shapes of an eye: the left one around 0, the right one is its mirror. Drawn for a ball; without a head they are larger
const oval=(x,y)=>`M0 ${-y}A${x} ${y} 0 1 1 -.01 ${-y}Z`;
const EYEKIND={
 pill:{n:'Pill',d:'M-7 -5.500A7 7 0 0 1 7 -5.500V5.500A7 7 0 0 1 -7 5.500Z'},
 blade:{n:'Blade',d:soft([[-9,-12],[9,-4],[7,11],[-6,11]],4)},
 ring:{n:'Ring',d:oval(9.500,11)+oval(4,5.200)},
 diamond:{n:'Diamond',d:soft([[0,-14.500],[10.500,0],[0,14.500],[-10.500,0]],3.500)},
 box:{n:'Box',d:soft([[-7.500,-10.500],[7.500,-10.500],[7.500,10.500],[-7.500,10.500]],2.500)},
 drop:{n:'Drop',d:'M-9 -11H0A9 9 0 0 1 9 -2V2A9 9 0 0 1 -9 2Z'},
 spark:{n:'Spark',d:'M0 -14Q1.800 -2.600 10.500 0Q1.800 2.600 0 14Q-1.800 2.600 -10.500 0Q-1.800 -2.600 0 -14Z'},
 bars:{n:'Bars',d:[-10.500,-2.700,5.100].map(y=>soft([[-8.500,y],[8.500,y],[8.500,y+5.400],[-8.500,y+5.400]],1.500)).join('')},
 arrow:{n:'Arrow',d:soft([[-9,-11.500],[-2,-11.500],[9,0],[-2,11.500],[-9,11.500],[0,0]],2.200)},
 tri:{n:'Triangle',d:soft([[0,-14],[11,11],[-11,11]],4)},
 plus:{n:'Plus',d:soft([[-3.600,-11],[3.600,-11],[3.600,-3.600],[9.500,-3.600],[9.500,3.600],[3.600,3.600],[3.600,11],[-3.600,11],[-3.600,3.600],[-9.500,3.600],[-9.500,-3.600],[-3.600,-3.600]],1.600)},
};
for(const i of ['spark','arrow','tri','plus'])EYEKIND[i].squint=1;      // these cannot be half covered, so they squint
const EYEOF={mia:'pill',rex:'blade',otto:'ring',vera:'diamond',kit:'box',juno:'drop',sol:'spark',bea:'bars',zoe:'arrow',huck:'tri',max:'plus'};
const shapedEyes=(k,e,d,s)=>{const two=fill=>[1,-1].map(m=>`<g transform="translate(${32-d*m} 32) scale(${s*m} ${s})"><path class="ge" fill-rule="evenodd" d="${e.d}"${fill||''}/></g>`).join('');
  return`<g class="gs${e.squint?' sq':''}" ${seat(32,s,e.squint?0:s)}><g class="gl" filter="url(#${k}g)"><g class="lid">${two()}</g></g><g class="gt lid">${two()}</g><g class="gh lid">${two(` fill="url(#${k}w)"`)}</g></g>`};
const LOOKS=[
 ['line','Mask',(b,k,{d,y,s})=>`<defs>${blur(k,3)}</defs><path class="tl" filter="url(#${k}g)" d="${d}"/><path class="dk" d="${d}"/><path class="tt" d="${d}"/>${glowEyes(k,y,s)}`],
 ['band','Band',(b,k,{d,y})=>`<defs>${blur(k,4)}</defs><path class="dk" d="${d}"/><path class="tt" d="${d}"/><g transform="translate(32 ${y}) rotate(-9) skewX(-14) translate(-32 -32)"><rect class="bl bn" x="0" width="64" filter="url(#${k}g)"/><rect class="bn" x="0" width="64"/><g class="gs" ${seat(32,1)}><g class="gd lid">${pair(12,11,19,32)}</g></g></g>`],
 ['ball','Black ball',(b,k,_,e)=>`<defs>${blur(k,3)}</defs><path class="tl" filter="url(#${k}g)" d="${SHAPES.ball.d}"/><path class="dk" d="${SHAPES.ball.d}"/><path class="tt" d="${SHAPES.ball.d}"/>${shapedEyes(k,e,11.500,.94)}`],
 ['eyes','Only eyes',(b,k,_,e)=>`<defs>${blur(k,4)}</defs>${shapedEyes(k,e,16.500,1.420)}`],
];
const WHAT={line:'outline',band:'outline',ball:'eyes',eyes:'eyes'};     // what differs from bot to bot
let lookId=0,LOOK_NOW='line';
function lookFace(b,{px=28,state='idle',cls='',shape}={},id=LOOK_NOW){
  const l=LOOKS.find(x=>x[0]===id),k='lk'+(++lookId);
  return`<svg class="face lk lk-${id} ${state} ${cls}" data-bot="${b.id}" width="${px}" height="${px}" viewBox="0 0 64 64" style="--c:var(--k-${b.id});--t:var(--t-${b.id});--cw:var(--k-${b.id}-w)" aria-hidden="true">${l[2](b,k,SHAPES[shape||SHAPE[b.id]]||SHAPES.ball,EYEKIND[shape||EYEOF[b.id]]||EYEKIND.pill)}</svg>`;
}
const lookColours=el=>{for(const b in HUE){const h=HUE[b],put=(k,c)=>el.style.setProperty('--k-'+b+k,css(c));put('',neon(h));put('-w',lch(.97,.04,h))}};
// eyes without a head stand on the theme's own ground: neon on a dark one, on a light one the same hue as deep as it must be to be seen
function tube(h,grounds){const n=neon(h),k=c=>Math.min(...grounds.map(g=>contrast(c,g)));if(k(n)>=3)return n;
  let best=n,score=-9;for(let l=.36;l<=.8;l+=.01){const t=lch(l,.4,h),q=rgb2lab(t),v=Math.min(k(t)/3,1)*3+Math.hypot(q[1],q[2])*2;if(v>score){score=v;best=t}}
  return best}
const lookGround=(el,id,mode)=>{const{L}=lookOf(id,mode),gr=[L.window,L.panel,L.raised].map(c=>over(c,W));el.style.setProperty('--night',lum(gr[0])<.179?1:0);for(const b in HUE)el.style.setProperty('--t-'+b,css(tube(HUE[b],gr)))};
if(typeof module!=='undefined')module.exports={LOOKS,SHAPES,SHAPE,lookFace,lookColours,lookGround,HUE};
