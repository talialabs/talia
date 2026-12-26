// ---- files become a look. One picture; a picture for each state (idle, working, needs, sleep); or a pet made for Codex (pet.json and its sheet), as it is
const KINDS={png:'image/png',svg:'image/svg+xml',gif:'image/gif',webp:'image/webp'},SLOTOF={idle:/^(idle|rest|rests|default)$/i,working:/^(work|works|working|run|running)$/i,needs:/^(needs?|needs-you|wait|waiting|ask|asks)$/i,sleep:/^(sleep|asleep|muted|offline)$/i};
class Nope extends Error{}
const stem=n=>n.replace(/^.*\//,'').replace(/\.\w+$/,''),mb=n=>(n/2**20).toFixed(1)+' MB';
const pixels=(im,w,h,sx=0,sy=0,sw=im.naturalWidth,sh=im.naturalHeight)=>{const c=document.createElement('canvas');c.width=w;c.height=h;const x=c.getContext('2d',{willReadFrequently:true});x.drawImage(im,sx,sy,sw,sh,0,0,w,h);return[c,x]};
// where a picture is not empty, in its own pixels
function filled(im,w,h,sx=0,sy=0){try{const z=Math.min(1,160/Math.max(w,h)),a=Math.max(1,Math.round(w*z)),b=Math.max(1,Math.round(h*z)),d=pixels(im,a,b,sx,sy,w,h)[1].getImageData(0,0,a,b).data;let x0=a,y0=b,x1=-1,y1=-1;
  for(let y=0;y<b;y++)for(let x=0;x<a;x++)if(d[(y*a+x)*4+3]>24){x0=Math.min(x0,x);x1=Math.max(x1,x);y0=Math.min(y0,y);y1=Math.max(y1,y)}
  return x1<0?null:[x0/z,y0/z,(x1-x0+1)/z,(y1-y0+1)/z]}catch{return[0,0,w,h]}}
const around=l=>{l=l.filter(Boolean);if(!l.length)return null;const x=Math.min(...l.map(b=>b[0])),y=Math.min(...l.map(b=>b[1]));return[x,y,Math.max(...l.map(b=>b[0]+b[2]))-x,Math.max(...l.map(b=>b[1]+b[3]))-y]};
async function readPic(f){
  const ext=(/\.(\w+)$/.exec(f.name)||['',''])[1].toLowerCase();if(!KINDS[ext])throw new Nope(`${f.name} cannot be used. PNG, SVG, GIF and WebP can.`);
  if(f.size>4*2**20)throw new Nope(`${f.name} is ${mb(f.size)}. The limit is 4 MB.`);
  const bytes=await f.arrayBuffer(),url=URL.createObjectURL(new Blob([bytes],{type:KINDS[ext]})),im=new Image;im.src=url;try{await im.decode()}catch{URL.revokeObjectURL(url);throw new Nope(`${f.name} is broken, or not a picture.`)}
  const w=im.naturalWidth||256,h=im.naturalHeight||256,t=new TextDecoder('latin1').decode(bytes),anim=ext==='gif'?(t.match(/\x21\xf9\x04/g)||[]).length>1:ext==='webp'?t.includes('ANMF'):ext==='png'?t.includes('acTL'):/<animate|@keyframes/.test(t);
  const box=filled(im,w,h);if(!box)throw new Nope(`${f.name} is empty.`);
  let still;if(anim)try{const most=256/Math.max(w,h),z=ext==='svg'?most:Math.min(1,most);still=pixels(im,Math.round(w*z),Math.round(h*z))[0].toDataURL()}catch{}
  return{url,w,h,box,anim,still,file:f.name,im}}
let ownNo=0;
// files -> a look. With slot: one picture more for the look that is there already
async function readLook(list,slot,had){
  const files=[...list].filter(f=>!/^\./.test(f.name)),meta=files.find(f=>/^(pet|look)\.json$/i.test(f.name));let info={};
  if(meta)try{info=JSON.parse(await meta.text())||{}}catch{throw new Nope(`${meta.name} cannot be read.`)}
  let pics=files.filter(f=>f!==meta&&!/\.(json|md|txt)$/i.test(f.name));if(!pics.length)throw new Nope('There is no picture in it.');
  const word=(v,l)=>l.includes(v)?v:undefined,name=String(info.displayName||info.name||stem(pics[0].name)).slice(0,40),as={n:name[0].toUpperCase()+name.slice(1),v:++ownNo};
  if(meta&&/^pet/i.test(meta.name)){const want=stem(String(info.spritesheetPath||''));pics=[pics.find(f=>stem(f.name)===want)||pics[0]]}
  if(slot&&had&&!had.pet){if(pics.length>1)throw new Nope('One picture for one state, please.');const q=await readPic(pics[0]);return{...had,v:as.v,src:{...had.src,[slot]:q}}}
  if(pics.length===1){const q=await readPic(pics[0]),pet=q.w===CELL[0]*8&&q.h%CELL[1]===0&&q.h>=CELL[1]*9;
    if(meta&&/^pet/i.test(meta.name)&&!pet)throw new Nope(`A pet’s sheet is 1536 × 1872 pixels. This one is ${q.w} × ${q.h}.`);
    if(pet){const box=around([[0,6],[7,6]].map(([r,n])=>{const all=Array.from({length:n},(_,i)=>filled(q.im,CELL[0],CELL[1],i*CELL[0],r*CELL[1]));return around(all)})),asks=filled(q.im,CELL[0],CELL[1],0,6*CELL[1]);
      if(!box||!asks)throw new Nope('This sheet has no frames for rest, work or waiting.');return{...as,pet:{url:q.url,w:q.w,h:q.h,box:box.map(Math.round),file:q.file}}}
    return{...as,src:{idle:q},motion:word(info.motion,MOTIONS),cut:word(info.cut,CUTS)}}
  const src={};for(const f of pics){const k=Object.keys(SLOTOF).find(k=>SLOTOF[k].test(stem(f.name)));if(k&&!src[k])src[k]=await readPic(f)}
  if(!src.idle)throw new Nope('Which one is for rest? Call the files idle, working, needs and sleep.');
  return{...as,src,motion:word(info.motion,MOTIONS),cut:word(info.cut,CUTS)}}
// a dropped folder gives its files
async function dropped(dt){const go=e=>e.isFile?new Promise((a,b)=>e.file(f=>a([f]),b)):new Promise((a,b)=>e.createReader().readEntries(l=>a(Promise.all(l.slice(0,40).map(go)).then(x=>x.flat())),b));
  const es=[...dt.items||[]].map(i=>i.webkitGetAsEntry&&i.webkitGetAsEntry()).filter(Boolean);return es.length?(await Promise.all(es.map(go))).flat():[...dt.files]}
// the examples come as files and take the same way in as everybody's
const sampleFiles=k=>SAMPLES[k].map(([name,type,b])=>new File([Uint8Array.from(atob(b),c=>c.charCodeAt(0))],name,{type}));
const samplesReady=Promise.all(Object.keys(SAMPLES).map(async k=>{OWNED[k]={...await readLook(sampleFiles(k)),sample:1}}));
