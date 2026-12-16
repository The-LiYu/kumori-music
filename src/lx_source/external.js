(() => {
    "use strict";
    const freeze = Object.freeze;
    const define = Object.defineProperty;
    const parse = JSON.parse;
    const stringify = JSON.stringify;
    const string = String;
    const error = Error;
    const isArray = Array.isArray;
    const names = freeze({ inited: "inited", request: "request", updateAlert: "updateAlert" });
    let listener;
    let qualities;
    let requests = [];
    let replay = [];
    let next = 0;
    const timers = new Map();
    let timer = 0;

    define(globalThis, "window", { value: globalThis });
    define(globalThis, "console", { value: freeze({
        log() {}, info() {}, warn() {}, error() {}, debug() {},
    }) });
    define(globalThis, "setTimeout", { value: (callback, _delay, ...args) => {
        if (typeof callback !== "function" || timers.size >= 32) throw new error("Timer limit");
        timers.set(++timer, () => callback(...args));
        return timer;
    } });
    define(globalThis, "clearTimeout", { value: id => timers.delete(id) });

    return freeze({
        install(serialized, responses, rawScript) {
            replay = parse(responses);
            const currentScriptInfo = freeze({ ...parse(serialized), rawScript });
            define(globalThis, "lx", { value: freeze({
                EVENT_NAMES: names,
                env: "desktop",
                version: "2.0.0",
                currentScriptInfo,
                on(event, callback) {
                    if (event !== names.request || listener || typeof callback !== "function")
                        throw new error("Invalid request handler");
                    listener = callback;
                },
                send(event, options) {
                    if (event === names.updateAlert) return;
                    if (event !== names.inited || qualities) throw new error("Invalid init");
                    const source = options?.sources?.wy;
                    const optionsList = source?.qualitys;
                    qualities = source?.type === "music" && isArray(source.actions)
                        && source.actions.includes("musicUrl") && isArray(optionsList)
                        ? ["128k", "320k", "flac", "flac24bit"].filter(q => optionsList.includes(q))
                        : [];
                },
                request(url, options, callback) {
                    if (callback === undefined && typeof options === "function") {
                        callback = options;
                        options = {};
                    }
                    options ??= {};
                    if (typeof callback !== "function" || typeof url !== "string" || url.length > 2048
                        || next + requests.length >= 4 || typeof options !== "object"
                        || options.formData != null || options.form != null)
                        throw new error("Unsupported HTTP request");
                    const method = string(options.method ?? "GET").toUpperCase();
                    const body = options.body == null ? null : typeof options.body === "string"
                        ? options.body : stringify(options.body);
                    const headers = {};
                    for (const [key, value] of Object.entries(options.headers ?? {})) {
                        const name = key.toLowerCase();
                        if (["accept", "content-type", "user-agent"].includes(name)) {
                            headers[name] = string(value);
                        }
                    }
                    const request = stringify({ url, method, body, headers });
                    const item = { request, callback, cancelled: false };
                    requests.push(item);
                    return () => { item.cancelled = true; };
                },
            }) });
        },
        registration() {
            return listener && qualities ? stringify(qualities) : "";
        },
        invoke(serialized, quality) {
            if (!qualities?.includes(quality)) throw new error("Unsupported quality");
            return listener({ source: "wy", action: "musicUrl",
                info: { type: quality, musicInfo: parse(serialized) } });
        },
        advance() {
            while (requests.length) {
                const item = requests.shift();
                if (item.cancelled) continue;
                const response = replay[next++];
                if (!response) return item.request;
                if (response.request !== item.request) throw new error("Script changed its request");
                const { status, text, content_type, error: failure } = response;
                if (failure) {
                    item.callback(new error(failure), null, null);
                    return "step";
                }
                let body = text;
                try { body = parse(text); } catch {}
                item.callback(null, { statusCode: status, headers: { "content-type": content_type }, body }, body);
                return "step";
            }
            for (const [id, callback] of timers) {
                timers.delete(id);
                callback();
                return "step";
            }
            return "";
        },
    });
})()
