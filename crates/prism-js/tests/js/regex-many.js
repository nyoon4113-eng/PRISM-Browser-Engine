// Patterns made up of small parts by chance, on short texts. Each line is
// what a hundred of them found.
let seed = 0x2545f491;
const roll = (n) => { seed ^= seed << 13; seed ^= seed >>> 17; seed ^= seed << 5; return (seed >>> 0) % n; };
const small = ["a", "b", "ab", ".", "[ab]", "[^a]", "\\w", "\\b", "^", "$", "c", "\\1", "\\s", "[a-c]", "\\W", "A"];
const how = ["*", "+", "?", "*?", "+?", "??", "{2}", "{1,2}", "{0,2}?", "{2,}"];
const part = (deep) => {
  const k = roll(deep ? 11 : 4);
  if (k < 4) return small[roll(small.length)];
  const one = () => part(deep - 1);
  if (k === 4) return `(${one()})`;
  if (k === 5) return `(?:${one()}|${one()})`;
  if (k === 6) return `(?:${one()})${how[roll(how.length)]}`;
  if (k === 7) return `(?=${one()})`;
  if (k === 8) return `(?!${one()})`;
  return one() + one();
};
for (let line = 0; line < 200; line++) {
  let sum = 0, hits = 0;
  for (let k = 0; k < 100; k++) {
    const source = part(4), flags = ["g", "gi", "gm", "gs", "y"][roll(5)];
    let text = "";
    for (let n = roll(10); n > 0; n--) text += "abcAB \n"[roll(7)];
    const r = new RegExp(source, flags);
    for (let from = 0; from <= text.length; from++) {
      r.lastIndex = from;
      const m = r.exec(text);
      const said = m ? `${m.index}:${m.map((g) => (g === undefined ? "-" : g)).join("|")}:${r.lastIndex}` : "no";
      if (m) hits++;
      for (let i = 0; i < said.length; i++) sum = (sum * 31 + said.charCodeAt(i)) >>> 0;
      if (globalThis.SAY) console.log(`/${source}/${flags}`, JSON.stringify(text), from, said);
    }
  }
  console.log(line, hits, sum);
}
