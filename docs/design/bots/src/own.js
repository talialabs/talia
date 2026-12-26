// ---- bots without a face: nothing with eyes, no ball, no star, no real letter. Each look draws all eleven in one way,
// and every bot has its own figure in it. Between two states only the class changes, so all movement is in own.css.
// (Tried and dropped: cuts in the window looked like leaves, light trails like worms, glass like any set of gems)
const HUE={mia:2,rex:228,otto:300,vera:130,kit:54,juno:165,sol:98,bea:262,zoe:30,huck:330,max:196};
const IDS=Object.keys(HUE);
function neon(h){let best=null,score=-9;const want=.75+.11*Math.max(0,Math.cos((h-115)*D))**2;
  for(let l=.68;l<=.9;l+=.01){const c=lch(l,.4,h),q=rgb2lab(c),v=Math.hypot(q[1],q[2])-Math.abs(l-want)*.3;if(v>score){score=v;best=c}}
  return best}
const f2=v=>+v.toFixed(2);
const soft=(p,r)=>p.map((c,i)=>{const go=q=>{const l=Math.hypot(q[0]-c[0],q[1]-c[1]),t=Math.min(r,l/2)/l;return f2(c[0]+(q[0]-c[0])*t)+' '+f2(c[1]+(q[1]-c[1])*t)};return(i?'L':'M')+go(p[(i+p.length-1)%p.length])+'Q'+c.join(' ')+' '+go(p[(i+1)%p.length])}).join('')+'Z';
const haze=(k,s)=>`<filter id="${k}g" x="-80%" y="-80%" width="260%" height="260%"><feGaussianBlur stdDeviation="${s}"/></filter>`;

// 1 signs of an alphabet that does not exist, in the hand of the logo: thick, slanted, cut once through the middle.
// The two halves slide along the cut
const SIGNS=[
 'M55 6V55H9V31M6 13H32V37',
 'M9 58V13H31V36H55V8',
 'M9 13H55M32 13V34H9V58M27 55H58',
 'M6 34H55V8M9 6V18M31 34V55H58M9 50V58',
 'M9 8V34H55V58M29 13H58M9 55H36',
 'M6 13H55V55H29V34M9 31V58',
 'M55 8V34H9V13H38M6 55H58',
 'M9 6V55H32V31M55 58V13H29',
 'M9 8V55H55V8M32 6V38',
 'M6 13H55V28L25 58M9 31V58',
 'M9 58L30 13H55V34H40M32 55H58',
];
const signLook=(b,k,i)=>{const d=SIGNS[i],p=cls=>`<path class="${cls} o-sg" d="${d}"/>`,half=(n,cls)=>`<g class="o-${n}"><g clip-path="url(#${k}${n})">${p(cls)}</g></g>`,both=cls=>half('up',cls)+half('lo',cls);
  return`<defs>${haze(k,4)}<clipPath id="${k}up"><path d="M-30 -30H94V16.500L-30 45.500Z"/></clipPath><clipPath id="${k}lo"><path d="M-30 94H94V19.500L-30 48.500Z"/></clipPath></defs><g transform="translate(6.200 0) skewX(-11)"><g class="o-gl" filter="url(#${k}g)">${both('o-g')}</g>${both('o-c')}<g class="o-w">${both('o-i')}</g></g>`};

// 2 one thread of neon runs through the whole row, and every bot is another figure in it
const LINES=['M3 48H26C46 48 54 38 54 27A22 20 0 0 0 10 27C10 38 18 48 38 48H61','M3 48H56L32 7L8 48H61','M3 48H52V11H12V48H61','M3 48H5L16 12L28 56L40 12L52 48H61','M3 48H22L54 27L32 5L10 27L42 48H61','M3 48H14C28 48 32 38 32 28A12 17 0 0 0 7 28C7 38 12 48 24 48H42C54 48 58 38 58 28A12 17 0 0 0 33 28C33 38 38 48 50 48H61','M3 48C8 46 7 12 17 12S25 55 34 55S42 12 50 12S56 46 61 48','M3 48H8V34H23V20H38V8H54V48H61','M3 48H10V12H25V55H40V12H54V48H61','M3 48H12L6 10L22 28L32 5L42 28L58 10L52 48H61','M3 48H40C56 48 56 34 40 30L24 25C10 21 14 7 32 7S54 21 40 25L24 30C8 34 8 48 24 48H61'];
const lineLook=(b,k,i)=>{const d=LINES[i];return`<defs>${haze(k,3.6)}</defs><path class="o-gl" filter="url(#${k}g)" d="${d}"/><g class="o-c"><path class="o-en o-l0" d="M3 48H-90"/><path class="o-en o-l1" d="M61 48H154"/><path d="${d}"/></g><path class="o-w" d="${d}" pathLength="100"/>`};

