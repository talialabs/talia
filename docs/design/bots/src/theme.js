// ---- themes: the app's own mapping (look.rs) and its guided themes (themes/derive.rs)
const TH=DATA.themes, roleOf=(arr,r)=>parse(arr[TH.roles.indexOf(r)]);
const toLch=c=>{const [L,A,B]=rgb2lab(c);return[L,Math.hypot(A,B),Math.atan2(B,A)/D]};
const dRgb=([L,C,H])=>lch(L,C,H).map(Math.round);
const dMix=(a,b,t)=>a.map((v,i)=>v+(b[i]-v)*t);
const solve=(c,bg,want,lighter)=>{if(contrast(dRgb(c),bg)>=want)return c;let [lo,hi]=lighter?[c[0],1]:[0,c[0]];for(let i=0;i<18;i++){const m=(lo+hi)/2;(contrast(dRgb([m,c[1],c[2]]),bg)>=want)===lighter?hi=m:lo=m}return[lighter?hi:lo,c[1],c[2]]};
const wordsOn=b=>{const LW=[255,250,255],DW=[36,21,35],l=contrast(b,LW),d=contrast(b,DW);if(Math.max(l,d)>=4.5)return l>=d?LW:DW;return contrast(b,W)>=contrast(b,K)?W:K};
const faded=(bg,fg,want)=>{let best=fg,lo=0,hi=1;for(let i=0;i<12;i++){const t=(lo+hi)/2,c=dMix(fg,bg,t);if(contrast(c,bg)>=want){best=c;lo=t}else hi=t}return best};
function vivid(canvas,accent){
  const cv=toLch(canvas),ac=toLch(accent),dark=lum(canvas)<.179,C=ac[1],H=C<.02?cv[2]:ac[2];
  const tint=Math.min(.045,Math.max(.008,C*.22)),p=(n,d)=>dark?n:d,sh=(m,o)=>Math.min(C*o,m);
  const at=(by,c)=>dRgb([Math.min(.98,Math.max(.05,cv[0]+(dark?by:-by))),c,H]);
  const text=dRgb(solve([p(.95,.2),Math.min(C*.25,.035),H],canvas,7,dark));
  const sidebar=at(.045,tint*1.4),mut=at(p(.06,.04),sh(.06,.35)),act=dRgb([Math.min(.85,Math.max(.35,ac[0]+p(.06,-.02))),Math.max(C*.9,.06),(H+50)%360]);
  const fg=(std,f)=>dRgb(solve(toLch(parse(f)),dMix(canvas,parse(std),dark?.16:.08),4.6,dark));
  return{canvas,text,accent,focus:accent,sidebar,surface:at(.015,tint),surfaceRaised:at(.05,tint),surfaceOverlay:at(.075,tint),border:at(p(.16,.12),sh(.07,.35)),input:at(p(.21,.16),sh(.08,.4)),
   mutedForeground:faded(mut,text,4.6),messageSurface:at(p(.16,.1),sh(.13,.6)),messageAction:act,codeBackground:at(.035,tint*.8),sidebarMutedForeground:faded(sidebar,text,lum(sidebar)<.179?5.082:4.705),
   sidebarRowActive:at(p(.12,.09),sh(.1,.55)),sidebarBorder:at(p(.17,.12),sh(.08,.4)),
   errorForeground:fg(dark?'#fb414a':'#fb2c36',dark?'#ff6467':'#c10007'),warningForeground:fg('#fe9a00',dark?'#ffb900':'#bb4d00')};
}
const CUSTOM=[
  {id:'ferry',label:'Night ferry',note:'made with two colours',dark:vivid(parse('#171226'),parse('#c084fc'))},
  {id:'gum',label:'Bubblegum',note:'made with two colours',light:vivid(parse('#ff8fc7'),parse('#0a7d6c'))},
  {id:'mud',label:'Mud',note:'every colour set by hand, badly',light:{...vivid(parse('#8f8263'),parse('#7a6a3a')),canvas:parse('#8f8263'),text:parse('#5f5436'),mutedForeground:parse('#746948'),sidebar:parse('#857857'),sidebarRowActive:parse('#94876a'),surface:parse('#8b7e5f'),surfaceRaised:parse('#998c6d'),messageSurface:parse('#a09373'),border:parse('#7d714f'),codeBackground:parse('#84785a'),sidebarMutedForeground:parse('#6d6242'),sidebarBorder:parse('#7a6d4c'),input:parse('#6f6445')}},
];
const OWN={dark:{window:'#030303',panel:'#151515',raised:'#1e1e1e',strip:'#191919',card:'#161616',bubble:'#252525',code:'#1e1e1e',codeHead:'#171717',text:'#d4d4d4',title:'#f2f3f7',muted:'#8a8a8a',faint:'#666666',section:'#a3a3a3',line:'#2b2b2b',edge:'#303030',sline:'#ffffff14',input:'#ffffff1c',waiting:'#e6ac3d',failed:'#ff786c',ring:'#6e9bfb'},
 light:{window:'#e3e3e3',panel:'#f5f5f5',raised:'#fcfcfc',strip:'#fafafa',card:'#f8f8f8',bubble:'#fdfdfd',code:'#efefef',codeHead:'#efefef',text:'#252525',title:'#18181b',muted:'#636363',faint:'#7f7f7f',section:'#71717a',line:'#e2e2e2',edge:'#d4d4d4',sline:'#0000001a',input:'#d4d4d8',waiting:'#784b00',failed:'#ab0000',ring:'#4c75d2'}};
