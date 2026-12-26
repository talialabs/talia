// ---- everything below the mockup
function sections(){
 // who
 const who=document.createElement('div');who.className='who';for(const b of BOTS.slice(0,5)){const a=document.createElement('article');a.innerHTML=`<div class="plate" data-ground><span class="on-w" style="display:contents;${hue('w',b.id)}">${face(b,{px:104,state:'needs',cls:'big'})}</span><span class="small on-w" style="${hue('w',b.id)}">${face(b,{px:28,state:'idle'})}</span></div><h3>${b.name}</h3><p>${b.job}. ${WHO[b.id][0]}</p><q>${WHO[b.id][1]}</q>`;who.append(a)}
 sect('Who they are','Letter, colour, eye, page and voice are the bot’s own. The cut, the paper and every button are Talia’s.','',who);
 // states
 const ST=[['idle','Idle','the eye is shut, nothing moves'],['working','Working','brighter, it looks around'],['needs','Needs you','full ink, one dot'],['muted','Muted','no colour, no dot'],['offline','Offline','the halves have slipped'],['new','Before you let it in','no cut yet']];
 const st=ground('states',ST.concat([['many','More than one thing','a number']]).map(([k,n,w])=>{const f=k==='many'?'needs':k;return`<div><span class="on-w" style="display:contents;${hue('w','mia')}">${face(bot('mia'),{px:72,state:f})}</span><span class="rs on-w">${['mia','rex','otto'].map(i=>`<span style="${hue('w',i)}">${face(bot(i),{px:28,state:f})}</span>`).join('')}${k==='needs'?'<i class="bd"></i>':k==='many'?'<span class="badge n" style="right:-7px;top:-5px">3</span>':''}</span><span class="st"><b>${n}</b>${w}</span></div>`}).join('')+`<div><span class="on-w" style="display:contents;${hue('w','max')}">${face(bot('max'),{px:72,state:'needs'})}</span><span class="rs on-w">${['mia','max'].map(i=>`<span style="${hue('w',i)}">${face(bot(i),{px:28,state:'idle'})}</span>`).join('')}</span><span class="st"><b>Max, beside Mia</b>a letter is worn once</span></div>`);
 sect('What a face tells you','','',st);
 // the row
 const side=[0,0,256,430];
 sect('One, four, ten','The row stands still. New bots join at the end; an eighth starts a second line.','grid g4',
  fig(still({w:900,h:820,crop:side,s:{bots:['mia'],need:{mia:1}}}),'<b>One</b> says what it wants'),
  fig(still({w:900,h:820,crop:side,s:{bots:five.slice(0,4),need:{mia:1}}}),'<b>Four</b>'),
  fig(still({w:900,h:820,crop:side,s:{bots:ten,need:{mia:1,bea:4},st:{rex:'working',juno:'working',sol:'muted',huck:'offline'}}}),'<b>Ten</b>, two of them asking'),
  fig(still({w:900,h:820,crop:side,s:{bots:[]}}),'<b>None</b>: no row, no hint'));
 sect('Wherever the list goes, the faces go','','grid g4',
  fig(still({w:900,h:820,crop:side,s:{list:'short',need:{mia:1}}}),'<b>Short list</b>'),
  fig(still({w:900,h:820,crop:[0,0,256,430],s:{collapsed:true,need:{mia:1}}}),'<b>Sidebar hidden</b>: down the rail'),
  fig(still({w:900,h:820,crop:side,s:{need:{mia:1},hints:true}}),'<b>Control held</b>: 1 to 9 opens them. Command stays with the threads'),
  fig(still({w:900,h:820,crop:side,s:{need:{mia:1},focusBot:'otto',keys:true}}),'<b>Tab</b> to the row, arrows, Enter'));
 // journey
 const jw=1180,jh=760;
 sect('From the badge and back','','grid g2x',
  fig(still({wide:1,pc:[0,0,470,470],w:jw,h:jh,s:{w:jw,need:{mia:1},peek:{id:'mia',x:4,y:128}}}),'<b>1</b> Rest on the face: answer here, without leaving'),
  fig(still({wide:1,pc:[256,0,500,560],w:jw,h:jh,s:{...inBot('mia'),need:{mia:1}}}),'<b>2</b> Or click: her chat with the words ready, and her page beside it'),
  fig(still({wide:1,pc:[256,0,500,560],w:jw,h:jh,s:{...inBot('mia'),need:{mia:1}},set2:s=>{s.need.mia=0;s.doneTasks.oskar=1;for(const m of s.chat.mia)if(m.lit)m.done='Sent to Oskar'}}),'<b>3</b> Answered: one line is left, and the way back'),
  fig(still({wide:1,pc:[754,0,426,480],w:jw,h:jh,s:{...inBot('mia'),need:{mia:1},detail:{mia:'oskar'}}}),'<b>4</b> One task: why, who said it, what she did'));
 // pages
 sect('Each page is theirs, each part is Talia’s','A list, the shape of a change, gauges, one good article, a path.','grid g4',...['rex','otto','vera','kit'].map(id=>fig(still({w:jw,h:900,crop:[754,0,426,640],s:{...inBot(id),need:{[id]:id==='vera'?0:1}}}),`<b>${bot(id).name}</b>, ${bot(id).page}`)));
 // adding
 const dl=[440,122,460,616];
 sect('Letting one in','The letter is whole until you say yes. Then the cut is made.','grid g3',
  fig(still({w:1340,h:860,crop:dl,s:{bots:five.slice(1),dialog:{step:'addr',id:'mia',on:{}}}}),'<b>1</b> Where it lives'),
  fig(still({w:1340,h:860,crop:dl,s:{bots:five.slice(1),dialog:{step:'ask',id:'mia',on:wanted('mia')}}}),'<b>2</b> What it may do'),
  fig(still({w:1340,h:860,crop:dl,s:{bots:five.slice(1),dialog:{step:'in',id:'mia',on:wanted('mia')}}}),'<b>3</b> Let in'));
 const firstDay=s=>{s.first.mia=1;s.chat.mia=hello('mia');s.st={mia:'working'}};
 sect('The first minute, and later','','grid g2x',
  fig(still({wide:1,pc:[256,0,500,480],w:jw,h:jh,s:inBot('mia'),set2:firstDay}),'She says what she does and asks one thing. Her page fills while she reads.'),
  fig(still({wide:1,pc:[0,60,470,480],w:jw,h:jh,s:{w:jw,menu:{x:26,y:122,items:null}},set:s=>{s.menu.items=botItems('mia')}}),'<b>Her menu</b>, on her face'),
  fig(still({wide:1,pc:[754,0,426,480],w:jw,h:jh,s:{...inBot('mia'),detail:{mia:'~mem'}}}),'<b>What she remembers</b>: every line says where it comes from, and can go'),
  fig(still({wide:1,pc:[260,20,900,900],w:jw,h:jh,s:{w:jw,settings:true,st:{vera:'muted',kit:'offline'}}}),'<b>Settings › Bots</b>: all in one place. The first one is added here'));
 // elsewhere
 sect('Elsewhere, smaller','','grid g2x',
  fig(still({w:900,h:760,crop:[258,286,634,468],s:{at:{q:'',i:0}},after:(a)=>{$('[data-ed]',a).textContent='@'}}),'<b>@</b> in any message'),
  fig(still({w:900,h:760,crop:[0,86,634,468],s:{menu:{x:150,y:170,items:null}},set:s=>{s.menu.items=threadItems('fog')}}),'<b>A thread’s menu</b>: two more lines'),
  fig(still({w:900,h:760,crop:[258,86,634,468],s:{menu:{x:470,y:330,items:null}},set:s=>{s.menu.items=msgItems()}}),'<b>A message’s menu</b>: two more lines'),
  fig(still({w:900,h:760,crop:[258,286,634,468],set:s=>{s.lines.fog=[{is:'line',face:'mia',text:'On your list for tomorrow, 09:00',link:['Open','bot:mia'],at:'14:35'}]},after:a=>{$('.talk',a).parentNode.scrollTop=1e5}}),'<b>What it leaves in the thread</b>: one line'));
 sect('Beside any thread','','grid g2x',
  fig(still({wide:1,pc:[754,0,426,640],w:jw,h:jh,set:s=>{s.right['thread:fog']={tabs:[{kind:'diff'},{kind:'page',bot:'rex'}],at:1};s.need.rex=1;s.detail.rex='44'}}),'Rex’s review as a tab beside the diff'),
  fig(still({wide:1,pc:[754,0,426,480],w:jw,h:jh,set:s=>{s.right['thread:fog']={tabs:[{kind:'diff'},{kind:'new'}],at:1}}}),'Every new tab offers their pages'));
 // small
 const ph=(o,c)=>fig(still({w:390,h:760,s:{size:'phone',w:390,...o}}),c);
 sect('Phone','','grid g4',ph({need:{mia:1}},'The list'),ph({...inBot('mia'),inside:true,need:{mia:1}},'Her chat'),ph({...inBot('mia'),inside:true,need:{mia:1},right:{'bot:mia':{tabs:[{kind:'page',bot:'mia'}],at:0,front:true}}},'Her page, the next tab'),ph({bots:ten,need:{mia:1,bea:4},st:{rex:'working',sol:'muted',huck:'offline'}},'Ten'));
 sect('Small window','One pane at a time, as Talia does already.','grid g2x',
  fig(still({wide:1,pc:[200,0,460,620],w:660,h:620,s:{size:'small',w:660,...inBot('mia'),need:{mia:1}}}),'Chat'),
  fig(still({wide:1,pc:[200,0,460,620],w:660,h:620,s:{size:'small',w:660,...inBot('mia'),need:{mia:1},right:{'bot:mia':{tabs:[{kind:'page',bot:'mia'}],at:0,front:true}}}}),'Page'));
 // themes
 const all=THEMES.flatMap(([id,l,c])=>modesOf(id).map(m=>fig(still({w:900,h:820,theme:id,mode:m,crop:[0,0,256,262],s:{bots:five,need:{mia:1},st:{rex:'working'}}}),`<b>${l}</b>${modesOf(id).length>1?' '+m:', '+c.note}`)));
 sect('In every theme, also a bad one','A bot brings only a hue. Talia finds the lightness that stands out from this ground and from the letter.','wall',...all);
 // blocks
 const EX=[
  ['group','a heading that folds, with rows',{is:'group',title:'Today',rows:[{sign:3,title:'Tell Oskar',end:'now',tone:'warn'},{sign:1,title:'Answer Ines',end:'17:00'}]}],
  ['row','a sign, a title, why it is here, when',{is:'row',sign:2,title:'Fix the lamp schedule',app:'thread',from:'A check failed',end:'17:00',opens:'lamp'}],
  ['note','words',{is:'note',text:'**One to fix.** The rest is good.'}],
  ['quote','who said it, when, a way there. Or your own words, to change before they go',{is:'quote',app:'chat',who:'Oskar',when:'16:20',text:'Does it work yet?',opens:'slack'}],
  ['code','a file and its changed lines',{is:'code',path:'contours.rs · 88',lines:['- while depth < 20 {','+ while depth <= deepest {']}],
  ['facts','names and values',{is:'facts',of:[['Due','today 17:00'],['Priority','High'],['New errors','none','good']]}],
  ['meter','how full, and where it should be',{is:'meter',label:'This week',value:'81%',at:81,mark:62,tone:'warn'}],
  ['bars','a few numbers over time',{is:'bars',label:'Tokens a day',value:'4.1 M',of:[['Tue',3.9],['Wed',4.4],['Thu',4.1,1]]}],
  ['steps','a path, and where it stands',{is:'steps',of:[['Tested','done','214 pass'],['With 10%','now','20 min'],['With everyone','todo']]}],
  ['buttons','up to three; one is the main one',{is:'buttons',of:[['Wait','neu','wait'],['To everyone','pri','all']]}]];
 const show=o=>JSON.stringify(o).replace(/"(\w+)":/g,'$1: ').replace(/,(?=\S)/g,', ').replace(/\{is: /,'{ is: ').replace(/pri/g,'main').replace(/neu/g,'plain');
 const lib=sect('Ten building blocks','A bot sends plain data. Talia draws it, on the page and in a card, in its own hand. No colours, sizes or pictures of its own.','lib',...EX.map(([n,w,d])=>{const f=document.createElement('figure');f.innerHTML=`<div class="ex" data-ground><div class="app lt">${`<div style="flex:1;min-width:0">${BLOCK[d.is](d,{s:{shut:{}},b:bot('mia')})}</div>`}</div></div><figcaption><b>${n[0].toUpperCase()+n.slice(1)}</b> ${w}</figcaption><pre>${esc(show(d))}</pre>`;for(const e of $$('[data-do]',f))e.removeAttribute('data-do');return f}));
 lib.querySelector('.lead').insertAdjacentHTML('beforeend',' <button class="data" aria-expanded="false">Show the data</button>');
 lib.querySelector('.data').onclick=e=>{const on=lib.classList.toggle('raw');e.target.textContent=on?'Hide the data':'Show the data';e.target.setAttribute('aria-expanded',on)};
 // open
 const loud=BOTS.slice(0,5).map(b=>`<span style="${hue('w',b.id)};--f-idle:var(--w-${b.id});--f-ink:var(--w-${b.id});--z:var(--w-hole)">${face(b,{px:24,state:'idle'})}</span>`).join(''),calm=BOTS.slice(0,5).map(b=>`<span style="${hue('w',b.id)}">${face(b,{px:24,state:'idle'})}</span>`).join('');
 const OPEN=[['What is a face?','A letter with Talia’s cut','A small creature, or a picture you pick'],
  ['How much colour?',`Only in the cut<span class="tryon on-w" data-ground>${calm}</span>`,`The whole letter<span class="tryon on-w" data-ground>${loud}</span>`],
  ['Which bots?','Rex, Otto, Vera and Kit are invented, to show four different jobs','Your own'],
  ['Sidebar hidden, or no bots?','The faces move into the narrow strip. Without bots there is no row','They hide with the list. Without bots a small plus stays'],
  ['Where is the first one added?','In the settings','In the sidebar']];
 const ol=document.createElement('ol');ol.className='decide';ol.innerHTML=OPEN.map(([q,a,b])=>`<li><h3>${q}</h3><p><small>Now</small>${a}</p><p><small>Or</small>${b}</p></li>`).join('');
 sect('Five things still open','These were chosen to get on. Each can still change.','',ol);
 // needs
 const d=document.createElement('div');d.className='two';d.innerHTML=NEEDTEXT+NEEDTEXT2;sect('What it takes','','',d);
 for(const e of $$('.g2x'))e.style.gridTemplateColumns=phonePage()?'1fr':'1fr 1fr';
}
const NEEDTEXT2=`<div><h3>The idea of Talia’s looks</h3><ol><li>Ink on paper. Colour is a signal, never decoration.</li><li>One cut. It opens while something works, and an eye looks out.</li><li>Still, unless something changed.</li><li>Small, quiet type. Things stay in their place; controls come when you reach for them.</li><li>Say it once, in short words.</li><li>Every colour comes from the theme.</li></ol></div>`;
const NEEDTEXT=`<div><h3>What Talia would need</h3><ul><li>A list of bots: address, letter, hue, eye, name of the page, rights.</li><li>The alphabet in this cut. Eleven letters are drawn.</li><li>One conversation for each, without an end, loaded backwards.</li><li>A way for the bot to say: working, needs you (how many), page changed.</li><li>The ten blocks, drawn once, for pages and cards.</li><li>A new kind of tab: a bot’s page. A new page in the settings: Bots.</li><li>A check on every call that the right was given. Approvals and secrets are never reachable.</li><li>Colour maths for hues: the contrast check exists already for themes made of two colours.</li></ul></div>`;
// ---- start
document.addEventListener('DOMContentLoaded',()=>{app=$('#app');fit();if(!strip.done){strip(S)}theme();listen();
 $('#ctl').addEventListener('click',e=>{const b=e.target.closest('[data-c]');if(!b)return;const[i,j]=b.dataset.c.split('.').map(Number),c=CTL()[i];const sc=$('#ctl').scrollLeft;c.fn(c.opts[j][0]);sync();$('#ctl').scrollLeft=sc;const n=$(`[data-c="${i}.${j}"]`);n&&n.focus({preventScroll:true})});
 $('#path').addEventListener('click',e=>{const b=e.target.closest('[data-p]');if(b){told=Math.min(told,+b.dataset.p);PATH[+b.dataset.p][1]();touched()}});
 sections();retheme();for(const p of $$('.pic'))p.fresh();
 let last=innerWidth;addEventListener('resize',()=>{if(innerWidth!==last){last=innerWidth;const was=S.size;if(!phonePage()&&was==='phone')S.size='desktop';fit();draw();for(const e of $$('.g2x'))e.style.gridTemplateColumns=phonePage()?'1fr':'1fr 1fr'}});
 if(!/quiet/.test(location.hash))setTimeout(()=>{if(!told&&!S.need.mia&&!S.st.mia)ask('mia')},3500)});
