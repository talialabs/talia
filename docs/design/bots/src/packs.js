// ---- the looks of the bots: six that come with talia, and those people bring.
// Every bot wears one: {pack, fig, head, crop, skin, hue} or {pack:'own', own:id, hue}. The drawing of a look is only drawing; talia says which state it shows, by class.
const HUE=P_SIGN.HUE,IDS=P_SIGN.IDS,neon=P_SIGN.neon,tube=P_SIGN.tube;
const HEADS=Object.keys(P_SHAPE.SHAPES),EYESETS=Object.keys(P_SHAPE.EYEKIND);
const PACKS=[
 {id:'girl',n:'Anime girls',one:'Girl',c:w=>w.crop==='close'?'lk-close g-anime':'lk-girl g-anime',d:(b,k,w)=>P_ANIME[w.crop==='close'?'close':'girl'](b,k,w.fig,w.skin)},
 {id:'cloak',n:'Cloaks',one:'Cloak',c:()=>'lk-cloak g-kin',d:(b,k,w)=>P_KIN.cloak(b,k,w.fig)},
 {id:'flame',n:'Flames',one:'Flame',c:()=>'lk-soul g-kin',d:(b,k,w)=>P_KIN.soul(b,k,w.fig)},
 {id:'sign',n:'Signs',one:'Sign',c:()=>'lk-sign g-own',d:(b,k,w)=>P_SIGN.sign(b,k,w.fig)},
 {id:'eyes',n:'Eyes',one:'Eyes',c:()=>'lk-eyes g-shape',d:(b,k,w)=>P_SHAPE.LOOKS.find(l=>l[0]==='eyes')[2](b,k,null,P_SHAPE.EYEKIND[EYESETS[w.fig]])},
 {id:'ball',n:'Black balls',one:'Eyes',c:()=>'lk-ball g-shape',d:(b,k,w)=>{const{d,y,s}=P_SHAPE.SHAPES[w.head||'ball'];return`<defs>${P_SHAPE.blur(k,3)}</defs><path class="tl" filter="url(#${k}g)" d="${d}"/><path class="dk" d="${d}"/><path class="tt" d="${d}"/><g transform="translate(0 ${y-32})">${P_SHAPE.shapedEyes(k,P_SHAPE.EYEKIND[EYESETS[w.fig]],11.500*s,.94*s)}</g>`}},
];
const packOf=id=>PACKS.find(p=>p.id===id);
let PACK_NOW='girl';const WEAR={},MIX={mia:'girl',rex:'cloak',otto:'flame',vera:'ball',kit:'sign',juno:'eyes',sol:'flame',bea:'cloak',zoe:'girl',huck:'ball',max:'sign'};
const usual=id=>({pack:PACK_NOW==='mix'?MIX[id]||'girl':PACK_NOW,fig:Math.max(0,IDS.indexOf(id)),hue:HUE[id]??2});
const wearOf=id=>{const w={...usual(id),...WEAR[id]};return w.pack==='own'&&!OWNED[w.own]?{...usual(id),hue:w.hue}:w};
// a second colour from the logo goes with every colour, and hair that hangs runs into a third
const warm=h=>h>=315||h<75,second=h=>warm(h)?'#4fc8ff':'#ff2e88',third=h=>css(neon((h+(h<120||h>315?-58:50)+360)%360));
// nothing chosen yet
const NONE={c:()=>'none',d:()=>'<rect x="5" y="5" width="54" height="54" rx="14"/>'};
let faceNo=0;
const wearKey=w=>{let h=5381;for(const c of JSON.stringify({...w,hue:0})+(w.pack==='own'?(OWNED[w.own]||{}).v:''))h=(h*33^c.charCodeAt(0))>>>0;return h.toString(36)};
function wearFace(b,{px=28,state='idle',cls='',wear,ink}={}){
  const w0=wear||wearOf(b.id),w={...w0,fig:w0.fig??0},key=ink||(wear?'draft':b.id),k='f'+(++faceNo),own=w.pack==='own'&&OWNED[w.own],p=own?null:w.pack==='own'?NONE:packOf(w.pack)||PACKS[0];
  return`<svg class="face lk ${own?ownClass(own,w):p.c(w)} ${state} ${cls}" data-bot="${b.id}~${wearKey(w)}"${own&&own.pet?` data-pet="${w.own}"`:''} width="${px}" height="${px}" viewBox="0 0 64 64" style="--c:var(--k-${key});--t:var(--t-${key});--cw:var(--k-${key}-w);--ax:var(--k-${key}-a);--tx:var(--k-${key}-u)" aria-hidden="true">${own?ownFace(k,own,w,px):p.d(b,k,w)}</svg>`}
const letter0=face;face=(b,o)=>b.id==='talia'?letter0(b,o):wearFace(b,o);
// colours: neon and nearly white for every bot, and for light without a dark body what can be seen on this theme's ground
const hues=()=>IDS.map(id=>[id,wearOf(id).hue]);
const inkAll=()=>{const r=document.documentElement.style;for(const[id,h]of hues()){r.setProperty('--k-'+id,css(neon(h)));r.setProperty('--k-'+id+'-w',css(lch(.97,.04,h)));r.setProperty('--k-'+id+'-a',second(h));r.setProperty('--k-'+id+'-u',third(h))}};
const inkGround=(el,id,mode)=>{const{L}=lookOf(id,mode),gr=[L.window,L.panel,L.raised].map(c=>over(c,W));el.style.setProperty('--night',lum(gr[0])<.179?1:0);for(const[n,h]of hues())el.style.setProperty('--t-'+n,css(tube(h,gr)))};
const applyTheme0=applyTheme;applyTheme=(el,id,mode,bots)=>{applyTheme0(el,id,mode,bots);inkGround(el,id,mode)};
// the colours of one that is not saved yet, for the window it is chosen in
const inkWear=(h,id,mode)=>{const L=lookOf(id,mode).L;return`--k-draft:${css(neon(h))};--k-draft-w:${css(lch(.97,.04,h))};--k-draft-a:${second(h)};--k-draft-u:${third(h)};--t-draft:${css(tube(h,[L.window,L.panel,L.raised].map(c=>over(c,W))))}`};
Object.defineProperty(bot('max'),'note',{get:()=>''});

