// ---- what happens
const hello=id=>[{is:'line',icon:'SHIELD_CHECK',text:'You let '+bot(id).name+' in',at:'14:36'},{is:'say',text:`I’m ${bot(id).name}. ${HI[id][0]}\n\n${HI[id][1]}`},{is:'card',title:HI[id][4][0],blocks:[{is:'buttons',of:HI[id][4].slice(1).map(([l,d])=>[l,'neu','greet:'+id+'|'+d])}]}];
// ⌃ on a Mac, where ⌘1 to ⌘9 open threads; Alt elsewhere, where Ctrl does
const MAC=/Mac|iPhone|iPad/.test(navigator.platform||navigator.userAgent),BOTKEY=MAC?'Control':'Alt',THREADKEY=MAC?'Meta':'Control';
function fresh(o={}){const s={theme:'talia',mode:'dark',w:1360,size:'desktop',list:'cards',collapsed:false,inside:false,bots:BOTS.slice(0,5).map(b=>b.id),st:{rex:'working'},need:{},view:{kind:'thread',id:'fog'},lastThread:{kind:'thread',id:'fog'},tabs:[{kind:'thread',id:'fog'}],right:{},back:[],fwd:[],lines:{},first:{},chat:{},detail:{},shut:{},doneTasks:{},later:{},edits:{},till:{},wk:{},forgot:{},findq:{},only:{},from:null,keyName:MAC?'⌃':'Alt+',threadKey:MAC?'⌘':'Ctrl+',...o};
  for(const b of BOTS){s.chat[b.id]=CHATS[b.id]();s.right['bot:'+b.id]??={tabs:[{kind:'page',bot:b.id}],at:0};if(!s.need[b.id])for(const m of s.chat[b.id])if(m.lit&&b.id==='mia')m.held=1}
  s.right['thread:fog']??={tabs:[],at:0};return s}
// morph: the page keeps its nodes, so faces can move from one state to the next
function morph(a,b){ // a: live element, b: wanted element
  for(const n of [...a.attributes])if(!b.hasAttribute(n.name)&&n.name!=='contenteditable')a.removeAttribute(n.name);
  for(const n of b.attributes)if(a.getAttribute(n.name)!==n.value)a.setAttribute(n.name,n.value);
  if(a.hasAttribute('data-keep'))return;kids(a,b)}
function kids(a,b){const keyed=new Map;for(const c of a.children){const k=c.getAttribute('data-key');if(k)keyed.set(k,c)}
  const want=new Set([...b.children].map(c=>c.getAttribute('data-key')).filter(Boolean));for(const[k,c]of keyed)if(!want.has(k)){c.remove();keyed.delete(k)}
  let at=a.firstChild;for(const w of [...b.childNodes]){let m=null;const k=w.nodeType===1&&w.getAttribute('data-key');
    if(k){m=keyed.get(k)||null;if(m&&m.tagName!==w.tagName)m=null}else if(at&&at.nodeType===w.nodeType&&(at.nodeType!==1||at.tagName===w.tagName&&!at.getAttribute('data-key')))m=at;
    if(m){if(m!==at)a.insertBefore(m,at);else at=at.nextSibling;if(m.nodeType===3){if(m.data!==w.data)m.data=w.data}else if(m.nodeType===1){if(m.namespaceURI!=='http://www.w3.org/1999/xhtml'&&!m.classList.contains('face')){if(m.outerHTML!==w.outerHTML)m.replaceWith(w)}else if(m.classList.contains('face')&&m.dataset.bot===w.getAttribute('data-bot'))m.setAttribute('class',w.getAttribute('class')),m.setAttribute('width',w.getAttribute('width')),m.setAttribute('height',w.getAttribute('height'));else if(m.classList.contains('face'))m.replaceWith(w);else morph(m,w)}}
    else a.insertBefore(w,at)}
  while(at){const n=at.nextSibling;at.remove();at=n}}