// 3 a door in a dark street, somebody works behind it: x0, x1 = where the leaf hangs and where it ends
const box=(x,y,w,h)=>[[x,y],[x+w,y],[x+w,y+h],[x,y+h]];
const DOORS=[['M11 57V25A21 21 0 0 1 53 25V57Z',11,53],[soft([[19,3],[58,3],[47,57],[8,57]],2),8,58],['M21 57A27 27 0 1 1 43 57Z',5,59],[soft([[10,57],[10,15],[20,15],[20,3],[44,3],[44,15],[54,15],[54,57]],2),10,54],[soft(box(15,2,34,55),2),15,49],[soft([[19,3],[45,3],[58,30],[47,57],[17,57],[6,30]],2),6,58],['M11 57V5A42 42 0 0 1 53 47V57Z',11,53],[soft([[23,3],[41,3],[55,17],[55,57],[9,57],[9,17]],2),9,55],[soft([[3,14],[61,14],[61,57],[3,57]],3),3,61],[soft([[32,0],[60,57],[4,57]],3),4,60],[soft([[5,4],[59,4],[47,57],[17,57]],2),5,59]];
const doorLook=(b,k,i)=>{const[d,a,z]=DOORS[i],w=z-a;return`<defs>${haze(k,4.5)}<clipPath id="${k}c"><path d="${d}"/></clipPath><linearGradient id="${k}l" x1="0" y1="0" x2="0" y2="1"><stop class="w1" offset=".05"/><stop class="w0" offset=".85"/></linearGradient></defs><path class="o-gl" filter="url(#${k}g)" d="${d}"/><path class="o-fl" d="M${a+4} 60H${z-4}L${z+6} 68H${a-6}Z"/><path class="o-bk" d="${d}"/><g clip-path="url(#${k}c)"><rect class="o-c" width="64" height="64"/><rect class="o-w" width="64" height="64" fill="url(#${k}l)"/><rect class="o-who" x="${a+w*.68}" y="24" width="9" height="44" rx="4.500"/><path class="o-lf" style="--w:${w}px" d="M${a-3} -8H${z}V64H${a-3}Z"/></g><path class="o-fr" d="${d}"/>`};

// 4 three stripes that take every bend together
const BENDS=[[[2,13],[51,13],[51,51],[2,51]],[[13,64],[13,13],[62,13]],[[11,63],[11,11],[53,11],[53,63]],[[3,56],[32,17],[61,56]],[[2,54],[24,54],[44,14],[62,14]],[[2,11],[53,11],[53,53],[11,53],[11,30],[34,30]],[[11,3],[50,32],[11,61]],[[2,53],[32,53],[32,11],[62,11]],[[54,0],[54,34],[32,54],[10,34],[10,18]],[[37,0],[15,32],[49,32],[27,64]],[[53,62],[53,11],[11,11],[11,36],[34,36],[34,62]]];
function lane(p,o,r){const n=p.slice(1).map((c,i)=>{const x=c[0]-p[i][0],y=c[1]-p[i][1],l=Math.hypot(x,y);return[x/l,y/l]}),q=p.map((c,i)=>{const a=n[i-1]||n[i],b=n[i]||a,m=[-(a[1]+b[1]),a[0]+b[0]],k=o*2/(m[0]*m[0]+m[1]*m[1]);return[c[0]+m[0]*k,c[1]+m[1]*k]});
  return q.map((c,i)=>{if(!i||i===q.length-1)return(i?'L':'M')+c.map(f2).join(' ');const a=n[i-1],b=n[i],t=a[0]*b[1]-a[1]*b[0],R=Math.max(1,r-o*Math.sign(t)),s=R*Math.tan(Math.acos(Math.max(-1,Math.min(1,a[0]*b[0]+a[1]*b[1])))/2);
    return`L${f2(c[0]-a[0]*s)} ${f2(c[1]-a[1]*s)}A${f2(R)} ${f2(R)} 0 0 ${t>0?1:0} ${f2(c[0]+b[0]*s)} ${f2(c[1]+b[1]*s)}`}).join('')}
const bendLook=(b,k,i)=>{const l=[-6.6,0,6.6].map(o=>lane(BENDS[i],o,8));return`<defs>${haze(k,4)}</defs><g class="o-gl" filter="url(#${k}g)">${l.map(d=>`<path d="${d}"/>`).join('')}</g>${l.map((d,j)=>`<path class="o-c o-s${j}" d="${d}"/>`).join('')}${l.map((d,j)=>`<path class="o-w o-r${j}" d="${d}" pathLength="100"/>`).join('')}`};

const LOOKS=[['sign','Unknown signs',signLook],['line','One thread',lineLook],['bend','Stripes',bendLook],['door','Doors',doorLook]];
let lookId=0,LOOK_NOW='sign';
const FIG={};                                                         // a figure that was chosen for a bot by hand
function lookFace(b,{px=28,state='idle',cls='',shape}={},id=LOOK_NOW){
  const l=LOOKS.find(x=>x[0]===id),k='ok'+(++lookId),i=shape??FIG[b.id]??Math.max(0,IDS.indexOf(b.id));
  return`<svg class="face lk lk-${id} ${state} ${cls}" data-bot="${b.id}" width="${px}" height="${px}" viewBox="0 0 64 64" style="--c:var(--k-${b.id});--t:var(--t-${b.id});--cw:var(--k-${b.id}-w)" aria-hidden="true">${l[2](b,k,i)}</svg>`;
}
const lookColours=el=>{for(const b in HUE){const h=HUE[b],put=(k,c)=>el.style.setProperty('--k-'+b+k,css(c));put('',neon(h));put('-w',lch(.97,.04,h))}};
// light without a dark body behind it stands on the theme's own ground: neon on a dark one, on a light one as deep as it must be to be seen
function tube(h,grounds){const n=neon(h),k=c=>Math.min(...grounds.map(g=>contrast(c,g)));if(k(n)>=3)return n;
  let best=n,score=-9;for(let l=.36;l<=.8;l+=.01){const t=lch(l,.4,h),q=rgb2lab(t),v=Math.min(k(t)/3,1)*3+Math.hypot(q[1],q[2])*2;if(v>score){score=v;best=t}}
  return best}
const lookGround=(el,id,mode)=>{const{L}=lookOf(id,mode),gr=[L.window,L.panel,L.raised].map(c=>over(c,W));el.style.setProperty('--night',lum(gr[0])<.179?1:0);for(const b in HUE)el.style.setProperty('--t-'+b,css(tube(HUE[b],gr)))};