// ---- looks people bring. {n, v, src:{idle,working,needs,sleep}, pet, motion, cut}: a picture for each state, or one sheet with rows of frames.
// They are shown as pictures, never run: a script in an SVG does nothing. An empty border is cut away
const OWNED={},FALL={idle:['idle'],working:['working','idle'],needs:['needs','working','idle'],muted:['sleep','idle'],offline:['sleep','idle'],new:['idle']};
const MOTIONS=['look','breathe','hop','sway','glitch','none'],CUTS=['none','round','panel'];
const howOwn=(o,w)=>({motion:w.motion||o.motion||(o.src&&o.src.idle.anim?'none':'look'),cut:w.cut||o.cut||'none'});
const ownClass=(o,w)=>{const h=howOwn(o,w);return`own cut-${o.pet?'none':h.cut} mo-${h.motion}${o.pet?' pet':''}`};
const CELL=[192,208],PETROW={idle:0,working:7,needs:6,muted:0,offline:5,new:0},
 PETMS=[[280,110,110,140,140,320],[...Array(7).fill(120),220],[...Array(7).fill(120),220],[140,140,140,280],[140,140,140,140,280],[...Array(7).fill(140),240],[...Array(5).fill(150),260],[...Array(5).fill(120),220],[...Array(5).fill(150),280]];
const LEAN='M14.500 1H63L49.500 63H1Z';
function ownFace(k,o,w,px){
  const cut=o.pet?'none':howOwn(o,w).cut,clip=cut==='round'?'<circle cx="32" cy="32" r="30"/>':cut==='panel'?`<path d="${LEAN}"/>`:'',ring=cut==='round'?'<circle class="w-fr" cx="32" cy="32" r="30"/>':cut==='panel'?`<path class="w-fr" d="${LEAN}"/>`:'';
  let pics;
  // a pet is as large as it is at rest and at work; when it jumps it may leave its place, but never its cell of the sheet
  if(o.pet){const[x,y,bw,bh]=o.pet.box,s=64/Math.max(bw,bh);pics=`<g class="w-mv"><svg x="${f1(32-(x+bw/2)*s)}" y="${f1(64-(y+bh)*s)}" width="${f1(CELL[0]*s)}" height="${f1(CELL[1]*s)}" viewBox="0 0 ${CELL.join(' ')}"><image class="w-sheet" href="${o.pet.url}" width="${o.pet.w}" height="${o.pet.h}"/></svg></g>`}
  else{const by=new Map,calm=st=>rest.matches||!['working','needs'].includes(st);
    for(const st in FALL){const from=FALL[st].find(s=>o.src[s])||'idle',key=from+(calm(st)&&o.src[from].still?'|still':'');by.set(key,[...(by.get(key)||[]),st])}
    pics=[...by].map(([key,sts])=>{const[from,still]=key.split('|'),q=o.src[from],[x,y,bw,bh]=q.box,s=(clip?Math.max:Math.min)(64/bw,64/bh);
      return`<g class="w-mv ${sts.map(s=>'f-'+s+(from==='idle'&&(s==='working'||s==='needs')?' mv-'+s:'')).join(' ')}"><image href="${still?q.still:q.url}" x="${f1(32-(x+bw/2)*s)}" y="${f1(32-(y+bh/2)*s)}" width="${f1(q.w*s)}" height="${f1(q.h*s)}" preserveAspectRatio="none"${q.w<=96&&px>=64?' style="image-rendering:pixelated"':''}/></g>`}).join('')}
  return clip?`<defs><clipPath id="${k}c">${clip}</clipPath></defs><g class="w-all"><g clip-path="url(#${k}c)">${pics}</g>${ring}</g>`:`<g class="w-all">${pics}</g>`}
const f1=v=>+v.toFixed(2);
// frames of a pet: at work and when it needs you they run on, at rest they play once and then stand still for a while
const petAt=new WeakMap;
setInterval(()=>{if(document.hidden)return;const now=performance.now();for(const e of document.querySelectorAll('svg[data-pet]')){
  const st=['needs','working','muted','offline','new'].find(s=>e.classList.contains(s))||'idle',im=e.querySelector('.w-sheet');if(!im)continue;let a=petAt.get(e);if(!a||a.st!==st){a={st,t:now,f:-1};petAt.set(e,a)}
  const row=PETROW[st],ms=PETMS[row],sum=ms.reduce((x,y)=>x+y,0);let f=0,t=(now-a.t)%(st==='idle'?sum+5000:sum);
  if(rest.matches||st==='muted'||st==='new')f=0;else if(st==='offline')f=ms.length-1;else if(t<sum)while(f<ms.length-1&&t>=ms[f])t-=ms[f++];
  if(a.f!==f||!im.hasAttribute('transform')){a.f=f;im.setAttribute('transform',`translate(${-f*CELL[0]} ${-row*CELL[1]})`)}}},50);
