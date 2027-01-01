// How the two apps stand in the last run, in words, for the pages (build.mjs) and the README (benchmarks.mjs): they follow the numbers.
const NUMBERS = ["none", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];
/** Without what is of the test and not of the apps, as how evenly its wheel turned. */
export const ofTheApps = ({ said }) => said !== "not of the apps";
export function standing(setups) {
  const rows = Object.values(setups).flatMap(({ groups }) => groups.flatMap((group) => group.rows)).filter(ofTheApps);
  const [theirs, nobodys] = ["T3 Code", undefined].map((name) => rows.filter(({ better }) => better === name).length);
  const number = (n) => NUMBERS[n] ?? String(n);
  const open = nobodys ? `and ${number(nobodys)} ${nobodys === 1 ? "has" : "have"} no clear winner` : "and talia in all the others";
  return `T3 Code is ${theirs ? "still " : ""}clearly better in ${number(theirs)} of the ${rows.length} numbers we compare on Mac and Linux, ${open}.`;
}
