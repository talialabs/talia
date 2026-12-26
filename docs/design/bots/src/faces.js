// ---- faces: letters of the same cut as talia's mark. 64 box, stem 20, bars 16 to 19, bowls of radius 20.
// d = the whole letter, e = where on the cut the eye sits, x = from where to where the cut runs
const LETTERS={
 t:{d:'M20 3H40V17H63V33H44V41Q44 45 48 45H63V61H40Q20 61 20 41V33H1V17H20Z',e:41,x:[1,63]},
 m:{d:'M1 61V3H43Q63 3 63 23V61H49V26H39V61H25V38H15V61Z',e:32,x:[1,63]},
 r:{d:'M5 61V3H25V9Q30 3 39 3H61V22H37Q25 22 25 34V61Z',e:29,x:[5,59]},
 o:{d:'M1 23Q1 3 21 3H43Q63 3 63 23V41Q63 61 43 61H21Q1 61 1 41ZM21 25V39Q21 43 25 43H39Q43 43 43 39V25Q43 21 39 21H25Q21 21 21 25Z',e:32,x:[1,63]},
 v:{d:'M0 3H22L32 33L42 3H64L43 61H21Z',e:32,x:[8,58]},
 k:{d:'M3 3H23V23L38 3H63L42 31L64 61H39L23 40V61H3Z',e:27,x:[3,49]},
 j:{d:'M26 3H60V41Q60 61 40 61H23Q3 61 3 41V37H22V40Q22 44 26 44H36Q40 44 40 40V20H26Z',e:46,x:[3,60]},
 s:{d:'M61 3V19H27Q21 19 21 22Q21 25 27 25H43Q63 25 63 43Q63 61 43 61H3V45H37Q43 45 43 42Q43 39 37 39H21Q1 39 1 21Q1 3 21 3Z',e:32,x:[6,58]},
 b:{d:'M3 3H23V19H42Q62 19 62 39V41Q62 61 42 61H3ZM23 35V45H38Q42 45 42 41V39Q42 35 38 35Z',e:23,x:[3,55]},
 z:{d:'M3 3H61V20L29 44H61V61H3V44L35 20H3Z',e:34,x:[14,50]},
 x:{d:'M1 3H24L32 18L40 3H63L45 32L63 61H40L32 46L24 61H1L19 32Z',e:32,x:[8,56]},
 h:{d:'M3 3H23V17H41Q61 17 61 37V61H41V39Q41 33 35 33H23V61H3Z',e:23,x:[3,57]},
};
let faceId=0;
// eye: dot, two, bar, half, step. open 0..1 is animated by CSS (--open); the drawing holds both ends.
const EYES={
 dot:'<circle r="4.9"/>',
 two:'<circle cx="-6.2" r="3.7"/><circle cx="6.2" r="3.7"/>',
 bar:'<rect x="-2.3" y="-5.6" width="4.600" height="11.2" rx="1"/>',
 half:'<path d="M-6.4 -1.8H6.4A6.4 6.4 0 0 1 -6.4 -1.8Z"/>',
 step:'<path d="M-5.200 -5.200H5.200V5.200H-5.200Z"/>',
};
function face(bot,{px=28,state='idle',cls='',title}={}){
  const l=LETTERS[bot.letter],id='f'+(++faceId),C=49.5,w=3.12,hair=1.15,y=x=>C-x/2;
  const [a,b]=l.x,ey=y(l.e),n=v=>+v.toFixed(2);
  const half=(n1,edge)=>`<clipPath id="${id}${n1}"><path d="${edge}"/></clipPath>`;
  return `<svg class="face ${state} ${cls}" data-bot="${bot.id}" width="${px}" height="${px}" viewBox="-4 -4 72 72" aria-hidden="true"><defs>${half('u',`M-40-60H110V${n(y(110)-w-hair)}L-40 ${n(y(-40)-w-hair)}Z`)}${half('l',`M-40 130H110V${n(y(110)+w+hair)}L-40 ${n(y(-40)+w+hair)}Z`)}${half('s',`M${a}-60H${b}V130H${a}Z`)}</defs>`+
  `<g clip-path="url(#${id}s)"><g transform="translate(${l.e} ${n(ey)}) rotate(-26.565)"><rect class="fslash" x="-90" y="-2.79" width="180" height="5.58"/></g></g>`+
  `<g transform="translate(${l.e} ${n(ey)}) rotate(-26.565)"><g class="feye">${EYES[bot.eye||'dot']}</g></g>`+
  `<g class="fu"><path clip-path="url(#${id}u)" fill-rule="evenodd" d="${l.d}"/></g><g class="fl"><path clip-path="url(#${id}l)" fill-rule="evenodd" d="${l.d}"/></g><path class="fw" fill-rule="evenodd" d="${l.d}"/></svg>`;
}
if(typeof module!=='undefined')module.exports={LETTERS,face,EYES};
