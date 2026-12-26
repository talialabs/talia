// ---- the window in which a bot gets its look, and the part of the settings about looks
const SHOWN=[['idle','Rests'],['working','Works'],['needs','Needs you'],['muted','Muted']],SLOTS=[['idle','Rests'],['working','Works'],['needs','Needs you'],['sleep','Asleep']];
const MOVENAME={look:'Look around',breathe:'Breathe',hop:'Hop',sway:'Sway',glitch:'Glitch',none:'None'},CUTNAME={none:'As it is',round:'Round',panel:'Slanted'},SKINS=['#ffe9e0','#c98a63','#8d5539'],TRY=[['sunset','Sunset'],['slime','Slime'],['disc','Disc'],['ghost','Ghost']];
const kindOf=o=>{if(o.pet)return'A pet, nine moves';const n=Object.keys(o.src).length;return n>1?n+' pictures':o.src.idle.anim?'One picture that moves':'One picture'};
const lookStep=(id,o={})=>({step:'look',id,on:{},st:'working',w:{...wearOf(id)},...o});
const thumb=(b,w,px,st='idle')=>F(b,'r',px,st,{wear:w});
const choice=(label,cls,inner)=>`<div class="lg ${cls}" role="radiogroup" aria-label="${label}">${inner}</div>`;
const pickOne=(go,on,inner,name,cls='')=>`<button class="lo ${cls}" role="radio" aria-checked="${!!on}" data-do="${go}"${name?` aria-label="${esc(name)}"`:''}>${inner}</button>`;
const seg3=(label,l,cur,go)=>`<div class="lsg" role="radiogroup" aria-label="${label}">${l.map(([v,n])=>`<button role="radio" aria-checked="${v===cur}" data-do="${go}:${v}">${n}</button>`).join('')}</div>`;
const head=(t,x='')=>`<div class="lh"><span class="grow">${t}</span>${x}</div>`;
function lookDialog(s){const d=s.dialog,b=bot(d.id),w=d.w,mine=w.pack==='own',o=mine?OWNED[w.own]:null,pk=mine?null:packOf(w.pack),n=mine?0:11;
  const row=(s.bots.includes(b.id)?s.bots:[...s.bots,b.id]).slice(0,7).map(id=>`<span class="lb${id===b.id?' it':''}">${id===b.id?thumb(b,w,26,d.st==='needs'?'needs':d.st):F(bot(id),'w',26,'idle')}${id===b.id&&d.st==='needs'?'<span class="badge"></span>':''}</span>`).join('');
  const parts=mine?ownParts(d,b,o):head(pk.one)+choice(pk.one,'fig',Array.from({length:n},(_,i)=>pickOne('lkset:fig|'+i,w.fig===i,thumb(b,{...w,fig:i},38,w.fig===i?'working':'idle'),pk.one+' '+(i+1))).join(''))
    +(pk.id==='ball'?head('Head')+choice('Head','fig',HEADS.map(h=>pickOne('lkset:head|'+h,(w.head||'ball')===h,`<svg width="30" height="30" viewBox="-2 -2 68 68" aria-hidden="true"><path class="hd" d="${P_SHAPE.SHAPES[h].d}"/></svg>`,P_SHAPE.SHAPES[h].n)).join('')):'')
    +(pk.id==='girl'?`<div class="l2"><div>${head('Picture')}${seg3('Picture',[['portrait','Portrait'],['close','Close-up']],w.crop||'portrait','lkset:crop|')}</div><div>${head('Skin')}${choice('Skin','dots',SKINS.map((c,i)=>pickOne('lkset:skin|'+i,(w.skin??P_ANIME.skin(w.fig))===i,`<i style="background:${c}"></i>`,['Light','Tan','Dark'][i])).join(''))}</div></div>`:'');
  return`<div class="scrim" data-do="lookoff"><div class="dlg look" style="${inkWear(w.hue,s.theme,s.mode)}" data-stop role="dialog" aria-label="How ${b.name} looks"><div class="lhd"><div class="dt grow">How ${b.name} looks</div><button class="tool" data-do="lookoff" aria-label="Close">${I('CLOSE')}</button></div><div class="lkb">
   <div class="lv"><div class="stg"><span>${thumb(b,w,132,d.st)}</span></div>${seg3('Show',SHOWN,d.st,'lkst')}<div class="lr" aria-label="In the sidebar">${row}</div><div class="lc">${head(mine?'Colour of the light':'Colour')}<div class="cl">${choice('Colour','dots',IDS.map(i=>pickOne('lkset:hue|'+HUE[i],w.hue===HUE[i],`<i style="background:${css(neon(HUE[i]))}"></i>`,'Colour '+(IDS.indexOf(i)+1))).join(''))}<input class="hs" type="range" min="0" max="359" value="${w.hue}" data-hue aria-label="Any colour"></div></div><button class="btn sm neu" data-do="lkmix">${I('SHUFFLE',14)}Surprise me</button></div>
   <div class="lf">${head('Look')}${choice('Look','packs',PACKS.map(p=>pickOne('lkpack:'+p.id,w.pack===p.id,thumb(b,{pack:p.id,fig:w.fig,hue:w.hue},36,w.pack===p.id?'working':'idle')+`<span>${SHORT[p.id]}</span>`)).join('')+pickOne('lkpack:own',mine,`<span class="yo">${mine&&o?thumb(b,w,36,'idle'):I('PLUS',18)}</span><span>Your own</span>`,'','you'))}
   ${parts}</div></div>
   <div class="btns"><button class="btn sm neu" data-do="lookoff">Cancel</button><button class="btn sm pri${mine&&!o?' dis':''}" data-do="looksave">Save</button></div></div></div>`}
