try { throw new Error("boom"); } catch (e) { console.log(e.message, e.name, e instanceof Error, String(e)); }
try { undefinedThing; } catch (e) { console.log(e.name, e.message); }
try { null.prop; } catch (e) { console.log(e.name, e.message); }
try { undefined.prop = 1; } catch (e) { console.log(e.name); }
try { (1)(); } catch (e) { console.log(e.name, e.message); }
try { const c = 1; c = 2; } catch (e) { console.log(e.name, e.message); }
try { tdz; let tdz = 1; } catch (e) { console.log(e.name); }
try { throw 42; } catch (v) { console.log("caught", v); }
try { throw { code: 7 }; } catch (o) { console.log("object", o.code); } finally { console.log("finally runs"); }
function f() { try { return "try"; } finally { console.log("cleanup"); } }
console.log(f());
function g() { try { throw 1; } catch (e) { return "catch " + e; } finally { console.log("g finally"); } }
console.log(g());
function h() { for (let i = 0; i < 3; i++) { try { if (i === 1) continue; if (i === 2) break; console.log("body", i); } finally { console.log("fin", i); } } return "done"; }
console.log(h());
function override() { try { return 1; } finally { return 2; } } console.log(override());
function nested() { try { try { throw new TypeError("inner"); } finally { console.log("inner finally"); } } catch (e) { return e.name + ": " + e.message; } }
console.log(nested());
const errs = [new RangeError("r"), new SyntaxError("s"), new ReferenceError("f"), new TypeError("t")];
for (let e = 0; e < 4; e++) console.log(errs[e].name, errs[e] instanceof Error);
function thrower() { throw new Error("deep"); } function mid() { thrower(); }
try { mid(); } catch (e) { console.log(e.stack.split ? "" : "", typeof e.stack); }
let count = 0; while (true) { try { count++; if (count > 2) break; } finally { } } console.log(count);
try { try { throw "a"; } catch (e) { throw e + "b"; } } catch (e) { console.log(e); }
console.log(new Error("x").toString(), new Error().message === "", Error("call").message);