function paint(app,s){const t=document.createElement('template');t.innerHTML=view(s);
  const keep=$('[data-scroll]',app),k0=keep&&keep.dataset.scroll,top=keep&&keep.scrollTop;if(k0)s.scrolls={...s.scrolls,[k0]:top};
  const ed0=$('[data-ed]',app);s.drafts??={};if(ed0)s.drafts[ed0.dataset.ed]=ed0.innerHTML;
  kids(app,t.content);const ed1=$('[data-ed]',app);if(ed1&&ed1!==ed0&&s.drafts[ed1.dataset.ed])ed1.innerHTML=s.drafts[ed1.dataset.ed];
  app.className=`app ${s.size} ${s.mode==='dark'?'dk':'lt'}${s.keys?' keys':''}${typeof NX!=='undefined'&&NX?' nx':''}`;
  const now=$('[data-scroll]',app);if(now){const k=now.dataset.scroll;if(k!==k0||s.toEnd){now.scrollTop=!s.toEnd&&s.scrolls&&s.scrolls[k]!=null?s.scrolls[k]:k.startsWith('bot')||s.toEnd?1e6:0;s.toEnd=false}}
}
const S=fresh();let app;
function strip(s){for(const b of BOTS)if(!s.need[b.id])s.chat[b.id]=s.chat[b.id].filter(m=>!m.ev);return s}
strip(S);
const draw=()=>{paint(app,S);if(typeof sync==='function'){sync();touched()}};
const theme=()=>{applyTheme(app,S.theme,S.mode,BOTS);document.documentElement.dataset.mode=S.mode};
const same=(a,b)=>a&&b&&a.kind===b.kind&&a.id===b.id;
function go(v,o={}){if(same(v,S.view)&&!o.force)return;S.at=null;S.peek=null;S.menu=null;S.toast=null;
  if(!o.silent){S.back.push({view:S.view,tabs:S.tabs});S.fwd=[]}
  if(v.kind==='bot'){if(S.view.kind==='thread')S.from={...S.view,title:threadTitle(S)};S.tabs=[...S.tabs.filter(t=>t.kind==='thread').slice(0,1),v];const c=S.chat[v.id].some(m=>m.lit&&!m.done);const r=S.right['bot:'+v.id];r.front=false;if(c)S.toEnd=true}
  else{S.lastThread=v;const had=S.tabs.some(t=>same(t,v));if(!had)S.tabs=[v]}
  S.right[keyOf(v)]??={tabs:[],at:0};S.view=v;S.inside=true;draw()}
