// ---- on top of own.js: every bot is an anime girl. One face, one hand; the hair, one thing she wears and the colours make her somebody.
// Drawn on 128 units, head and shoulders. h hair, g hair that hangs (runs into her other neon at the tips), d hair in shadow, a her other neon, k ink, s skin, n skin in shadow, w light
const A=(c,d,x='')=>`<path class="a-${c}" d="${d}" ${x}/>`,AL=(c,d,w=2)=>`<path class="a-l${c}" stroke-width="${w}" d="${d}"/>`,both2=s=>s+`<g transform="matrix(-1 0 0 1 128 0)">${s}</g>`;
const BANGS='M25 68C23 34 39 13 64 13S105 34 103 68C99 62 96 56 95 49C92 57 88 62 81 66C83 59 82 52 79 45C75 55 68 62 57 66C60 60 61 55 60 49C54 58 46 63 37 65C40 60 40 55 39 50C34 56 29 61 25 68Z';
const LOCK='M27 48C21 68 22 92 29 110C35 99 39 82 37 60Z';
const GIRLS=[
 // long hair, headset with cat ears
 {back:A('g','M17 62C15 26 36 5 64 5S113 26 111 62C111 88 115 108 121 126C109 129 100 125 95 118H33C28 125 19 129 7 126C13 108 17 88 17 62Z'),
  front:A('h',BANGS)+both2(A('g',LOCK)),shine:'M35 38C42 27 52 23 64 23S86 27 93 38L87 36L82 40L75 33L68 38L60 33L52 39L46 35L41 41Z',
  on:AL('a','M17 62C17 24 38 3 64 3S111 24 111 62',5)+both2(A('a','M20 34L19 -3L50 9Z')+A('k','M25 24L25 7L39 12Z')+A('a','M10 56H22V84H10Z')+AL('k','M16 62V78',2)),mouth:'M56 94Q60 98 64 94.500Q68 98 72 94'},
 // short and wild, aerials on her ears
 {back:A('h','M19 66C12 40 22 13 50 7C47 3 48 -3 53 -6C56 0 62 4 70 4C97 7 114 32 108 62C112 72 113 82 121 90C110 93 103 91 98 87L94 101L84 96H44L34 101L30 87C24 91 17 93 7 90C15 82 19 74 19 66Z'),
  front:A('h','M24 72C20 38 38 12 66 12C92 12 106 38 104 72C99 65 97 58 96 50C93 58 88 64 80 69C83 60 81 51 76 43C72 55 62 64 49 68C53 61 55 55 54 48C48 57 40 62 31 65C34 60 34 56 33 52C29 58 26 64 24 72Z')+both2(A('h','M26 54C21 66 21 80 17 92C27 92 34 82 36 64Z')),shine:'M38 34C46 25 56 21 68 22C80 23 88 29 93 38L86 35L82 40L74 32L66 37L58 31L50 38L45 34Z',
  on:both2(A('a','M8 58L-2 16L15 50Z')+A('a','M7 54H22V82H12L7 76Z')+AL('k','M14.500 62V74',2.400)),mouth:'M58 95Q66 97 71 92'},
 // cut straight, a ribbon
 {back:A('g','M16 60C16 24 36 5 64 5S112 24 112 60V127H84L80 112H48L44 127H16Z'),
  front:A('h','M25 63C24 32 39 13 64 13S104 32 103 63L96 64L93 56L90 65L71 66L68 57L65 66L45 65L41 56L38 65Z')+both2(A('g','M26 48C23 62 23 80 24 97L37 95C38 80 38 70 37 58Z')),shine:'M33 40C40 28 50 23 64 23S88 28 95 40V46C86 36 76 32 64 32S42 36 33 46Z',
  on:A('a','M64 8C50 -10 28 -12 24 -3C21 6 26 18 34 22C46 22 56 16 64 8ZM64 8C78 -10 100 -12 104 -3C107 6 102 18 94 22C82 22 72 16 64 8Z')+AL('k','M56 6C46 2 38 2 32 5M72 6C82 2 90 2 96 5',2)+A('a','M57 0H71V17H57Z'),mouth:'M59 95H69'},
 // parted, braids, glasses
 {back:A('h','M18 62C16 26 36 5 64 5S112 26 110 62C110 76 106 88 100 96H28C22 88 18 76 18 62Z')+both2(A('g','M25 82C36 84 38 96 29 101C38 104 38 115 29 118C32 122 30 128 25 133C18 128 13 122 17 117C8 113 9 103 17 100C9 95 13 83 25 82Z')+AL('l','M17 100Q24 104 29 101M17 117Q24 121 29 118',2)),
  front:A('h','M24 74C20 38 36 12 62 11C68 26 58 46 39 55C33 60 28 66 24 74ZM60 11C92 9 107 38 104 74C100 66 95 60 89 56C75 48 64 32 60 11Z'),shine:'M33 42C36 32 44 24 54 21L51 28L46 30L43 37L38 38ZM95 42C92 32 86 25 77 21L79 28L84 31L87 37L91 38Z',
  on:both2(A('a','M18 126H32V132H18Z'))+AL('a','M47 57.500A16 16 0 1 1 46.900 57.500M81 57.500A16 16 0 1 1 80.900 57.500M61 70Q64 67 67 70',3.6),mouth:'M58 96Q64 99 70 96'},
 // tail on one side
 {tan:1,back:A('g','M84 20C100 -6 130 2 131 36C132 58 121 74 126 96C110 91 101 74 104 54C105 40 98 30 84 28Z')+A('h','M19 64C16 27 36 5 64 5S112 27 109 64C109 76 106 86 101 94H27C22 86 19 76 19 64Z'),
  front:A('h','M24 72C20 36 38 12 65 12S107 36 104 70C100 64 96 58 95 50C90 60 82 66 71 69C76 62 77 55 74 47C68 58 58 65 45 68C49 61 50 56 48 50C42 57 36 61 31 63C28 65 26 68 24 72Z')+both2(A('g','M27 50C22 64 22 80 26 94C33 86 37 74 36 62Z')),shine:'M36 38C43 27 53 22 64 22C76 22 86 27 92 37L86 35L80 39L73 32L66 37L58 32L51 39L45 35Z',
  on:A('a','M88 9L104 25L95 35L79 18Z')+A('a','M31 43L49 35L51 41L33 49Z'),mouth:'M57 93Q64 99 72 92',fang:1},
 // curls, a spark in them
 {tan:2,back:A('h','M64 2C74 -3 87 0 92 8C104 7 113 18 111 30C121 36 123 49 116 57C123 66 121 79 112 84C112 95 102 101 92 97H36C26 101 16 95 16 84C7 79 5 66 12 57C5 49 7 36 17 30C15 18 24 7 36 8C41 0 54 -3 64 2Z'),
  front:A('h','M25 68C18 58 19 45 28 39C25 27 35 16 46 18C52 9 71 7 78 16C91 13 103 25 100 39C109 45 110 58 103 68C97 67 94 62 93 56C88 63 80 63 76 56C70 64 60 64 55 57C50 64 42 64 37 57C35 63 31 67 25 68Z')+both2(A('h','M27 54C17 60 19 71 25 75C18 82 23 95 32 94C39 92 39 83 36 79C41 71 39 61 36 55Z')),shine:'M34 40C36 31 43 26 50 27C56 20 70 19 76 26C70 25 62 26 57 32C49 31 40 34 34 40Z',
  on:A('a','M94 10L98.500 25.500L114 30L98.500 34.500L94 50L89.500 34.500L74 30L89.500 25.500Z'),mouth:'M57 93.500Q64 99 71 93.500'},
 // a tail up high, a band
 {back:A('g','M56 12C46 -6 62 -15 84 -11C110 -6 123 12 121 40C120 56 125 66 131 76C113 76 102 63 102 46C102 32 92 20 74 16Z')+A('h','M20 62C17 27 38 6 64 6S111 27 108 62C108 74 104 86 98 94H30C24 86 20 74 20 62Z'),
  front:A('h',BANGS)+both2(A('h','M27 50C22 62 22 76 26 88C33 82 37 72 36 62Z')),shine:'M40 28C46 22 54 19 64 19S82 22 88 28C80 25 72 24 64 24S48 25 40 28Z',
  on:A('a','M25 42C36 25 92 25 103 42L104 53C92 36 36 36 24 53Z')+A('a','M22 44L8 52L12 62L25 53Z'),mouth:'M57 93Q65 98 72 92'},
 // two buns, a mask
 {back:both2(A('h','M25 -4A16 16 0 1 1 24.900 -4Z')+AL('l','M17 12C18 4 30 2 32 10C33 16 25 18 24 13',2))+A('h','M20 62C17 27 38 6 64 6S111 27 108 62C109 76 109 88 107 100L90 102H38L21 100C19 88 19 76 20 62Z'),
  front:A('h','M24 66C21 34 38 13 64 13S107 34 104 66L97 67L95 58L91 67L76 68L74 58L70 68H54L51 58L48 68L35 67L33 58L30 67Z')+both2(A('h','M26 48C23 62 23 76 24 92L36 90C37 78 37 68 36 58Z')),shine:'M35 40C42 28 52 23 64 23S86 28 93 40V46C84 36 76 32 64 32S44 36 35 46Z',
  on:both2(AL('a','M29 28L42 17',5)),mouth:'',mask:A('a','M34 84C44 82 54 79 64 79S84 82 94 84C92 94 80 103 64 108C48 103 36 94 34 84Z')+AL('k','M52 92H76M55 98H73',2)},
 // two tails
 {back:both2(A('g','M34 16C14 -4 -10 10 -9 42C-8 70 0 92 -7 120C12 112 20 92 18 66C17 50 24 42 36 38Z'))+A('h','M20 62C17 27 38 6 64 6S111 27 108 62C108 74 104 86 98 92H30C24 86 20 74 20 62Z'),
  front:A('h','M25 70C21 36 39 12 60 12C58 6 62 -1 70 -4C68 2 70 8 74 13C94 17 106 38 103 70C98 63 95 57 94 50C90 60 84 66 74 70C78 62 78 54 75 47C71 55 66 61 58 65C60 58 59 52 57 47C52 58 44 65 34 68C37 62 37 56 36 51C32 58 28 64 25 70Z')+both2(A('g','M27 50C21 66 22 84 27 98C34 88 38 76 36 62Z')),shine:'M36 38C43 27 53 22 64 22C76 22 86 27 92 37L86 35L80 39L73 32L66 37L58 32L51 39L45 35Z',
  on:both2(A('a','M34 12L12 14L16 26L10 36L34 34L30 23Z')),mouth:'M58 96Q64 92 70 96',fang:0},
 // a hood
 {back:A('h','M7 136C5 114 13 104 13 70C13 26 36 0 64 0S115 26 115 70C115 104 123 114 121 136Z'),
  front:A('p','M27 66C26 38 42 24 64 24S102 38 101 66C97 62 95 58 94 52C90 62 82 68 70 71C74 63 74 56 71 50C64 60 54 66 42 68C46 62 46 57 45 52C39 58 33 63 27 66Z')+both2(A('p','M28 54C24 68 25 84 32 100C38 92 40 78 37 64Z')),shine:'M40 44C46 36 54 32 64 32S82 36 88 44L82 42L76 46L68 40L60 45L52 40L46 45Z',
  on:AL('a','M44 112V130M84 112V130',4.500)+A('a','M82 4L100 14L97 21L79 11Z'),mouth:'M59 95Q66 97 70 93',hood:1},
 // swept to one side, goggles
 {tan:1,back:A('h','M22 62C17 40 22 12 52 6C62 -2 78 -4 90 2L88 8L108 6L102 16L120 22L109 30C113 42 112 66 106 74C104 80 100 84 96 86H32C26 82 22 72 22 62Z'),
  front:A('h','M24 68C18 40 34 10 66 11C96 10 110 36 104 70C100 64 98 58 97 51C88 62 70 68 50 66C56 62 58 57 58 51C48 60 36 64 24 68Z')+both2(A('h','M27 52C23 62 23 72 27 82C33 76 37 70 36 60Z')),shine:'M0 0',
  on:A('a','M22 38C40 25 88 25 106 38V48C88 35 40 35 22 48Z')+both2('<ellipse class="a-a" cx="47" cy="34" rx="16" ry="12"/><ellipse class="a-k" cx="47" cy="34" rx="11" ry="7.500"/>'+A('w','M40 33L46 28.500H50L42 37Z')),mouth:'M58 95Q66 97 71 92'},
];
const eyeA=(k,x,m)=>`<g transform="translate(${x} 74)"><g class="a-ball"><path class="a-w" d="M-10 -4C-9 -11 -3 -13 1 -13C7 -13 10.500 -9 10.500 -3C10.500 5 6 11.500 0 11.500C-6 11.500 -10 4 -10 -4Z" ${m?'transform="scale(-1 1)"':''}/><g class="a-iris"><ellipse fill="url(#${k}i)" cx="${m?-.5:.5}" cy="-.5" rx="8" ry="11.800"/><ellipse class="a-k" cx="${m?-.5:.5}" cy="-1" rx="3.200" ry="5"/><ellipse class="a-w" cx="-2.800" cy="-5.500" rx="3.100" ry="4"/><circle class="a-w" cx="3.600" cy="5" r="1.900"/></g></g><g ${m?'transform="scale(-1 1)"':''}><path class="a-k a-lash" d="M-14 -3C-12 -12 -5 -17 2 -17C8 -17 12 -13 12.500 -7C9.500 -11.500 6 -12.800 1 -12.800C-5 -12.800 -9 -9.500 -10.500 -3L-15 0L-13.500 -4L-18 -5Z"/><path class="a-lk a-low" stroke-width="1.500" d="M-8 8C-5 11.500 -2 12.500 2 12"/><path class="a-lk a-shut" stroke-width="3.600" d="M-13 3C-8 9 4 9.500 11 3M-13 3L-17 2"/></g></g>`;
const HEAD='M30 50C29 70 32 82 41 92C49 100 58 106 64 107C70 106 79 100 87 92C96 82 99 70 98 50C97 28 31 28 30 50Z';
const animeLook=(b,k,i,skin)=>{const g=GIRLS[i%GIRLS.length],body=A('j','M20 134C20 119 38 114 52 111L64 121L76 111C90 114 108 119 108 134Z');
  return`<defs>${haze(k,4)}<linearGradient id="${k}h" gradientUnits="userSpaceOnUse" x1="0" y1="20" x2="0" y2="128"><stop class="a0" offset=".45"/><stop class="a1" offset="1"/></linearGradient><linearGradient id="${k}i" x1="0" y1="0" x2="0" y2="1"><stop class="i0" offset=".12"/><stop class="i1" offset=".55"/><stop class="i2" offset="1"/></linearGradient><clipPath id="${k}f"><path d="${HEAD}"/></clipPath></defs><g transform="scale(.5)" class="${['','a-tan','a-deep'][skin??g.tan??0]}" style="--hang:url(#${k}h)"><g class="a-glow" filter="url(#${k}g)">${g.back}${body}</g><g class="a-all"><g class="a-out">${g.back}${g.hood?'':body}${g.on}</g>${g.back}${g.hood?'':`<g class="a-under">${g.back}</g>`}${g.hood?'':body}${g.hood?A('k','M23 70C23 34 40 14 64 14S105 34 105 70C105 94 92 108 64 118C36 108 23 94 23 70Z'):AL('a','M40 116L64 130L88 116',3)}${A('n','M54 96H74V112L64 121L54 112Z')}${A('s',HEAD)}<g clip-path="url(#${k}f)"><g transform="translate(0 6)" class="a-cast">${g.front}</g></g><ellipse class="a-blush" cx="37" cy="88" rx="6.500" ry="3.400"/><ellipse class="a-blush" cx="91" cy="88" rx="6.500" ry="3.400"/>${AL('n','M64 84L62.500 87',2)}<g class="a-m1">${(g.mask?'':AL('k',g.mouth,2.2))}${g.fang?A('w','M66 95.500L69.500 94.500L68.500 98.500Z'):''}</g><g class="a-m2">${g.mask?'':A('mo','M55 91.500Q64 94 73 91.500C73 100 69.500 103.500 64 103.500S55 100 55 91.500Z')+A('to','M58.500 100C61 97 67 97 69.500 100C68 102.500 66 103.500 64 103.500S60 102.500 58.500 100Z')}</g>${g.mask||''}${eyeA(k,47)}${eyeA(k,81,1)}${g.front}<path class="a-shine" d="${g.shine}"/>${AL('l','M39 58Q46 53 54 55M89 58Q82 53 74 55',2)}${g.on}</g></g>`};
// the same girl close up, in a panel of a manga that leans like the logo
const PANEL='M14.500 1H63L49.500 63H1Z';
const closeLook=(b,k,i,skin)=>{return`<defs><clipPath id="${k}p"><path d="${PANEL}"/></clipPath></defs><path class="a-pglow" filter="url(#${k}g)" d="${PANEL}"/><path class="a-pout" d="${PANEL}"/><path class="a-pbg" d="${PANEL}"/><g clip-path="url(#${k}p)"><g transform="translate(32 34) scale(1.420) translate(-32 -35.500)">${animeLook(b,k,i,skin)}</g></g><path class="a-pfr" d="${PANEL}"/>`};
LOOKS.splice(0,LOOKS.length,['girl','Portraits',animeLook],['close','Close-ups',closeLook]);
LOOK_NOW='girl';
