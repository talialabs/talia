// node packs-build.cjs : the app as it is, its bots in one of six looks or in what people bring -> ../bot-icons.html
const fs=require('fs'),p=require('path'),r=f=>fs.readFileSync(p.join(__dirname,f),'utf8'),noNode=s=>s.replace(/^if\(typeof module.*$/m,''),js1=f=>noNode(r(f+'.js'));
const start='// ---- start'+r('sections.js').split('// ---- start')[1];
// each family of looks is closed in itself, and its styles hold only for its own drawings
const box=(name,files,out)=>`const ${name}=(()=>{\n${files.map(js1).join('\n')}\nreturn{${out}}})();`;
const looks=[box('P_SHAPE',['shape'],'SHAPES,EYEKIND,EYEOF,LOOKS,blur,shapedEyes'),box('P_SIGN',['own'],'sign:signLook,HUE,IDS,neon,tube'),box('P_KIN',['own','kin'],'cloak:plainKin(CLOAKS),soul:plainKin(SOULS)'),box('P_ANIME',['own','anime'],'girl:animeLook,close:closeLook,skin:i=>GIRLS[i%GIRLS.length].tan||0')].join('\n');
const within=(f,g)=>r(f+'.css').replace(/^.*\[data-bot=.*$/gm,'').replace(/--ac:#4fc8ff/g,'--ac:var(--ax)').replace(/\.lk(?![\w-])/g,`.lk:where(${g.map(x=>'.g-'+x).join()})`);
const type={svg:'image/svg+xml',gif:'image/gif',png:'image/png',json:'application/json'},smp=l=>l.map(f=>[p.basename(f),type[f.split('.').pop()],fs.readFileSync(p.join(__dirname,'../samples',f)).toString('base64')]);
const samples='const SAMPLES='+JSON.stringify({sunset:smp(['sunset.svg']),slime:smp(['slime.gif']),disc:smp(['disc/idle.svg','disc/working.svg','disc/needs.svg','disc/look.json']),ghost:smp(['ghost/pet.json','ghost/spritesheet.png'])})+';';
const swaps=[["LOOK[e.dataset.bot]","LOOK[e.dataset.bot.split('~')[0]]"],
 ["{t:`What ${b.name} may do…`,go:'rights:'+id}","{t:`What ${b.name} may do…`,go:'rights:'+id},{t:'Change look…',go:'looks:'+id}"],
 ["${F(b,'r',24,m)}<span class=\"grow\">","<button class=\"fb\" data-do=\"looks:${b.id}\" aria-label=\"How ${b.name} looks\">${F(b,'r',24,m)}</button><span class=\"grow\">"],
 ["${F(b,'r',84,d.step==='in'?'needs':d.step==='may'?'idle':'new',{cls:'big'})}","<button class=\"fb\" data-do=\"looks:${b.id}\" aria-label=\"How ${b.name} looks\">${F(b,'r',84,d.step==='in'?'needs':d.step==='may'?'idle':'new',{cls:'big'})}${d.step==='in'?'':`<span class=\"pe\">${I('PENCIL',14)}</span>`}</button>"],
 ["${l.length?`<div class=\"sh2\"><span class=\"grow\">Speaking up","${lookSettings(s)}${l.length?`<div class=\"sh2\"><span class=\"grow\">Speaking up"]];
let app=['color','data','content','faces','theme','ui','ui2','ui3','act','page'].map(js1).join('\n');
for(const[a,b]of swaps){if(app.split(a).length!==2)throw Error('not once: '+a);app=app.replace(a,()=>b)}
// the examples are read first, then the page is put together
const later=start.replace("document.addEventListener('DOMContentLoaded',()=>{","document.addEventListener('DOMContentLoaded',async()=>{await samplesReady;inkAll();");
const js='const DATA='+r('data.gen.json')+';\n'+app.replace(/^/,'')+'\n'+looks+'\n'+samples+'\n'+['packs','packs-in','packs-edit','packs-page'].map(js1).join('\n')+'\n'+later;
const css=r('page.css').replace('/*ARCHIVO*/',fs.readFileSync(p.join(__dirname,'archivo.woff2')).toString('base64'))+[r('style.css'),within('shape',['shape']),within('own',['own','kin','anime']),within('kin',['kin']),within('anime',['anime']),r('packs.css'),r('packs-edit.css'),r('packs-page.css')].join('\n');
const html=r('page.html').replace('Bots in talia','Bot looks in talia').replace(/<h1>.*?<\/p>/,'<h1>Six looks, or your own</h1><p>Click one to put it on the bots. The rest of the app stays as it is.</p>');
fs.writeFileSync(process.argv[2]||p.join(__dirname,'../bot-icons.html'),html.replace('/*CSS*/',()=>css).replace('/*JS*/',()=>js.replace(/<\/script/g,'<\\/script')));
