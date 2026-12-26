// ---- made-up data, in the world of the app's own sample pictures
const PROJ=[['4a5565','99a1af'],['e7000b','ff6467'],['f54900','ff8904'],['e17100','ffb900'],['d08700','fdc700'],['5ea500','9ae600'],['00a63e','05df72'],['009966','00d492'],['009689','00d5be'],['0092b8','00d3f2'],['0084d1','00bcff'],['155dfc','51a2ff'],['4f39f6','7c86ff'],['7f22fe','a684ff'],['9810fa','c27aff'],['c800de','ed6aff'],['e60076','fb64b6'],['ec003f','ff637e']];
const projColor=(name,mode)=>{let n=0;for(const c of name.trim().toLowerCase())n=(n*31+c.codePointAt(0))%18;return'#'+PROJ[n][mode==='dark'?1:0]};
const P={lh:['Lighthouse','LE'],hm:['Harbour map','HM'],kl:['Keeper log','KL']};
const THREADS=[
 {id:'fog',p:'lh',title:'Fog signal starts too late',age:'now'},
 {id:'tables',p:'hm',title:'May I delete the old tide tables?',st:'approval',age:'12m'},
 {id:'lamp',p:'lh',title:'Lamp schedule for the winter',st:'done',age:'55m'},
 {id:'weather',p:'lh',title:'Update the weather client',st:'failed',age:'5h'},
 {id:'log',p:'kl',title:'First sketch of the keeper’s log',read:1,age:'3d'},
];
const WORKING={id:'buoys',p:'hm',title:'Draw the buoys from the new chart',st:'working',age:'4m'};
const STAT={approval:['APPROVAL','Approval','waiting','Needs approval'],done:['DONE','Done','done','Done'],failed:['FAILED','Failed','failed','Failed'],working:['RUNNING','Working 4m','working','Working']};

// A bot brings: a letter, a hue, one of five eyes, a word for its page. Nothing else about its looks.
const BOTS=[
 {id:'mia',name:'Mia',letter:'m',hue:128,eye:'dot',page:'Tasks',job:'Keeps your tasks and speaks up in time',now:'3 for today, one is waiting'},
 {id:'rex',name:'Rex',letter:'r',hue:330,eye:'two',page:'Reviews',job:'Reads every pull request before you do',now:'Reading #46, 9 of 31 files'},
 {id:'otto',name:'Otto',letter:'o',hue:215,eye:'bar',page:'Limits',job:'Watches limits, cost and disk',now:'Week at 81%'},
 {id:'vera',name:'Vera',letter:'v',hue:295,eye:'half',page:'Reading',job:'Reads the night’s articles and keeps three',now:'Kept 3 of 41 this morning'},
 {id:'kit',name:'Kit',letter:'k',hue:55,eye:'step',page:'Releases',job:'Takes each release from build to everyone',now:'1.8.2 is with 10% of people'},
 {id:'juno',name:'Jo',letter:'j',hue:165,eye:'dot',page:'Invoices',job:'Files invoices and asks for the missing ones',now:'2 invoices missing for November'},
 {id:'sol',name:'Sol',letter:'s',hue:95,eye:'two',page:'Training',job:'Plans your runs around the week',now:'Easy 8 km tomorrow'},
 {id:'bea',name:'Bea',letter:'b',hue:255,eye:'bar',page:'Mail',job:'Sorts mail and drafts the dull answers',now:'4 drafts to look at'},
 {id:'zoe',name:'Zoe',letter:'z',hue:10,eye:'half',page:'Words',job:'Ten new Spanish words a day',now:'10 for today'},
 {id:'huck',name:'Huck',letter:'h',hue:35,eye:'step',page:'Home',job:'Looks after the house and its machines',now:'Heating holds 20°'},
 // a letter is worn once: Mia has the m, so Max brings the next one of the name
 {id:'max',name:'Max',letter:'x',hue:190,eye:'two',page:'Updates',job:'Keeps the machines up to date',now:'3 updates, none is urgent',note:'Mia wears the m already, so Max wears the x.'},
];
const bot=id=>BOTS.find(b=>b.id===id);
