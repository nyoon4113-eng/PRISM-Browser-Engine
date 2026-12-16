// Numbers, strings, booleans, null and undefined.
console.log(1, 1.5, -0, 0x1f, 1e3, .5, 5., 1e21, 1e-7, 123456789012, NaN, Infinity, -Infinity);
console.log("a\tb", 'q"q', "A\x42", "line\nbreak".length, "", '');
console.log(true, false, null, undefined, typeof null, typeof undefined, typeof 1, typeof "", typeof true, typeof {}, typeof [], typeof function () {}, typeof (() => 1));
console.log(`plain`, `a${1}b${"c"}d`, `${1 + 2}${[1, 2]}`, `multi
line`, `\${not}`);
console.log(0.1 * 3, 100 / 3, 2 ** 53, 2 ** 53 + 1, -1e-7, 1 / 0, -1 / 0, 0 / 0, 5e-324, 1.7976931348623157e308);
console.log([NaN, -0, 0, "s", null, undefined, true], { n: -0, u: undefined, s: "q" });
console.log([[1, [2, [3, [4]]]]], { a: { b: { c: { d: 1 } } } }, [], {}, [undefined, null]);
