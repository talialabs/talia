// ---- the page around the mockup
const THEMES=[['talia','Talia'],...TH.list.map(t=>[t.id,t.label==='talia Classic'?'Classic':t.label]),...CUSTOM.map(c=>[c.id,c.label,c])];
const modesOf=id=>{const c=CUSTOM.find(x=>x.id===id);return c?(c.dark?['dark']:['light']):['dark','light']};
const modeFor=(id,m)=>modesOf(id).includes(m)?m:modesOf(id)[0];
const phonePage=()=>innerWidth<=700;
let wish='dark',count=5;
const extra=()=>S.bots.filter(id=>!BOTS.slice(0,count).some(b=>b.id===id));
function seg(label,opts,cur,fn,cls=''){return{label,opts,cur,fn,cls}}
const setOne=st=>{delete S.st.mia;S.need.mia=0;S.chat.mia=S.chat.mia.filter(m=>!m.ev);if(st==='needs'){S.bots.includes('mia')||S.bots.unshift('mia');return ask('mia')}if(st!=='idle')S.st.mia=st;draw()};
let CTL=()=>[
 seg('Theme',THEMES.map(([id,l])=>[id,l,`<i class="sw" style="background:linear-gradient(117deg,${swatch(id)})"></i>`]),S.theme,v=>{S.theme=v;S.mode=modeFor(v,wish);retheme()}),
 seg('',[['dark','Dark'],['light','Light']],S.mode,v=>{wish=v;S.mode=modeFor(S.theme,v);retheme()}),
 seg('Mia',[['idle','Idle'],['working','Working'],['needs','Needs you'],['muted','Muted'],['offline','Offline']],S.need.mia&&!['muted','offline'].includes(S.st.mia)?'needs':S.st.mia||'idle',setOne),
 seg('Bots',[[0,'0'],[1,'1'],[4,'4'],[5,'5'],[10,'10']],S.bots.length,v=>{count=v;S.bots=BOTS.slice(0,v).map(b=>b.id);S.dialog=S.menu=S.peek=null;if(S.view.kind==='bot'&&!S.bots.includes(S.view.id))home();draw()}),
 seg('List',[['cards','Cards'],['short','Short']],S.list,v=>{S.list=v;draw()}),
 seg('Sidebar',[[0,'Open'],[1,'Hidden']],+S.collapsed,v=>{S.collapsed=!!v;draw()},'nophone'),
 seg('Size',[['desktop','Window'],['small','Small'],['phone','Phone']],S.size,v=>{S.size=v;if(v==='phone')S.inside=S.view.kind==='bot';fit();draw()},'nophone'),
];
function swatch(id){const m=modeFor(id,wish),{L}=lookOf(id,m),a=css(L.window),b=css(L.ring);return`${a} 0 50%,${b} 50% 100%`}
function sync(){const el=$('#ctl'),x=el.querySelector('.seg')&&el.querySelector('.seg').parentNode.scrollLeft;el.innerHTML=CTL().map((c,i)=>`<fieldset class="${c.cls}"><legend>${c.label}</legend><div class="seg">${c.opts.map((o,j)=>`<button data-c="${i}.${j}" aria-pressed="${o[0]===c.cur}"${c.label===''&&!modesOf(S.theme).includes(o[0])?' disabled':''}>${o[2]||''}${o[1]}</button>`).join('')}</div></fieldset>`).join('')}
function retheme(){theme();for(const e of $$('[data-ground]'))applyTheme(e,S.theme,S.mode,BOTS);$('#brand').innerHTML=logo(S.mode);for(const f of STILLS)f();draw()}
// size of the mockup: always real pixels, scaled down as one picture
function fit(){const st=$('#stage'),phone=phonePage();if(phone)S.size='phone';
  const [w,h]=S.size==='desktop'?[1360,820]:S.size==='small'?[660,760]:phone?[innerWidth,Math.min(760,Math.max(560,innerHeight-150))]:[390,780];
  S.w=w;const free=st.parentNode.clientWidth+(phone?32:0),z=Math.min(1,free/w);app.style.width=w+'px';app.style.height=h+'px';app.style.transform=z<1?`scale(${z})`:'';st.style.width=w*z+'px';st.style.height=h*z+'px'}