function home(){if(S.from&&S.view.kind==='bot'){const t={kind:'thread',id:S.from.id};S.tabs=S.tabs.filter(x=>x.kind==='thread');go(t);S.from=null;draw()}}
function ask(id){if(S.need[id]||!S.bots.includes(id))return;const cur=S.chat[id];if(!cur.some(m=>m.is==='card'&&m.ev&&!m.done))S.chat[id]=[...CHATS[id](),...cur.filter(m=>m.mine)];if(id==='rex')S.rexDone='';if(id==='kit')S.kitDone=0;if(id==='otto')S.held=0;S.need[id]=1;if(S.st[id]==='working')delete S.st[id];if(id==='mia'){delete S.doneTasks.oskar;delete S.later.oskar;delete S.edits.oskar}if(S.view.kind==='bot'&&S.view.id===id)S.toEnd=true;draw()}
let tt;function say(text,o={}){S.toast={text,...o};draw();clearTimeout(tt);tt=setTimeout(()=>{S.toast=null;draw()},o.ms||3200)}
const ed=()=>$('[data-ed]',app);
function placeAt(el,dx=0,dy=0){const f=app.getBoundingClientRect(),r=el.getBoundingClientRect(),z=f.width/app.offsetWidth;return{x:(r.left-f.left)/z+dx,y:(r.bottom-f.top)/z+dy,l:(r.left-f.left)/z,t:(r.top-f.top)/z,w:r.width/z}}
const DO={
 thread:id=>go({kind:'thread',id}),bot:id=>{if(same({kind:'bot',id},S.view)&&S.size!=='phone')home();else go({kind:'bot',id},{force:S.size==='phone'})},
 collapse:()=>{S.collapsed=!S.collapsed;S.peek=null;draw()},
 back:()=>{const b=S.back.pop();if(!b)return;S.fwd.push({view:S.view,tabs:S.tabs});S.tabs=b.tabs;go(b.view,{silent:1})},
 forward:()=>{const b=S.fwd.pop();if(!b)return;S.back.push({view:S.view,tabs:S.tabs});S.tabs=b.tabs;go(b.view,{silent:1})},
 list:()=>{S.inside=false;draw()},home,
 fold:a=>{const[i,t,v]=a.split('|');S.shut[i+t]=v==='1';draw()},
 open:a=>{const[b,id]=a.split('|');S.detail[b]=id;const r=S.right['bot:'+b];if(S.view.kind==='bot'&&S.view.id===b)r.front=true;draw()},
 undetail:b=>{delete S.detail[b];draw()},
 rtab:i=>{const r=rightOf(S);r.at=+i;r.front=true;draw()},
 newtab:()=>{const r=rightOf(S);if(!r.tabs.some(t=>t.kind==='new'))r.tabs.push({kind:'new'});r.at=r.tabs.findIndex(t=>t.kind==='new');r.front=true;draw()},
 surface:k=>{const r=rightOf(S),t={kind:k.startsWith('pull')?'pull':SURF[k]?k:'diff'};r.tabs=r.tabs.filter(t=>t.kind!=='new');r.tabs.push(t);r.at=r.tabs.length-1;draw()},
 beside:id=>{const r=rightOf(S);r.tabs=r.tabs.filter(t=>t.kind!=='new'&&!(t.bot===id));r.tabs.push({kind:'page',bot:id});r.at=r.tabs.length-1;r.front=true;S.menu=null;draw()},
 tick:id=>{delete S.detail.mia;if(id==='oskar'&&S.need.mia)return DO.answer('mia|You told Oskar yourself');S.doneTasks[id]=1;delete S.later[id];draw()},
 snooze:id=>{delete S.detail.mia;S.later[id]='14:46';draw()},
 // one answer after the other, as the app's own questions do it
 part:a=>{const[b,v]=a.split('|'),m=S.chat[b].find(m=>m.parts&&!m.done);if(!m)return;m.ans=[...(m.ans||[]),+v];if(m.ans.length<m.parts.length){m.i=m.ans.length;return draw()}const n=m.ans.filter(Boolean).length;delete S.detail[b];DO.answer(b+'|'+(n?`Asked for ${n===1?'one change':'two changes'} on #44`:'Left #44 as it is'))},
 unfold:a=>{const[b,id]=a.split('|');const m=S.chat[b].find(m=>m.id===id);m.show=!m.show;draw()},
 memory:id=>{S.menu=null;S.detail[id]='~mem';const r=S.right['bot:'+id];if(!(S.view.kind==='bot'&&S.view.id===id))go({kind:'bot',id});r.at=Math.max(0,r.tabs.findIndex(t=>t.bot===id));r.front=true;draw()},
 forget:a=>{const[b,k]=a.split('|');S.forgot[b+k]=1;draw()},
 wakes:(id,el)=>{const p=placeAt(el),l=wakesOf(S,bot(id)),h=(l.length+1)*28+10;S.menu={x:Math.max(8,p.l-6),y:p.t-h-4,items:[...l.map(([t,on],i)=>({t,on,go:'wake:'+id+'|'+i}))]};draw()},
 wake:a=>{const[id,i]=a.split('|');S.wk[id]=wakesOf(S,bot(id)).map((w,j)=>j===+i?[w[0],w[1]?0:1]:w);S.menu=null;draw()},
 filt:(id,el)=>{const p=placeAt(el);S.menu={x:Math.min(p.l+p.w-190,app.offsetWidth-200),y:p.y+4,items:PAGES[id](S).only.map(([t],i)=>({t,on:(S.only[id]||0)===i,go:'pickonly:'+id+'|'+i}))};draw()},
 pickonly:a=>{const[id,i]=a.split('|');S.only[id]=+i;S.menu=null;draw()},
 answer:a=>{const[b,t]=a.split('|');for(const m of S.chat[b])if(m.is==='card'&&m.lit&&!m.done)m.done=t;S.need[b]=0;if(b==='mia'){delete S.detail.mia;if(/14:46/.test(t))S.later.oskar='14:46';else S.doneTasks.oskar=1}if(b==='kit')S.kitDone=t.includes('to everyone')?'all':t.includes('back')?'back':'wait';if(b==='rex')S.rexDone=t;if(b==='otto')S.held=t.includes('holds');if(S.peek){S.peek={...S.peek,done:t};setTimeout(()=>{S.peek=null;draw()},1300)}draw()},
 toast:t=>say(t),
 send:()=>{const e=ed();if(!e||!e.textContent.trim())return;const html=[...e.childNodes].map(n=>n.nodeType===3?esc(n.data):n.outerHTML||'').join(''),who=$('.chip[data-b]',e),v=S.view,said=e.textContent;e.innerHTML='';S.at=null;grow();
   const list=v.kind==='bot'?S.chat[v.id]:(S.lines[v.id]??=[]);list.push({is:'me',html,mine:1});S.toEnd=true;draw();
   const id=v.kind==='bot'?v.id:who&&who.dataset.b;if(!id)return;const was=S.st[id];S.st[id]='working';draw();
   setTimeout(()=>{if(was)S.st[id]=was;else delete S.st[id];if(v.kind==='bot'){list.push({is:'say',text:answerTo(S,id,said),mine:1})}else list.push({is:'line',face:id,text:INLINE[id]||'Noted',link:['Open','bot:'+id],at:'14:35'});S.toEnd=true;draw()},1500)},
 pick:id=>put(`<span class="chip" contenteditable="false" data-b="${id}">${F(bot(id),'r',16,'idle')}${bot(id).name}</span>`),
 pickt:id=>put(`<span class="chip" contenteditable="false">${I('THREADS',13)}${esc(THREADS.find(t=>t.id===id).title)}</span>`),pickf:f=>put(`<span class="chip" contenteditable="false">${I('FILE',13)}${f}</span>`),
 add:()=>{S.dialog={step:'addr',id:(BOTS.find(b=>!S.bots.includes(b.id))||BOTS[5]).id,on:null};S.dialog.on=wanted(S.dialog.id);draw()},
 ask:()=>{S.dialog.step='ask';draw()},right:k=>{S.dialog.on[k]=!S.dialog.on[k];draw()},
 rights:id=>{S.menu=null;S.dialog={step:'may',id,on:wanted(id)};draw()},
 letin:()=>{const d=S.dialog,id=d.id;if(d.step==='may'){S.dialog=null;return draw()}d.step='in';draw();setTimeout(()=>{S.dialog=null;if(!S.bots.includes(id))S.bots.push(id);S.settings=false;S.first[id]=1;S.chat[id]=hello(id);S.st[id]='working';go({kind:'bot',id})},1250)},
 greet:a=>{const[b,t]=a.split('|');const c=S.chat[b].find(m=>m.is==='card'&&!m.done);if(c)c.done=t;draw();setTimeout(()=>{delete S.st[b];S.first[b]=0;S.chat[b].push({is:'say',text:HI[b][2]});S.toEnd=true;draw()},2400)},
 close:()=>{S.dialog=null;S.menu=null;draw()},settings:()=>{S.settings=true;S.menu=S.peek=null;draw()},unset:()=>{S.settings=false;draw()},nights:()=>{S.nights=!S.nights;draw()},notes:()=>{S.notes=!S.notes;draw()},
 mute:a=>{const[id,till]=a.split('|');S.menu=null;if(S.st[id]==='muted'&&!till)delete S.st[id];else{S.st[id]='muted';S.till[id]=till||'15:36'}draw()},
 unbot:id=>{S.menu=null;S.dialog={step:'remove',id,on:{}};draw()},
 remove:id=>{S.menu=S.dialog=null;S.bots=S.bots.filter(b=>b!==id);if(S.view.id===id)home();draw()},
 task:t=>{S.menu=null;const[id,w,th=S.lastThread.id]=t.split('|');S.st[id]=S.st[id]||'working';(S.lines[th]??=[]).push({is:'line',face:id,text:w,link:['Open','bot:'+id],at:'14:35'});if(S.view.kind==='thread'&&S.view.id===th){S.toEnd=true;draw()}else say(w,{face:id,title:bot(id).name});setTimeout(()=>{if(S.st[id]==='working'&&id!=='rex')delete S.st[id];draw()},1500)},
 botmenu:(id,el)=>{const p=placeAt(el);S.menu={x:Math.max(8,Math.min(p.l-180,app.offsetWidth-226)),y:p.y+4,items:botItems(id)};draw()},
};
const botItems=id=>{const b=bot(id),m=S.st[id]==='muted';return[{t:'Open',go:'bot:'+id,k:S.keyName+(S.bots.indexOf(id)+1)},{t:`Open ${b.page} beside this thread`,go:'beside:'+id},'-',m?{t:'Speak again',go:'mute:'+id}:{t:'Mute for an hour',go:'mute:'+id},{t:'Mute until tomorrow',go:'mute:'+id+'|tomorrow'},'-',{t:`What ${b.name} remembers`,go:'memory:'+id},{t:`What ${b.name} may do…`,go:'rights:'+id},'-',{t:'Remove…',bad:1,go:'unbot:'+id}]};
const threadItems=id=>{const has=b=>S.bots.includes(b)&&S.st[b]!=='offline',x=[];if(has('mia'))x.push({face:'mia',t:'Remind me about this',go:'task:mia|On your list for tomorrow, 09:00|'+id});if(has('rex'))x.push({face:'rex',t:'Read this change',go:'task:rex|Reads this change next, about 6 minutes|'+id});return[{t:'Open to the side'},'-',{t:'Pin'},{t:'Snooze',sub:1},{t:'Settle'},{t:'Mark unread'},'-',...(x.length?[...x,'-']:[]),{t:'Rename…'},{t:'Copy other',sub:1},{t:'Add to message'},'-',{t:'Archive'},{t:'Delete…',bad:1}]};
const msgItems=()=>{const has=b=>S.bots.includes(b)&&S.st[b]!=='offline';return[{t:'Copy'},{t:'Quote in my answer'},{t:'Fork from here'},...(has('mia')||has('vera')?['-']:[]),...(has('mia')?[{face:'mia',t:'Make this a task',go:'task:mia|On your list, without a date'}]:[]),...(has('vera')?[{face:'vera',t:'Read up on this tonight',go:'task:vera|Looks into it tonight'}]:[])]};
function grow(){const e=ed();if(!e)return;const b=$('.send',app);b&&b.classList.toggle('on',!!e.textContent.trim())}
function put(html){const e=ed();e.focus();const sel=getSelection();let n=sel.anchorNode;if(!n||!e.contains(n)||n.nodeType!==3){n=[...e.childNodes].reverse().find(x=>x.nodeType===3);if(!n){n=document.createTextNode('@');e.append(n)}}
  const cut=n.data.lastIndexOf('@');const t=document.createElement('template');t.innerHTML=html;const chip=t.content.firstChild,rest=document.createTextNode('\u00a0');n.data=cut<0?n.data:n.data.slice(0,cut);n.after(chip);chip.after(rest);const r=document.createRange();r.setStart(rest,1);r.collapse(true);sel.removeAllRanges();sel.addRange(r);S.at=null;draw();grow()}
