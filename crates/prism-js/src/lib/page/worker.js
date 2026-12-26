
/* ---------- the scope of a worker ---------- */
const WorkerGlobalScope = share("WorkerGlobalScope", class WorkerGlobalScope extends EventTarget { constructor() { super(); cannot(); } }), Scope = share("DedicatedWorkerGlobalScope", class DedicatedWorkerGlobalScope extends WorkerGlobalScope { constructor() { super(); cannot(); } });
tag(Scope.prototype, "DedicatedWorkerGlobalScope");
for (const k of ["addEventListener", "removeEventListener", "dispatchEvent", "document", "window", "alert", "confirm", "prompt", "getComputedStyle", "matchMedia", "history", "localStorage", "sessionStorage", "Element", "Node"]) delete window[k];
setPrototypeOf(window, Scope.prototype); defineProperty(window, "self", { value: window, configurable: true }); on(window, "message messageerror error unhandledrejection rejectionhandled languagechange online offline");
const document = { get baseURI() { return host("base"); } };
const Place = share("WorkerLocation", class WorkerLocation { constructor(k) { if (k !== OWN) cannot(); } toString() { return this.href; } }), location = new Place(OWN); PARTS.forEach((k, i) => { if (k !== "username" && k !== "password") getter(Place.prototype, k, () => (k === "origin" ? parse(document.baseURI, "")?.[10] : parse(host("address"), "")?.[i]) ?? ""); }); defineProperty(window, "location", { value: location });
const Navigator = share("WorkerNavigator", class WorkerNavigator { constructor(k) { if (k !== OWN) cannot(); } }), navigator = new Navigator(OWN); { const facts = { userAgent: agent, appVersion: agent.replace(/^Mozilla\//, ""), appName: "Netscape", appCodeName: "Mozilla", product: "Gecko", platform: /Win/.test(agent) ? "Win32" : "Linux x86_64", hardwareConcurrency: 4, deviceMemory: 8, language: "en-US", languages: Object.freeze(["en-US", "en"]), onLine: true }; for (const k in facts) getter(Navigator.prototype, k, () => facts[k]); } defineProperty(window, "navigator", { value: navigator });
const link = linkTo("b", (port, bytes) => N.work("reply", port, bytes), (data, l) => fire(window, "message", MessageEvent, { data, ports: l }));
const sayError = (e) => { const message = isObj(e) && e.message !== undefined ? `Uncaught ${e.name || "Error"}: ${e.message}` : `Uncaught ${text(e)}`; if (fire(window, "error", ErrorEvent, { cancelable: true, message, error: e, filename: location.href })) N.work("error", "", N.pack([message, location.href, 0])); };
method({
  postMessage(d, t) { link.post("0", d, t); }, close() { N.work("close", ""); }, reportError(e) { sayError(e); }, requestIdleCallback(f) { return setTimeout(() => { const t = now(); f({ didTimeout: false, timeRemaining: () => Math.max(0, 50 - (now() - t)) }); }, 1); },
  importScripts(...l) { for (const u of l) { const url = whole(u, null) ?? no("SyntaxError", `The URL '${u}' is invalid.`), here = local(url); let code = here && fromUtf8(here.data); if (here === undefined) { const [a, b] = N.sendNow(describeAsk(0, { url, how: "script" }), new ArrayBuffer(0)), r = a ? JSON.parse(a) : null; code = r && r.status < 400 ? r.text ?? fromUtf8(new Uint8Array(b)) : null; } if (code === null) no("NetworkError", `The script at '${url}' failed to load.`); N.run(code); } },
});
getter(window, "name", () => host("workername")); getter(window, "fonts", () => fonts); getter(window, "isSecureContext", () => true); getter(window, "origin", () => location.origin);
hears.parent = (_, port, bytes) => link.got(port, bytes);
N.on("error", sayError); N.on("unhandled", (reason) => { if (fire(window, "unhandledrejection", PromiseRejectionEvent, { cancelable: true, reason, promise: Promise.resolve() })) sayError(reason); });
/* Runs the worker's own script. */
N.on("start", (code, module) => { if (!module) return N.run(code); const url = location.href; coming++; (async () => { const rec = moduleOf(url, code); modules.set(url, { ready: Promise.resolve(rec), rec }); await graph(rec); return evaluate(rec); })().catch(sayError).finally(() => coming--); });