const SHORT={girl:'Girls',cloak:'Cloaks',flame:'Flames',sign:'Signs',eyes:'Eyes',ball:'Balls'};
function ownParts(d,b,o){const w=d.w,bad=d.bad?`<p class="lbad" role="alert">${I('ERROR',14)}<span>${esc(d.bad)}</span></p>`:'';
  const list=Object.entries(OWNED).filter(([k,v])=>v.kept||k===w.own&&o);
  if(!o)return head('Your own')+`<div class="drop" data-drop><span class="dic">${I('PICTURE',20)}</span><b>Drop a picture here</b><span class="muted">or one for each state: idle, working, needs, sleep<br>or the folder of a Codex pet</span><button class="btn sm neu" data-do="lkfiles:">Choose files…</button><span class="faint">PNG, SVG, GIF or WebP, up to 4 MB</span></div>${bad}
   ${list.length?choice('Your own looks','fig',list.map(([k,v])=>pickOne('lkown:'+k,0,thumb(b,{pack:'own',own:k,hue:w.hue},38),v.n)).join('')):''}<p class="ltry"><span class="muted">Nothing at hand? Try</span>${TRY.filter(([k])=>OWNED[k]).map(([k,n])=>`<button data-do="lkown:${k}">${thumb(b,{pack:'own',own:k,hue:w.hue},22)}${n}</button>`).join('')}</p>`;
  const how=howOwn(o,w),moves=!o.pet&&!(o.src.working&&o.src.needs);
  return`<div data-drop class="odrop">${head(esc(o.n),`<span class="faint">${kindOf(o)}</span>`)}${choice('Your own looks','fig',list.map(([k,v])=>pickOne('lkown:'+k,k===w.own,thumb(b,{...(k===w.own?w:{hue:w.hue}),pack:'own',own:k},38,k===w.own?'working':'idle'),v.n)).join('')+`<button class="lo plus1" data-do="lkfiles:" aria-label="Add another">${I('PLUS',16)}</button>`)}
   ${o.pet?head('Its moves')+`<div class="slots">${[['idle','Rests','idle'],['working','Works','running'],['needs','Needs you','waiting'],['offline','No answer','failed']].map(([k,n,m])=>`<div class="lslot"><div class="mv1"><span class="sp">${thumb(b,w,40,k)}</span><b>${n}</b><span class="faint cut">${m}</span></div></div>`).join('')}</div>`:head('Pictures')+`<div class="slots">${SLOTS.map(([k,n])=>{const q=o.src[k],from=k==='working'?'moved by talia':k==='needs'?(o.src.working?'as at work':'moved by talia'):'dimmed';return`<div class="lslot" data-slot="${k}"><button data-do="lkfiles:${k}" aria-label="${n}: ${q?'another picture':'choose a picture'}"><span class="sp${q?'':' no'}">${q?`<img src="${q.url}" alt="">`:I('PLUS',14)}</span><b>${n}</b><span class="faint cut">${q?esc(q.file):from}</span></button>${q&&k!=='idle'?`<button class="sx" data-do="lkless:${k}" aria-label="Take away the picture for ${n}">${I('CLOSE',12)}</button>`:''}</div>`}).join('')}</div>`}${bad}
   ${moves?head('Movement')+seg3('Movement',MOTIONS.map(m=>[m,MOVENAME[m]]),how.motion,'lkset:motion|'):''}${o.pet?'':head('Edge')+seg3('Edge',CUTS.map(m=>[m,CUTNAME[m]]),how.cut,'lkset:cut|')}</div>`}
