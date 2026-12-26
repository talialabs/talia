// ---- the page: six looks that come with talia, all mixed, and what people bring
const CARDS=[...PACKS.map(p=>[p.id,p.n]),['mix','Mixed'],['own','Your own']],OWNDEMO={mia:{own:'ghost'},rex:{own:'sunset',cut:'round',motion:'sway'},otto:{own:'disc'},vera:{own:'slime'},kit:{own:'sunset',cut:'panel',motion:'glitch'}};
const cardWear=(id,b)=>id==='own'?{pack:'own',hue:HUE[b],fig:0,...OWNDEMO[b]}:{pack:id==='mix'?MIX[b]:id,fig:IDS.indexOf(b),hue:HUE[b]};
let cardNow='girl';
const letterF=(i,px,state,wear)=>`<span class="on-w" style="display:contents;${hue('w',i)}">${wear?inkedFace(i,px,state,wear):face(bot(i),{px,state})}</span>`;
// a drawing outside the app has its colours on itself
const inkedFace=(i,px,state,wear)=>`<span style="display:contents;${inkWear(wear.hue,S.theme,S.mode)}">${wearFace(bot(i),{px,state,wear})}</span>`;
const putOn=id=>{cardNow=id;for(const k in WEAR)delete WEAR[k];if(id==='own'){PACK_NOW='girl';for(const b in OWNDEMO){WEAR[b]={pack:'own',...OWNDEMO[b]};OWNED[OWNDEMO[b].own].kept=1}}else PACK_NOW=id;relook()};
function sections(){
  const five=BOTS.slice(0,5).map(b=>b.id),ten=BOTS.slice(0,10).map(b=>b.id),side=[0,0,256,330];
  const live=(el,f)=>{const g=()=>{el.innerHTML=f();applyTheme(el,S.theme,S.mode,BOTS)};REDRAW.push(g);g();return el},div=cls=>{const d=document.createElement('div');d.className=cls;d.dataset.ground=1;return d};
  const pick=div('pick');pick.setAttribute('role','radiogroup');pick.setAttribute('aria-label','Look of the bots');
  live(pick,()=>CARDS.map(([id,n],i)=>`<button role="radio" data-look="${id}" aria-checked="${id===cardNow}"><span class="f">${five.map((b,j)=>letterF(b,48,['idle','working','needs','idle','working'][j],cardWear(id,b))).join('')}</span><span class="n">${n}</span></button>`).join(''));
  pick.onclick=e=>{const b=e.target.closest('button');if(b){const id=b.dataset.look;putOn(id);$(`[data-look=${id}]`,pick).focus({preventScroll:true})}};
  const bar=document.createElement('div');bar.className='openit';bar.innerHTML='<button>Change Mia’s look</button><span>In the app: right-click a bot, then “Change look…”</span>';bar.firstChild.onclick=()=>{S.bots.includes('mia')||S.bots.unshift('mia');DO.looks('mia');$('#stage').scrollIntoView({block:'center',behavior:rest.matches?'auto':'smooth'})};$('.mock').prepend(pick,bar);
  // the window
  const W1=1000,H1=656,ed=(wear,o={})=>still({w:W1,h:H1,crop:[112,12,776,632],s:{w:W1,bots:five,dialog:{step:'look',id:o.id||'mia',on:{},st:o.st||'working',w:{hue:2,...wear},bad:o.bad}}});
  sect('Change a look','','grid g2x edits',fig(ed({pack:'girl',fig:0,hue:2}),'<b>One of six</b>, then who it is, and any colour'),fig(ed({pack:'ball',fig:4,head:'horns',hue:228},{id:'rex',st:'needs'}),'<b>Balls</b> mix eyes and head: 121 of them'),
    fig(ed({pack:'own',fig:0,hue:2}),'<b>Your own</b>: drop it in'),fig(ed({pack:'own',own:'sunset',cut:'round',motion:'sway',hue:300},{id:'otto'}),'<b>One picture is enough</b>: Talia moves it. Or add one for each state'));
  // three ways
  const states=[['idle','Rests'],['working','Works'],['needs','Needs you'],['muted','Muted']];
  const way=(n,own,files,t)=>`<div class="way"><h3>${n}</h3><div class="ws">${states.map(([k,l])=>`<span>${letterF('mia',68,k,{pack:'own',hue:own.hue??2,fig:0,...own})}<small>${l}</small></span>`).join('')}</div><pre>${files}</pre><p>${t}</p></div>`;
  sect('Bring your own','','',live(div('ways'),()=>way('One picture',{own:'sunset',cut:'round',motion:'hop',hue:2},'sunset.svg','Talia moves it, in one of five ways, and puts the light around it.')+way('A picture for each state',{own:'disc',hue:228},'idle.svg\nworking.svg\nneeds.svg','Your drawings, your animation: SVG, GIF, WebP or PNG. What is missing, Talia fills in.')+way('A pet from Codex',{own:'ghost',hue:196},'pet.json\nspritesheet.png','The same two files that Codex uses for its pets, unchanged. Talia takes the moves it needs.')));
  // all of them
  sect('Six looks, eleven of each','','',live(div('rowsof'),()=>PACKS.map(p=>`<div><span class="rn">${p.n}</span>${IDS.map((b,i)=>letterF(b,64,i%3===1?'working':i%3===2?'needs':'idle',{pack:p.id,fig:i,hue:HUE[b]})).join('')}</div>`).join('')));
  const ST=[['idle','Rests'],['working','Works'],['needs','Needs you'],['muted','Muted'],['offline','Offline'],['new','Before you let it in']];
  sect('What it tells you','','',live(div('table'),()=>`<div class="hd1"><span></span>${ST.map(([,n])=>`<span>${n}</span>`).join('')}</div>`+[...PACKS.map(p=>[p.n,{pack:p.id,fig:0,hue:2}]),['Your own',{pack:'own',own:'ghost',fig:0,hue:2}]].map(([n,w])=>`<div><span class="rn">${n}</span>${ST.map(([k])=>`<span>${letterF('mia',56,k,w)}</span>`).join('')}</div>`).join('')));
  sect('In the app','','grid g4',
    fig(still({w:900,h:820,crop:side,s:{bots:ten,need:{mia:1,bea:4},st:{rex:'working',sol:'muted',huck:'offline'}}}),'Ten, two of them asking'),
    fig(still({w:900,h:820,crop:[0,0,340,430],s:{w:900,menu:{x:26,y:122,items:null}},set:s=>{s.menu.items=botItems('mia')}}),'“Change look…” in its menu'),
    fig(still({w:1340,h:860,crop:[440,196,460,592],s:{bots:five.slice(0,4),dialog:{step:'ask',id:'kit',on:wanted('kit')}}}),'Already when you let it in'),
    fig(still({w:390,h:760,s:{size:'phone',w:390,bots:five,dialog:lookStep('mia',{w:{pack:'cloak',fig:7,hue:196}})}}),'On the phone'));
  sect('Settings › Bots','','grid g2x',fig(still({w:1000,h:900,crop:[250,30,720,840],s:{w:1000,settings:true}}),'One look for all bots, and everything you brought'));
  const all=THEMES.flatMap(([id,l,c])=>modesOf(id).map(m=>fig(still({w:900,h:820,theme:id,mode:m,crop:[0,0,256,176],s:{bots:five,need:{mia:1},st:{rex:'working'}}}),`<b>${l}</b>${modesOf(id).length>1?' '+m:', '+c.note}`)));
  sect('In every theme','The look you chose at the top.','wall',...all);
  // bot-icons.html#look=flame opens with that look
  const asked=(/look=(\w+)/.exec(location.search+location.hash)||[])[1];if(CARDS.some(c=>c[0]===asked))putOn(asked);
  for(const e of $$('.g2x'))e.style.gridTemplateColumns=phonePage()?'1fr':'1fr 1fr';
}
