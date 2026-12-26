var __p='';function print(){__p+='!'}
function t(obj){let outer='o';var __p='';with(obj||{}){__p+='<b>'+name+'</b>'+(typeof zed)+(typeof name)+up('x')+outer; items.forEach(function(i){__p+=i+name; name=name+i}); var fresh=3; let q=name; q='z'; with({name:'in'}){__p+=name+outer;name='changed'} count++; delete gone;} return __p+obj.name+obj.count+fresh+('gone' in obj)}
console.log(t({name:'Al',up(x){return x.toUpperCase()+(this.count)},items:[1,2],count:5,gone:1}));
var f=new Function('obj','with(obj){return a+b}');console.log(f({a:1,b:2}));
try{f({a:1})}catch(e){console.log(e.name+': '+e.message)}
var ℘=3, a\u0301=4; console.log(℘);
try{new Function('"use strict"; with(a){}')}catch(e){console.log(e.name)}
console.log(String(function foo(a, b) { return a /* hi */ }), String(( a,b )=>a*b), String(class B { m(){} }), String(async x => { await x }), String(new Function("a","return a")));
console.log(Object.prototype.toString.call((function(){return arguments})(1)), Array.isArray((function(){return arguments})()), Object.getOwnPropertyNames("ab").join());
{ const a=[1,2]; Object.defineProperty(a,"length",{writable:false}); try{a.push(3)}catch(e){console.log(e.name)} console.log(a.length) }
(function () {
  const a = arguments;
  console.log(a instanceof Array, a.slice, [...a].join(), [0].concat(a).length, Array.prototype.slice.call(a, 1).join(), Object.keys(a).join(), JSON.stringify(a), a.length);
  for (const x of a) console.log(x);
  console.log(Math.max.apply(null, a), Array.from(a).length, Object.getPrototypeOf(a) instanceof Object || Object.getPrototypeOf(a) === Object.prototype);
})(4, 5, 6);