const dialog0=dialog;dialog=s=>s.dialog.step==='look'?lookDialog(s):dialog0(s);
// the settings: one look for all, and what was brought
const lookSettings=s=>{const own=Object.entries(OWNED).filter(([,v])=>v.kept),on=PACK_NOW,first=bot(s.bots[0]||'mia');
  return`<div class="sh2"><span class="grow">Looks</span><button class="btn sm neu" data-do="lkadd">Add your own…</button></div><div class="sbox"><div class="sr"><span class="grow"><b>All bots</b><span class="muted">Each keeps its colour. One of them alone: click its picture above.</span></span></div><div class="allp" role="radiogroup" aria-label="Look of all bots">${PACKS.map(p=>`<button role="radio" aria-checked="${on===p.id}" data-do="lkall:${p.id}">${F(first,'r',30,'idle',{ink:first.id,wear:{pack:p.id,fig:0}})}<span>${SHORT[p.id]}</span></button>`).join('')}</div>
   ${own.map(([k,v])=>{const who=s.bots.filter(i=>wearOf(i).own===k&&wearOf(i).pack==='own');return`<div class="sr">${F(first,'r',28,'idle',{ink:first.id,wear:{pack:'own',own:k}})}<span class="grow"><b class="cut">${esc(v.n)}</b><span class="muted cut">${kindOf(v)}${who.length?' · '+who.map(i=>bot(i).name).join(', '):' · nobody wears it'}</span></span><button class="tool" data-do="lkgone:${k}" aria-label="Remove ${esc(v.n)}">${I('TRASH',15)}</button></div>`}).join('')}</div>`};
const REDRAW=[];
const relook=()=>{inkAll();for(const f of REDRAW)f();retheme()};
const dressAll=p=>{PACK_NOW=p;for(const k in WEAR){const h=WEAR[k].hue;if(h!=null)WEAR[k]={hue:h};else delete WEAR[k]}};
const tidy=keep=>{for(const k in OWNED)if(!OWNED[k].kept&&!OWNED[k].sample&&k!==keep)delete OWNED[k]};
const leaveLook=()=>{S.dialog=S.dialog.back||null;draw()};
async function bring(files,slot){const d=S.dialog;if(!d||d.step!=='look')return;const had=OWNED[d.w.own];
  try{const got=await readLook(files,slot,d.w.pack==='own'?had:null);if(S.dialog!==d)return;const id='o'+got.v,same=slot&&d.w.pack==='own'&&had;delete got.kept;delete got.sample;
    if(same)got.base=had.base||(had.kept?d.w.own:undefined);else delete got.base;OWNED[id]=got;d.w={pack:'own',own:id,hue:d.w.hue,fig:d.w.fig,...(same?{motion:d.w.motion,cut:d.w.cut}:{})};d.bad='';tidy(id);if(slot)d.st=slot==='sleep'?'muted':slot}
  catch(e){d.bad=e instanceof Nope?e.message:'These files cannot be read.'}
  draw()}