const FIXED={dark:{working:'#97b2ff',done:'#5ed56b',link:'#7aa2ff',added:'#5ed56b',removed:'#ff786c',input2:'#a5b4fc',shadow:'0 1px 3px rgba(0,0,0,.35)',menu:'0 4px 8px rgba(0,0,0,.3)',ic:'#ffffff10',merged:'#a78bfa'},
 light:{working:'#002dcc',done:'#006a0f',link:'#1b4ed8',added:'#006a0f',removed:'#ab0000',input2:'#4f46e5',shadow:'0 1px 3px rgba(0,0,0,.06)',menu:'0 4px 8px rgba(0,0,0,.12)',ic:'#0000000a',merged:'#7c3aed'}};
// role lookup of a shipped or custom theme -> the app's fields
function lookOf(themeId,mode){
  const own=OWN[mode],fx=FIXED[mode];let r=null;
  if(themeId!=='talia'){
    const c=CUSTOM.find(x=>x.id===themeId);
    if(c)r=k=>c[mode][k];
    else{const t=TH.list.find(x=>x.id===themeId),arr=mode==='dark'?t.variants.dark:t.colors;r=k=>roleOf(arr,k)}
  }
  let L={};
  if(!r){for(const k in own)L[k]=parse(own[k])}
  else{const cv=r('canvas'),tx=r('text'),mu=r('mutedForeground'),bw=mode==='dark'?W:K;
    L={window:r('sidebar'),panel:cv,raised:r('surfaceRaised'),strip:r('surface'),card:r('sidebarRowActive'),bubble:r('messageSurface'),code:r('codeBackground'),codeHead:r('codeBackground'),text:tx,title:mixLab(bw,tx,.45),muted:mu,faint:mixLab(cv,mu,.84),section:r('sidebarMutedForeground'),line:r('border'),edge:r('border'),sline:r('sidebarBorder'),input:r('input'),waiting:r('warningForeground'),failed:r('errorForeground'),ring:r('focus')}}
  return{L,fx,mode};
}
// a sleeping letter: the theme's own quiet colour, never as loud as a waking one, never lost
function asleep(muted,g,ink){const most=Math.max(3.2,contrast(ink,g)**.62);const full=readable(muted,g,3);let c=full;for(let t=.95;t>.3&&contrast(c,g)>most;t-=.05)c=mixLab(g,full,t);return c}
// What bots add. All of it is worked out from the look; a bot never names a colour.
function botVars(ground,L,hueList){
  const g=over(ground,W),ink=readable(L.title,g,4.5),idle=asleep(over(L.muted,g),g,ink),v={ink:css(ink),idle:css(idle),work:css(mixLab(idle,ink,.5)),hole:css(g),off:css(mixLab(g,ink,.34))};
  v.hues=hueList.map(h=>slash(h,g,ink)).map((c,i)=>[css(c),css(eyeOn(c,g,ink)),css(apart(c,idle)>=.15?c:nap(hueList[i],g,idle))]);
  const w=contrast(L.waiting,g)>=3?L.waiting:readable(L.waiting,g,3);v.badge=css(w);v.badgeInk=css(contrast(K,w)>=contrast(W,w)?K:W);
  return v}
function applyTheme(el,themeId,mode,bots){
  const{L,fx}=lookOf(themeId,mode),s=el.style;
  for(const k in L)s.setProperty('--'+k,css(L[k]));for(const k in fx)s.setProperty('--'+k,fx[k]);
  s.setProperty('--hover',`rgba(${L.text.map(Math.round)},.06)`);s.setProperty('--sel',`rgba(${L.text.map(Math.round)},.09)`);
  s.setProperty('--sep',`rgba(${L.text.map(Math.round)},.08)`);s.setProperty('--ring0',`rgba(${L.text.map(Math.round)},.11)`);
  s.setProperty('--btn',css(L.text));s.setProperty('--btnInk',css(L.panel));
  s.colorScheme=mode;
  // three grounds a face can stand on: the sidebar, a panel, something raised
  const hues=bots.map(b=>b.hue);
  for(const[n,g]of[['w',L.window],['p',L.panel],['r',L.raised]]){const v=botVars(g,L,hues);
    s.setProperty(`--${n}-ink`,v.ink);s.setProperty(`--${n}-hole`,v.hole);s.setProperty(`--${n}-off`,v.off);s.setProperty(`--${n}-idle`,v.idle);s.setProperty(`--${n}-work`,v.work);s.setProperty(`--${n}-badge`,v.badge);s.setProperty(`--${n}-badgeInk`,v.badgeInk);
    bots.forEach((b,i)=>{s.setProperty(`--${n}-${b.id}`,v.hues[i][0]);s.setProperty(`--${n}-${b.id}-e`,v.hues[i][1]);s.setProperty(`--${n}-${b.id}-z`,v.hues[i][2])})}
}