function typed(){const e=ed();grow();const sel=getSelection();const n=sel.anchorNode;let at=null;if(n&&n.nodeType===3&&e.contains(n)){const m=/(?:^|\s)@([\w.]*)$/.exec(n.data.slice(0,sel.anchorOffset).replace(/\u00a0/g,' '));if(m)at={q:m[1],i:0}}if(!!at!==!!S.at||at&&at.q!==S.at.q){S.at=at;draw()}}
function menuAt(ev,items){const f=app.getBoundingClientRect(),z=f.width/app.offsetWidth,h=items.length*27+8;S.menu={x:Math.min((ev.clientX-f.left)/z,app.offsetWidth-250),y:Math.max(8,Math.min((ev.clientY-f.top)/z,app.offsetHeight-h-8)),items};S.peek=null;draw()}
function ctx(ev){const e=ev.target.closest('[data-bot].bot,[data-ctx],.talk .txt');if(!e||!app.contains(e))return false;if(e.classList.contains('bot'))menuAt(ev,botItems(e.dataset.bot));else if(e.dataset.ctx)menuAt(ev,threadItems(e.dataset.ctx.split(':')[1]));else menuAt(ev,msgItems());return true}
// opened by keyboard: the message field has the focus, as in a thread. The answer is one step back, so two keys never send or release anything
const ready=()=>{if(S.view.kind!=='bot')return;const x=ed();x&&x.focus({preventScroll:true})};
function listen(){
  let hold,held=false,pk,pkOff;
  app.addEventListener('click',ev=>{if(held){held=false;ev.preventDefault();return}
    const e=ev.target.closest('[data-do]');if(S.menu&&!ev.target.closest('.menu')){S.menu=null;draw();if(!e)return}
    if(!e||!app.contains(e)){return}if(/^(close|unset)$/.test(e.dataset.do)&&e.matches('.scrim')&&ev.target.closest('[data-stop]'))return;
    const d=e.dataset.do;if(!d){S.menu=null;return draw()}const i=d.indexOf(':'),k=i<0?d:d.slice(0,i),a=i<0?undefined:d.slice(i+1);if(S.menu&&k!=='botmenu')S.menu=null;clearTimeout(pk);DO[k]&&DO[k](a,e);touched()});
  app.addEventListener('contextmenu',ev=>{if(ctx(ev))ev.preventDefault()});
  app.addEventListener('pointerdown',ev=>{S.keys=false;app.classList.remove('keys');if(ev.pointerType==='touch'){clearTimeout(hold);hold=setTimeout(()=>{if(ctx(ev))held=true},480)}if(ev.target.closest('.menu,.mr'))ev.preventDefault()});
  for(const n of['pointerup','pointercancel','pointermove'])app.addEventListener(n,ev=>{if(n!=='pointermove'||Math.abs(ev.movementY)+Math.abs(ev.movementX)>4)clearTimeout(hold)});
  app.addEventListener('pointerover',ev=>{if(ev.pointerType==='touch')return;const e=ev.target.closest('.bot[data-bot]');if(e){clearTimeout(pkOff);clearTimeout(pk);if(S.menu||S.dialog)return;pk=setTimeout(()=>{if(S.menu||S.dialog||S.settings)return;const p=placeAt(e);S.peek={id:e.dataset.bot,x:S.collapsed?p.l+p.w+8:Math.max(8,p.l-4),y:S.collapsed?p.t-6:p.y+6};draw()},S.peek?60:450)}else if(!ev.target.closest('[data-peek]')){clearTimeout(pk);if(S.peek&&!S.peek.done){clearTimeout(pkOff);pkOff=setTimeout(()=>{S.peek=null;draw()},140)}}else clearTimeout(pkOff)});
  app.addEventListener('pointerleave',()=>{clearTimeout(pk);if(S.peek&&!S.peek.done)pkOff=setTimeout(()=>{S.peek=null;draw()},140)});
  app.addEventListener('input',ev=>{if(ev.target.closest('[data-ed]'))typed();const f=ev.target.closest('[data-find]'),d=ev.target.closest('[data-edit]');if(f){S.findq[f.dataset.find]=f.value;draw()}if(d)S.edits[d.dataset.edit]=d.textContent});
  app.addEventListener('paste',ev=>{ev.preventDefault();document.execCommand('insertText',false,ev.clipboardData.getData('text/plain'))});
  let ht;addEventListener('keydown',ev=>{const inApp=app.contains(document.activeElement)||document.activeElement===document.body;if(!inApp)return;
    if((ev.key===BOTKEY||ev.key===THREADKEY)&&!ev.repeat){const k=ev.key===BOTKEY?'hints':'hintsT';if(k==='hints')ev.preventDefault();clearTimeout(ht);ht=setTimeout(()=>{S[k]=true;draw()},200);return}
    const dg=/^Digit([1-9])$/.exec(ev.code),mb=MAC?ev.ctrlKey&&!ev.metaKey:ev.altKey&&!ev.ctrlKey,mt=MAC?ev.metaKey:ev.ctrlKey&&!ev.altKey;if(dg&&(mb||mt)){const id=mb?S.bots[dg[1]-1]:(THREADS[dg[1]-1]||{}).id;if(id){ev.preventDefault();S.keys=true;S.hints=S.hintsT=false;clearTimeout(ht);if(mt)go({kind:'thread',id});else{DO.bot(id);ready()}touched()}return}
    const own=ev.target.closest&&ev.target.closest('[data-find],[data-edit]');if(own){if(ev.key==='Escape'){if(own.dataset.find&&own.value){own.value='';S.findq[own.dataset.find]='';draw()}else own.blur()}return}
    if(ev.key==='Enter'&&S.dialog){const x=$('.dlg .btn.pri',app);if(x&&!(document.activeElement.closest&&document.activeElement.closest('.dlg'))){ev.preventDefault();x.click()}return}
    if(S.at){const rows=$$('.mr',app);if(ev.key==='ArrowDown'||ev.key==='ArrowUp'){ev.preventDefault();S.at.i=(S.at.i+(ev.key==='ArrowDown'?1:-1)+rows.length)%rows.length;return draw()}if((ev.key==='Enter'||ev.key==='Tab')&&rows[S.at.i]){ev.preventDefault();return rows[S.at.i].click()}if(ev.key==='Escape'){S.at=null;return draw()}}
    if(ev.key==='Escape'){if(S.dialog||S.menu||S.peek){S.dialog=S.menu=S.peek=null;return draw()}if(S.settings){S.settings=false;return draw()}if(S.view.kind==='bot'){ev.preventDefault();home();touched()}return}
    if(ev.target.closest&&ev.target.closest('[data-ed]')){if(ev.key==='Enter'&&!ev.shiftKey){ev.preventDefault();DO.send();touched()}return}
    if(ev.key==='Tab'||ev.key.startsWith('Arrow')){S.keys=true;app.classList.add('keys')}
    const bt=ev.target.closest&&ev.target.closest('.bots .bot');if(bt&&/^Arrow(Left|Right|Up|Down)$/.test(ev.key)){const l=$$('.bots .bot',app);const i=l.indexOf(bt)+(/Right|Down/.test(ev.key)?1:-1);l[(i+l.length)%l.length].focus();ev.preventDefault()}
    if(bt&&ev.key==='Enter'&&!bt.classList.contains('add')){ev.preventDefault();DO.bot(bt.dataset.bot);touched();return ready()}
    if((ev.key==='Enter'||ev.key===' ')&&ev.target.matches&&ev.target.matches('.br[role]')){ev.preventDefault();ev.target.click()}});
  const calm=()=>{clearTimeout(ht);if(S.hints||S.hintsT){S.hints=S.hintsT=false;draw()}};addEventListener('keyup',ev=>{if(ev.key===BOTKEY||ev.key===THREADKEY)calm()});
  addEventListener('blur',calm);
}
// The eyes. One look now and then, never a loop: between two looks nothing is drawn.
const LOOK={mia:[0,5,0,-5,0],rex:[-9,-3,3,9,-9],otto:[7,8,7],vera:[0,0,2,0],kit:[-7,0,7]},rest=matchMedia('(prefers-reduced-motion:reduce)');let tick=0;
setInterval(()=>{if(rest.matches||document.hidden)return;tick++;for(const e of $$('.face.working')){const l=LOOK[e.dataset.bot]||[0,4,-4];e.style.setProperty('--look',l[tick%l.length])}
  if(tick%3===0)for(const e of $$('.face.needs,.face.working'))if(Math.random()<.6){e.classList.add('blink');setTimeout(()=>e.classList.remove('blink'),140)}},1700);