// the small journey, told by what has been done
let told=0;const PATH=[['A badge appears',()=>{ask('mia')}],['Click Mia',()=>DO.bot('mia')],['Answer',()=>DO.answer('mia|Sent to Oskar')],[phonePage()?'Back to your thread':'esc: back to your thread',()=>home()]];
function touched(){const at=S.need.mia&&S.view.kind!=='bot'?1:S.view.kind==='bot'&&S.view.id==='mia'?(S.need.mia?2:3):told>=3&&!S.need.mia?4:told;told=Math.max(told,at);$('#path').innerHTML=PATH.map((p,i)=>`<li class="${i<at?'ok':i===at?'on':''}"><button data-p="${i}">${p[0]}</button></li>`).join('')}
const draw0=draw;
// ---- pictures
const STILLS=[];
function still(o){ // {w,h,s:state,crop:[x,y,w,h],theme,mode,after}
  const el=document.createElement('div');el.className='pic'+(o.wide?' wide':'');const a=document.createElement('div');a.className='app';el.append(a);const inner=el;
  const go=()=>{const s=fresh(structuredClone(o.s||{}));if(s.view.kind==='bot')s.toEnd=true;Object.assign(s,o.more||{});if(o.set)o.set(s);s.w=o.w;strip(s);if(o.set2)o.set2(s);s.theme=o.theme||S.theme;s.mode=modeFor(s.theme,o.mode||S.mode);applyTheme(a,s.theme,s.mode,BOTS);a.style.width=o.w+'px';a.style.height=o.h+'px';paint(a,s);for(const e of $$('[contenteditable]',a))e.removeAttribute('contenteditable');if(o.after)o.after(a,s);for(const e of $$('button,[tabindex]',a))e.tabIndex=-1};
  const size=()=>{const pc=phonePage()&&o.pc,[x,y,w,h]=pc||o.crop||[0,0,o.w,o.h],free=el.clientWidth||w,z=Math.max(Math.min(1,free/w),o.wide&&!pc?.5:0)||1;a.style.transform=`scale(${z})`;a.style.left=-x*z+'px';a.style.top=-y*z+'px';el.style.height=h*z+'px';el.style.maxWidth=w+'px'};
  el.cw=o.pc?326:o.wide?590:(o.crop||[0,0,o.w])[2];STILLS.push(go);el.fresh=()=>{size();go()};new ResizeObserver(size).observe(el);return el}
const fig=(pic,cap)=>{const f=document.createElement('figure');f.style.setProperty('--fw',(pic.cw>640?590:pic.cw>600?500:pic.cw===590?590:Math.min(pic.cw,326))+'px');f.append(pic);if(cap)f.insertAdjacentHTML('beforeend',`<figcaption>${cap}</figcaption>`);return f};
const sect=(h,lead,cls,...kids)=>{const s=document.createElement('section');s.innerHTML=`<h2>${h}</h2>${lead?`<p class="lead">${lead}</p>`:'<p class="lead"></p>'}`;const d=document.createElement('div');d.className=cls;d.append(...kids);s.append(d);$('#rest').append(s);return s};
const ground=(cls,html)=>{const d=document.createElement('div');d.className=cls;d.dataset.ground=1;d.innerHTML=html;return d};
const five=BOTS.slice(0,5).map(b=>b.id),ten=BOTS.slice(0,10).map(b=>b.id);
const inBot=(id,o={})=>({view:{kind:'bot',id},tabs:[{kind:'thread',id:'fog'},{kind:'bot',id}],from:{kind:'thread',id:'fog',title:'Fog signal starts too late'},...o});
const WHO={mia:['Looks at the next thing on your list, and has the words ready.','“Oskar waits. Shall I send this?”'],rex:['Two eyes, and they read: left, right, next line.','“One to fix, one question.”'],otto:['Its eye is a needle. It stands where the limit stands.','“Week 81%. Hold the night work?”'],vera:['Heavy lid, up since five. Speaks once a day and never shows a dot.','“Did you know a horn is quieter in fog?”'],kit:['Hops one step for every stage a release has passed.','“1.8.2 to everyone?”']};
