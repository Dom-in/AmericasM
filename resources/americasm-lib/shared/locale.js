"use strict";

// AmericasM V2 Resource Translation Toolkit — JavaScript Runtime API (F17).
// Full parity with resources/americasm-lib/shared/locale.lua:
// - Resource-specific namespace isolation & ns:key cross-namespace lookup
// - BCP-47 tag normalization & deterministic fallback chains (pt-BR -> pt -> fallback -> en)
// - Per-player language preferences
// - UTF-8 / Unicode safe formatting ({name}, %{name}, {0}, %s, %1$s)
// - Strict CSP compliant (zero dynamic code execution, zero DOM HTML sinks)
// For resource authors only — core AmericasM product UI remains strictly English.

(function (root) {
  const DEFAULT_LOCALE = "en";
  const STATE_BAG_KEY = "americasm:locale";
  const MAX_JSON_DEPTH = 16;
  const namespaces = Object.create(null);
  const playerLanguages = Object.create(null);

  function currentResourceName() {
    if (typeof root.GetCurrentResourceName === "function") {
      try {
        const name = root.GetCurrentResourceName();
        if (typeof name === "string" && name.length > 0) {
          return name;
        }
      } catch (_err) {
        // Fallback below.
      }
    }
    return "default";
  }

  function normalizeTag(raw) {
    if (typeof raw !== "string") {
      return null;
    }
    const trimmed = raw.trim();
    if (!trimmed || trimmed.length > 35) {
      return null;
    }
    if (trimmed.includes("..") || trimmed.includes("/") || trimmed.includes("\\")) {
      return null;
    }
    const parts = trimmed.replace(/_/g, "-").split("-");
    if (parts.length === 0 || parts.length > 4) {
      return null;
    }
    const lang = parts[0];
    if (!/^[A-Za-z]{2,3}$/.test(lang)) {
      return null;
    }
    const out = [lang.toLowerCase()];
    for (let i = 1; i < parts.length; i++) {
      const p = parts[i];
      if (!/^[A-Za-z0-9]{1,8}$/.test(p)) {
        return null;
      }
      if (/^[A-Za-z]{4}$/.test(p)) {
        out.push(p[0].toUpperCase() + p.slice(1).toLowerCase());
      } else if (/^[A-Za-z]{2}$/.test(p) || /^[0-9]{3}$/.test(p)) {
        out.push(p.toUpperCase());
      } else {
        out.push(p.toLowerCase());
      }
    }
    return out.join("-");
  }

  function fallbackChain(preferred, explicitFallbacks, defaultLocale) {
    const chain = [];
    const seen = Object.create(null);

    function pushWithParents(tag) {
      const norm = normalizeTag(tag);
      if (!norm) {
        return;
      }
      const parts = norm.split("-");
      for (let len = parts.length; len >= 1; len--) {
        const candidate = parts.slice(0, len).join("-");
        if (!seen[candidate]) {
          seen[candidate] = true;
          chain.push(candidate);
        }
      }
    }

    pushWithParents(preferred);
    if (Array.isArray(explicitFallbacks)) {
      for (let i = 0; i < explicitFallbacks.length; i++) {
        pushWithParents(explicitFallbacks[i]);
      }
    }
    pushWithParents(defaultLocale || DEFAULT_LOCALE);
    if (chain.length === 0) {
      chain.push(DEFAULT_LOCALE);
    }
    return chain;
  }

  function ensureNamespace(nsName) {
    const name = typeof nsName === "string" && nsName.length > 0 ? nsName : currentResourceName();
    if (!namespaces[name]) {
      namespaces[name] = {
        name: name,
        defaultLocale: DEFAULT_LOCALE,
        fallbacks: [],
        catalogs: Object.create(null),
        onMissing: null,
      };
    }
    return namespaces[name];
  }

  function flattenPhrases(obj, prefix, out, seen) {
    const keys = Object.keys(obj);
    for (let i = 0; i < keys.length; i++) {
      const k = keys[i];
      const v = obj[k];
      const fullKey = prefix ? prefix + "." + k : k;
      if (v && typeof v === "object" && !Array.isArray(v)) {
        if (!flattenPhrases(v, fullKey, out, seen)) {
          return false;
        }
      } else if (typeof v === "string") {
        if (seen) {
          if (seen[fullKey]) {
            return false;
          }
          seen[fullKey] = true;
        }
        out[fullKey] = v;
      } else {
        return false;
      }
    }
    return true;
  }

  function decodeJsonObjectStrict(src) {
    if (typeof src !== "string") {
      return null;
    }
    let pos = src.charCodeAt(0) === 0xfeff ? 1 : 0;
    const len = src.length;

    function skipWs() {
      while (pos < len) {
        const c = src.charCodeAt(pos);
        if (c === 32 || c === 9 || c === 10 || c === 13) {
          pos += 1;
        } else {
          break;
        }
      }
    }

    function parseString() {
      if (src.charCodeAt(pos) !== 34) {
        return null;
      }
      pos += 1;
      let out = "";
      while (pos < len) {
        const ch = src[pos];
        const code = src.charCodeAt(pos);
        if (ch === '"') {
          pos += 1;
          return out;
        }
        if (ch === "\\") {
          pos += 1;
          if (pos >= len) {
            return null;
          }
          const esc = src[pos];
          pos += 1;
          if (esc === '"' || esc === "\\" || esc === "/") {
            out += esc;
          } else if (esc === "n") {
            out += "\n";
          } else if (esc === "r") {
            out += "\r";
          } else if (esc === "t") {
            out += "\t";
          } else if (esc === "b") {
            out += "\b";
          } else if (esc === "f") {
            out += "\f";
          } else if (esc === "u") {
            const hex = src.slice(pos, pos + 4);
            if (!/^[0-9A-Fa-f]{4}$/.test(hex)) {
              return null;
            }
            const u = parseInt(hex, 16);
            pos += 4;
            if (u >= 0xd800 && u <= 0xdbff) {
              if (src.slice(pos, pos + 2) !== "\\u") {
                return null;
              }
              const lowHex = src.slice(pos + 2, pos + 6);
              if (!/^[0-9A-Fa-f]{4}$/.test(lowHex)) {
                return null;
              }
              const low = parseInt(lowHex, 16);
              if (low < 0xdc00 || low > 0xdfff) {
                return null;
              }
              pos += 6;
              out += String.fromCodePoint(0x10000 + ((u - 0xd800) << 10) + (low - 0xdc00));
            } else if (u >= 0xdc00 && u <= 0xdfff) {
              return null;
            } else {
              out += String.fromCharCode(u);
            }
          } else {
            return null;
          }
        } else if (code < 0x20) {
          return null;
        } else {
          out += ch;
          pos += 1;
        }
      }
      return null;
    }

    function parseObject(depth) {
      if (depth > MAX_JSON_DEPTH) {
        return null;
      }
      skipWs();
      if (src.charCodeAt(pos) !== 123) {
        return null;
      }
      pos += 1;
      const obj = Object.create(null);
      skipWs();
      if (src.charCodeAt(pos) === 125) {
        pos += 1;
        return obj;
      }
      while (true) {
        skipWs();
        const k = parseString();
        if (k === null || Object.prototype.hasOwnProperty.call(obj, k)) {
          return null;
        }
        skipWs();
        if (src.charCodeAt(pos) !== 58) {
          return null;
        }
        pos += 1;
        skipWs();
        const nextCode = src.charCodeAt(pos);
        if (nextCode === 34) {
          const val = parseString();
          if (val === null) {
            return null;
          }
          obj[k] = val;
        } else if (nextCode === 123) {
          const sub = parseObject(depth + 1);
          if (sub === null) {
            return null;
          }
          obj[k] = sub;
        } else {
          return null;
        }
        skipWs();
        const sep = src.charCodeAt(pos);
        if (sep === 44) {
          pos += 1;
        } else if (sep === 125) {
          pos += 1;
          return obj;
        } else {
          return null;
        }
      }
    }

    const parsed = parseObject(0);
    if (!parsed) {
      return null;
    }
    skipWs();
    if (pos < len) {
      return null;
    }
    return parsed;
  }

  function splitNamespacedKey(defaultNs, rawKey) {
    const str = String(rawKey || "");
    const idx = str.indexOf(":");
    if (idx > 0 && idx < str.length - 1) {
      const ns = str.slice(0, idx);
      if (/^[A-Za-z0-9_-]+$/.test(ns)) {
        return [ns, str.slice(idx + 1)];
      }
    }
    return [defaultNs, str];
  }

  function register(namespace, lang, phrases) {
    const norm = normalizeTag(lang);
    if (!norm || !phrases || typeof phrases !== "object" || Array.isArray(phrases)) {
      return false;
    }
    const flattened = Object.create(null);
    if (!flattenPhrases(phrases, "", flattened, Object.create(null))) {
      return false;
    }
    const ns = ensureNamespace(namespace);
    if (!ns.catalogs[norm]) {
      ns.catalogs[norm] = Object.create(null);
    }
    const keys = Object.keys(flattened);
    for (let i = 0; i < keys.length; i++) {
      ns.catalogs[norm][keys[i]] = flattened[keys[i]];
    }
    return true;
  }

  function loadJson(namespace, lang, jsonText) {
    const parsed = decodeJsonObjectStrict(jsonText);
    if (!parsed) {
      return false;
    }
    return register(namespace, lang, parsed);
  }

  function setDefault(namespace, lang) {
    const norm = normalizeTag(lang);
    if (!norm) {
      return false;
    }
    ensureNamespace(namespace).defaultLocale = norm;
    return true;
  }

  function setFallbacks(namespace, fallbacks) {
    if (!Array.isArray(fallbacks)) {
      return false;
    }
    const clean = [];
    for (let i = 0; i < fallbacks.length; i++) {
      const norm = normalizeTag(fallbacks[i]);
      if (norm) {
        clean.push(norm);
      }
    }
    ensureNamespace(namespace).fallbacks = clean;
    return true;
  }

  function setMissingHandler(namespace, fn) {
    ensureNamespace(namespace).onMissing = typeof fn === "function" ? fn : null;
  }

  function setPlayerLanguage(playerId, lang) {
    const norm = normalizeTag(lang);
    if (!norm) {
      return false;
    }
    playerLanguages[String(playerId)] = norm;
    return true;
  }

  function getPlayerLanguage(playerId, fallbackLang) {
    const cached = playerLanguages[String(playerId)];
    if (cached) {
      return cached;
    }
    return normalizeTag(fallbackLang) || DEFAULT_LOCALE;
  }

  function clearPlayerLanguage(playerId) {
    if (playerId === null || playerId === undefined) {
      return;
    }
    delete playerLanguages[String(playerId)];
    if (typeof root.Player === "function") {
      try {
        const p = root.Player(playerId);
        if (p && p.state && typeof p.state.set === "function") {
          p.state.set(STATE_BAG_KEY, null, true);
        }
      } catch (_err) {
        // Ignore outside server runtime.
      }
    }
  }

  function onPlayerDisconnect(playerId) {
    clearPlayerLanguage(playerId);
  }

  function onPlayerReuse(playerId, previousId) {
    if (previousId !== null && previousId !== undefined) {
      clearPlayerLanguage(previousId);
    }
    clearPlayerLanguage(playerId);
  }

  function format(template, args) {
    if (typeof template !== "string") {
      return String(template == null ? "" : template);
    }
    const named = Object.create(null);
    const positional = [];
    if (args && typeof args === "object") {
      const keys = Object.keys(args);
      for (let i = 0; i < keys.length; i++) {
        const k = keys[i];
        if (/^\d+$/.test(k)) {
          positional[Number(k)] = String(args[k]);
        } else {
          named[k] = String(args[k]);
        }
      }
    }

    let out = "";
    let i = 0;
    let seqIdx = 0;
    const len = template.length;

    while (i < len) {
      const ch = template[i];
      if (ch === "{") {
        if (template[i + 1] === "{") {
          out += "{";
          i += 2;
          continue;
        }
        const close = template.indexOf("}", i + 1);
        if (close !== -1) {
          const token = template.slice(i + 1, close).trim();
          if (/^\d+$/.test(token)) {
            const idx = Number(token);
            out += positional[idx] !== undefined ? positional[idx] : "{" + token + "}";
          } else if (Object.prototype.hasOwnProperty.call(named, token)) {
            out += named[token];
          } else {
            out += "{" + token + "}";
          }
          i = close + 1;
          continue;
        }
        out += "{";
        i += 1;
      } else if (ch === "}") {
        if (template[i + 1] === "}") {
          out += "}";
          i += 2;
        } else {
          out += "}";
          i += 1;
        }
      } else if (ch === "%") {
        const nxt = template[i + 1];
        if (nxt === "%") {
          out += "%";
          i += 2;
          continue;
        }
        if (nxt === "{") {
          const close = template.indexOf("}", i + 2);
          if (close !== -1) {
            const token = template.slice(i + 2, close).trim();
            out += Object.prototype.hasOwnProperty.call(named, token)
              ? named[token]
              : "%{" + token + "}";
            i = close + 1;
            continue;
          }
        }
        const rest = template.slice(i);
        const posMatch = rest.match(/^%(\d+)\$(?:[-+ #0.\d]*)[sdiufeEgGxXocq]/);
        if (posMatch) {
          const idx = Number(posMatch[1]) - 1;
          out += positional[idx] !== undefined ? positional[idx] : posMatch[0];
          i += posMatch[0].length;
          continue;
        }
        const seqMatch = rest.match(/^%(?:[-+ #0.\d]*)[sdiufeEgGxXocq]/);
        if (seqMatch) {
          const val = positional[seqIdx];
          seqIdx += 1;
          out += val !== undefined ? val : seqMatch[0];
          i += seqMatch[0].length;
          continue;
        }
        out += "%";
        i += 1;
      } else {
        out += ch;
        i += 1;
      }
    }
    return out;
  }

  function lookupPhrase(nsName, rawKey, preferredLang) {
    const pair = splitNamespacedKey(nsName, rawKey);
    const targetNs = pair[0];
    const localKey = pair[1];
    const ns = namespaces[targetNs];
    if (!ns) {
      return null;
    }
    const chain = fallbackChain(preferredLang || ns.defaultLocale, ns.fallbacks, ns.defaultLocale);
    for (let i = 0; i < chain.length; i++) {
      const cat = ns.catalogs[chain[i]];
      if (cat && typeof cat[localKey] === "string" && cat[localKey].length > 0) {
        return cat[localKey];
      }
    }
    if (typeof ns.onMissing === "function") {
      try {
        ns.onMissing(targetNs, localKey, preferredLang || ns.defaultLocale);
      } catch (_err) {
        // Never allow missing callback to break translation return.
      }
    }
    return null;
  }

  function t(key, args, opts) {
    const nsName = (opts && opts.namespace) || currentResourceName();
    const lang = (opts && opts.lang) || null;
    const phrase = lookupPhrase(nsName, key, lang);
    return phrase === null ? String(key) : format(phrase, args);
  }

  function tFor(playerId, key, args, opts) {
    const nsName = (opts && opts.namespace) || currentResourceName();
    const lang = getPlayerLanguage(playerId, opts && opts.fallback);
    const phrase = lookupPhrase(nsName, key, lang);
    return phrase === null ? String(key) : format(phrase, args);
  }

  function tNs(namespace, key, args, opts) {
    return t(key, args, { namespace: namespace, lang: opts && opts.lang });
  }

  function has(key, lang, namespace) {
    return lookupPhrase(namespace || currentResourceName(), key, lang) !== null;
  }

  function listLocales(namespace) {
    const ns = namespaces[namespace || currentResourceName()];
    return ns ? Object.keys(ns.catalogs).sort() : [];
  }

  function missingKeys(namespace, targetLang, baseLang) {
    const ns = namespaces[namespace || currentResourceName()];
    if (!ns) {
      return [];
    }
    const normBase = normalizeTag(baseLang || ns.defaultLocale) || DEFAULT_LOCALE;
    const normTarget = normalizeTag(targetLang);
    const baseCat = ns.catalogs[normBase];
    if (!baseCat || !normTarget) {
      return [];
    }
    const targetCat = ns.catalogs[normTarget] || Object.create(null);
    const missing = [];
    const keys = Object.keys(baseCat);
    for (let i = 0; i < keys.length; i++) {
      const k = keys[i];
      if (typeof targetCat[k] !== "string" || targetCat[k].length === 0) {
        missing.push(k);
      }
    }
    return missing.sort();
  }

  function createNamespace(namespace, opts) {
    const ns = ensureNamespace(namespace);
    if (opts && opts.defaultLocale) {
      setDefault(ns.name, opts.defaultLocale);
    }
    if (opts && opts.fallbacks) {
      setFallbacks(ns.name, opts.fallbacks);
    }
    return {
      namespace: ns.name,
      register: function (lang, phrases) {
        return register(ns.name, lang, phrases);
      },
      loadJson: function (lang, jsonText) {
        return loadJson(ns.name, lang, jsonText);
      },
      setDefault: function (lang) {
        return setDefault(ns.name, lang);
      },
      setFallbacks: function (fallbacks) {
        return setFallbacks(ns.name, fallbacks);
      },
      t: function (key, args, lang) {
        return t(key, args, { namespace: ns.name, lang: lang });
      },
      tFor: function (playerId, key, args) {
        return tFor(playerId, key, args, { namespace: ns.name });
      },
      has: function (key, lang) {
        return has(key, lang, ns.name);
      },
      missingKeys: function (targetLang, baseLang) {
        return missingKeys(ns.name, targetLang, baseLang);
      },
    };
  }

  const api = {
    normalizeTag: normalizeTag,
    fallbackChain: fallbackChain,
    register: register,
    loadJson: loadJson,
    setDefault: setDefault,
    setFallbacks: setFallbacks,
    setMissingHandler: setMissingHandler,
    setPlayerLanguage: setPlayerLanguage,
    getPlayerLanguage: getPlayerLanguage,
    clearPlayerLanguage: clearPlayerLanguage,
    onPlayerDisconnect: onPlayerDisconnect,
    onPlayerReuse: onPlayerReuse,
    format: format,
    t: t,
    tFor: tFor,
    tNs: tNs,
    has: has,
    listLocales: listLocales,
    missingKeys: missingKeys,
    createNamespace: createNamespace,
  };

  if (typeof root.AddEventHandler === "function") {
    let isServer = true;
    if (typeof root.IsDuplicityVersion === "function") {
      try {
        if (root.IsDuplicityVersion() === false) {
          isServer = false;
        }
      } catch (_err) {
        // Default to server-safe cleanup registration.
      }
    }
    if (isServer) {
      try {
        root.AddEventHandler("playerDropped", function () {
          if (typeof root.source !== "undefined" && root.source !== null) {
            onPlayerDisconnect(root.source);
          }
        });
        root.AddEventHandler("playerJoining", function (oldId) {
          const cur = typeof root.source !== "undefined" ? root.source : null;
          onPlayerReuse(cur, oldId);
        });
      } catch (_err) {
        // Ignore if runtime event hook unavailable.
      }
    }
  }

  if (typeof module === "object" && module && module.exports) {
    module.exports = api;
  }
  root.AmericasMLocale = api;
  if (!root.lib || typeof root.lib !== "object") {
    root.lib = {};
  }
  root.lib.locale = api;
})(typeof globalThis !== "undefined" ? globalThis : this);