const chooser=document.createElement('input');chooser.type='file';chooser.multiple=true;chooser.accept='.png,.svg,.gif,.webp,.json,image/png,image/svg+xml,image/gif,image/webp';chooser.hidden=true;let chooseFor='';
chooser.onchange=()=>{const l=[...chooser.files];chooser.value='';if(l.length)bring(l,chooseFor)};
Object.assign(DO,{
 looks:id=>{const back=S.dialog;S.menu=S.peek=null;S.dialog=lookStep(id,{back});draw()},
 lookoff:()=>{tidy();leaveLook()},
 lkst:v=>{S.dialog.st=v;draw()},
 lkset:a=>{const i=a.indexOf('|'),k=a.slice(0,i),v=a.slice(i+1).replace(/^:/,''),w=S.dialog.w;w[k]=/^(fig|skin|hue)$/.test(k)?+v:v;if(k==='fig')delete w.skin;if(k==='motion'&&S.dialog.st==='idle')S.dialog.st='working';draw()},
 lkpack:p=>{const d=S.dialog;d.bad='';d.w={pack:p,fig:d.w.fig??0,hue:d.w.hue,...(p==='own'?{own:wearOf(d.id).own}:{})};draw()},
 lkown:k=>{const d=S.dialog;d.bad='';d.w={pack:'own',own:k,fig:d.w.fig,hue:d.w.hue};draw()},
 lkfiles:k=>{chooseFor=k||'';chooser.multiple=!k;chooser.click()},
 lkless:k=>{const d=S.dialog,o=OWNED[d.w.own],src={...o.src};delete src[k];const id='o'+(++ownNo);OWNED[id]={...o,v:ownNo,src,kept:undefined,sample:undefined,base:o.base||(o.kept?d.w.own:undefined)};d.w={...d.w,own:id};tidy(id);draw()},
 lkmix:()=>{const d=S.dialog,r=n=>Math.floor(Math.random()*n),w=d.w,hue=r(360);if(w.pack==='own')d.w={...w,hue,motion:MOTIONS[r(5)],cut:CUTS[r(3)]};else d.w={pack:w.pack,fig:(w.fig+1+r(10))%11,hue,...(w.pack==='ball'?{head:HEADS[r(HEADS.length)]}:w.pack==='girl'?{crop:r(2)?'close':'portrait'}:{})};draw()},
 looksave:()=>{const d=S.dialog,w=d.w;if(w.pack==='own'){const o=OWNED[w.own];if(!o)return;if(o.base&&OWNED[o.base]){OWNED[o.base]={...o,base:undefined,sample:undefined,kept:1};delete OWNED[w.own];w.own=o.base}else o.kept=1}tidy();WEAR[d.id]={...w};S.dialog=d.back||null;relook()},
 lkall:p=>{dressAll(p);relook()},
 lkadd:()=>{DO.looks(S.bots[0]||'mia');DO.lkpack('own')},
 lkgone:k=>{if(OWNED[k].sample)delete OWNED[k].kept;else delete OWNED[k];for(const i in WEAR)if(WEAR[i].own===k)delete WEAR[i];relook()},
});
// a range keeps what was dragged, so the value is set by hand
const paint0=paint;paint=(a,s)=>{paint0(a,s);const r=$('input[data-hue]',a);if(r&&s.dialog&&s.dialog.w&&+r.value!==s.dialog.w.hue)r.value=s.dialog.w.hue};
document.addEventListener('DOMContentLoaded',()=>{document.body.append(chooser);const a=$('#app'),open=()=>S.dialog&&S.dialog.step==='look';
 a.addEventListener('input',e=>{if(e.target.matches('[data-hue]')&&open()){S.dialog.w.hue=+e.target.value;draw()}});
 addEventListener('keydown',e=>{if(open()&&e.key==='Escape'){e.stopImmediatePropagation();e.preventDefault();DO.lookoff()}},true);
 const over=e=>{const t=e.target.closest&&e.target.closest('.dlg.look');for(const x of $$('.over',a))x.classList.remove('over');if(!t)return null;const p=e.target.closest('[data-slot]')||$('[data-drop]',t)||$('.packs .you',t);p&&p.classList.add('over');return p};
 for(const n of['dragenter','dragover'])addEventListener(n,e=>{if(!open())return;e.preventDefault();over(e)});
 addEventListener('dragleave',e=>{if(!e.relatedTarget)for(const x of $$('.over',a))x.classList.remove('over')});
 addEventListener('drop',async e=>{if(!open())return;e.preventDefault();const p=over(e);if(!p)return;p.classList.remove('over');const slot=p.dataset.slot||'';const l=await dropped(e.dataTransfer);if(S.dialog&&S.dialog.w.pack!=='own')DO.lkpack('own');bring(l,slot)});
});
