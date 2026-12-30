import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
var __create = Object.create;
var __defProp = Object.defineProperty;
var __getOwnPropDesc = Object.getOwnPropertyDescriptor;
var __getOwnPropNames = Object.getOwnPropertyNames;
var __getProtoOf = Object.getPrototypeOf;
var __hasOwnProp = Object.prototype.hasOwnProperty;
var __require = /* @__PURE__ */ ((x) => typeof require !== "undefined" ? require : typeof Proxy !== "undefined" ? new Proxy(x, {
  get: (a, b) => (typeof require !== "undefined" ? require : a)[b]
}) : x)(function(x) {
  if (typeof require !== "undefined") return require.apply(this, arguments);
  throw Error('Dynamic require of "' + x + '" is not supported');
});
var __commonJS = (cb, mod) => function __require2() {
  try {
    return mod || (0, cb[__getOwnPropNames(cb)[0]])((mod = { exports: {} }).exports, mod), mod.exports;
  } catch (e) {
    throw mod = 0, e;
  }
};
var __copyProps = (to, from, except, desc) => {
  if (from && typeof from === "object" || typeof from === "function") {
    for (let key of __getOwnPropNames(from))
      if (!__hasOwnProp.call(to, key) && key !== except)
        __defProp(to, key, { get: () => from[key], enumerable: !(desc = __getOwnPropDesc(from, key)) || desc.enumerable });
  }
  return to;
};
var __toESM = (mod, isNodeMode, target) => (target = mod != null ? __create(__getProtoOf(mod)) : {}, __copyProps(
  // If the importer is in node compatibility mode or this is not an ESM
  // file that has been converted to a CommonJS file using a Babel-
  // compatible transform (i.e. "__esModule" has not been set), then set
  // "default" to the CommonJS "module.exports" for node compatibility.
  isNodeMode || !mod || !mod.__esModule ? __defProp(target, "default", { value: mod, enumerable: true }) : target,
  mod
));

// node_modules/http_ece/ece.js
var require_ece = __commonJS({
  "node_modules/http_ece/ece.js"(exports, module) {
    "use strict";
    var crypto = __require("crypto");
    var AES_GCM = "aes-128-gcm";
    var PAD_SIZE = { "aes128gcm": 1, "aesgcm": 2 };
    var TAG_LENGTH = 16;
    var KEY_LENGTH = 16;
    var NONCE_LENGTH = 12;
    var SHA_256_LENGTH = 32;
    var MODE_ENCRYPT = "encrypt";
    var MODE_DECRYPT = "decrypt";
    var keylog;
    if (process.env.ECE_KEYLOG === "1") {
      keylog = function(m, k) {
        console.warn(m + " [" + k.length + "]: " + k.toString("base64url"));
        return k;
      };
    } else {
      keylog = function(m, k) {
        return k;
      };
    }
    function decode(b) {
      if (typeof b === "string") {
        return Buffer.from(b, "base64url");
      }
      return b;
    }
    function HMAC_hash(key, input) {
      var hmac = crypto.createHmac("sha256", key);
      hmac.update(input);
      return hmac.digest();
    }
    function HKDF_extract(salt, ikm) {
      keylog("salt", salt);
      keylog("ikm", ikm);
      return keylog("extract", HMAC_hash(salt, ikm));
    }
    function HKDF_expand(prk, info2, l) {
      keylog("prk", prk);
      keylog("info", info2);
      var output = Buffer.alloc(0);
      var T = Buffer.alloc(0);
      info2 = Buffer.from(info2, "ascii");
      var counter = 0;
      var cbuf = Buffer.alloc(1);
      while (output.length < l) {
        cbuf.writeUIntBE(++counter, 0, 1);
        T = HMAC_hash(prk, Buffer.concat([T, info2, cbuf]));
        output = Buffer.concat([output, T]);
      }
      return keylog("expand", output.slice(0, l));
    }
    function HKDF(salt, ikm, info2, len) {
      return HKDF_expand(HKDF_extract(salt, ikm), info2, len);
    }
    function info(base, context) {
      var result = Buffer.concat([
        Buffer.from("Content-Encoding: " + base + "\0", "ascii"),
        context
      ]);
      keylog("info " + base, result);
      return result;
    }
    function lengthPrefix(buffer) {
      var b = Buffer.concat([Buffer.alloc(2), buffer]);
      b.writeUIntBE(buffer.length, 0, 2);
      return b;
    }
    function extractDH(header, mode) {
      var key = header.privateKey;
      var senderPubKey, receiverPubKey;
      if (mode === MODE_ENCRYPT) {
        senderPubKey = key.getPublicKey();
        receiverPubKey = header.dh;
      } else if (mode === MODE_DECRYPT) {
        senderPubKey = header.dh;
        receiverPubKey = key.getPublicKey();
      } else {
        throw new Error("Unknown mode only " + MODE_ENCRYPT + " and " + MODE_DECRYPT + " supported");
      }
      return {
        secret: key.computeSecret(header.dh),
        context: Buffer.concat([
          Buffer.from(header.keylabel, "ascii"),
          Buffer.from([0]),
          lengthPrefix(receiverPubKey),
          // user agent
          lengthPrefix(senderPubKey)
          // application server
        ])
      };
    }
    function extractSecretAndContext(header, mode) {
      var result = { secret: null, context: Buffer.alloc(0) };
      if (header.key) {
        result.secret = header.key;
        if (result.secret.length !== KEY_LENGTH) {
          throw new Error("An explicit key must be " + KEY_LENGTH + " bytes");
        }
      } else if (header.dh) {
        result = extractDH(header, mode);
      } else if (typeof header.keyid !== void 0) {
        result.secret = header.keymap[header.keyid];
      }
      if (!result.secret) {
        throw new Error("Unable to determine key");
      }
      keylog("secret", result.secret);
      keylog("context", result.context);
      if (header.authSecret) {
        result.secret = HKDF(
          header.authSecret,
          result.secret,
          info("auth", Buffer.alloc(0)),
          SHA_256_LENGTH
        );
        keylog("authsecret", result.secret);
      }
      return result;
    }
    function webpushSecret(header, mode) {
      if (!header.authSecret) {
        throw new Error("No authentication secret for webpush");
      }
      keylog("authsecret", header.authSecret);
      var remotePubKey, senderPubKey, receiverPubKey;
      if (mode === MODE_ENCRYPT) {
        senderPubKey = header.privateKey.getPublicKey();
        remotePubKey = receiverPubKey = header.dh;
      } else if (mode === MODE_DECRYPT) {
        remotePubKey = senderPubKey = header.keyid;
        receiverPubKey = header.privateKey.getPublicKey();
      } else {
        throw new Error("Unknown mode only " + MODE_ENCRYPT + " and " + MODE_DECRYPT + " supported");
      }
      keylog("remote pubkey", remotePubKey);
      keylog("sender pubkey", senderPubKey);
      keylog("receiver pubkey", receiverPubKey);
      return keylog(
        "secret dh",
        HKDF(
          header.authSecret,
          header.privateKey.computeSecret(remotePubKey),
          Buffer.concat([
            Buffer.from("WebPush: info\0"),
            receiverPubKey,
            senderPubKey
          ]),
          SHA_256_LENGTH
        )
      );
    }
    function extractSecret(header, mode, keyLookupCallback) {
      if (keyLookupCallback) {
        if (!isFunction(keyLookupCallback)) {
          throw new Error("Callback is not a function");
        }
      }
      if (header.key) {
        if (header.key.length !== KEY_LENGTH) {
          throw new Error("An explicit key must be " + KEY_LENGTH + " bytes");
        }
        return keylog("secret key", header.key);
      }
      if (!header.privateKey) {
        if (!keyLookupCallback) {
          var key = header.keymap && header.keymap[header.keyid];
        } else {
          var key = keyLookupCallback(header.keyid);
        }
        if (!key) {
          throw new Error('No saved key (keyid: "' + header.keyid + '")');
        }
        return key;
      }
      return webpushSecret(header, mode);
    }
    function deriveKeyAndNonce(header, mode, lookupKeyCallback) {
      if (!header.salt) {
        throw new Error("must include a salt parameter for " + header.version);
      }
      var keyInfo;
      var nonceInfo;
      var secret;
      if (header.version === "aesgcm") {
        var s = extractSecretAndContext(header, mode, lookupKeyCallback);
        keyInfo = info("aesgcm", s.context);
        nonceInfo = info("nonce", s.context);
        secret = s.secret;
      } else if (header.version === "aes128gcm") {
        keyInfo = Buffer.from("Content-Encoding: aes128gcm\0");
        nonceInfo = Buffer.from("Content-Encoding: nonce\0");
        secret = extractSecret(header, mode, lookupKeyCallback);
      } else {
        throw new Error("Unable to set context for mode " + header.version);
      }
      var prk = HKDF_extract(header.salt, secret);
      var result = {
        key: HKDF_expand(prk, keyInfo, KEY_LENGTH),
        nonce: HKDF_expand(prk, nonceInfo, NONCE_LENGTH)
      };
      keylog("key", result.key);
      keylog("nonce base", result.nonce);
      return result;
    }
    function parseParams(params) {
      var header = {};
      header.version = params.version || "aes128gcm";
      header.rs = parseInt(params.rs, 10);
      if (isNaN(header.rs)) {
        header.rs = 4096;
      }
      var overhead = PAD_SIZE[header.version];
      if (header.version === "aes128gcm") {
        overhead += TAG_LENGTH;
      }
      if (header.rs <= overhead) {
        throw new Error("The rs parameter has to be greater than " + overhead);
      }
      if (params.salt) {
        header.salt = decode(params.salt);
        if (header.salt.length !== KEY_LENGTH) {
          throw new Error("The salt parameter must be " + KEY_LENGTH + " bytes");
        }
      }
      header.keyid = params.keyid;
      if (params.key) {
        header.key = decode(params.key);
      } else {
        header.privateKey = params.privateKey;
        if (!header.privateKey) {
          header.keymap = params.keymap;
        }
        if (header.version !== "aes128gcm") {
          header.keylabel = params.keylabel || "P-256";
        }
        if (params.dh) {
          header.dh = decode(params.dh);
        }
      }
      if (params.authSecret) {
        header.authSecret = decode(params.authSecret);
      }
      return header;
    }
    function generateNonce(base, counter) {
      var nonce = Buffer.from(base);
      var m = nonce.readUIntBE(nonce.length - 6, 6);
      var x = ((m ^ counter) & 16777215) + ((m / 16777216 ^ counter / 16777216) & 16777215) * 16777216;
      nonce.writeUIntBE(x, nonce.length - 6, 6);
      keylog("nonce" + counter, nonce);
      return nonce;
    }
    function readHeader(buffer, header) {
      var idsz = buffer.readUIntBE(20, 1);
      header.salt = buffer.slice(0, KEY_LENGTH);
      header.rs = buffer.readUIntBE(KEY_LENGTH, 4);
      header.keyid = buffer.slice(21, 21 + idsz);
      return 21 + idsz;
    }
    function unpadLegacy(data, version) {
      var padSize = PAD_SIZE[version];
      var pad = data.readUIntBE(0, padSize);
      if (pad + padSize > data.length) {
        throw new Error("padding exceeds block size");
      }
      keylog("padding", data.slice(0, padSize + pad));
      var padCheck = Buffer.alloc(pad);
      padCheck.fill(0);
      if (padCheck.compare(data.slice(padSize, padSize + pad)) !== 0) {
        throw new Error("invalid padding");
      }
      return data.slice(padSize + pad);
    }
    function unpad(data, last) {
      var i = data.length - 1;
      while (i >= 0) {
        if (data[i]) {
          if (last) {
            if (data[i] !== 2) {
              throw new Error("last record needs to start padding with a 2");
            }
          } else {
            if (data[i] !== 1) {
              throw new Error("last record needs to start padding with a 2");
            }
          }
          return data.slice(0, i);
        }
        --i;
      }
      throw new Error("all zero plaintext");
    }
    function decryptRecord(key, counter, buffer, header, last) {
      keylog("decrypt", buffer);
      var nonce = generateNonce(key.nonce, counter);
      var gcm = crypto.createDecipheriv(AES_GCM, key.key, nonce);
      gcm.setAuthTag(buffer.slice(buffer.length - TAG_LENGTH));
      var data = gcm.update(buffer.slice(0, buffer.length - TAG_LENGTH));
      data = Buffer.concat([data, gcm.final()]);
      keylog("decrypted", data);
      if (header.version !== "aes128gcm") {
        return unpadLegacy(data, header.version);
      }
      return unpad(data, last);
    }
    function decrypt(buffer, params, keyLookupCallback) {
      var header = parseParams(params);
      if (header.version === "aes128gcm") {
        var headerLength = readHeader(buffer, header);
        buffer = buffer.slice(headerLength);
      }
      var key = deriveKeyAndNonce(header, MODE_DECRYPT, keyLookupCallback);
      var start = 0;
      var result = Buffer.alloc(0);
      var chunkSize = header.rs;
      if (header.version !== "aes128gcm") {
        chunkSize += TAG_LENGTH;
      }
      for (var i = 0; start < buffer.length; ++i) {
        var end = start + chunkSize;
        if (header.version !== "aes128gcm" && end === buffer.length) {
          throw new Error("Truncated payload");
        }
        end = Math.min(end, buffer.length);
        if (end - start <= TAG_LENGTH) {
          throw new Error("Invalid block: too small at " + i);
        }
        var block = decryptRecord(
          key,
          i,
          buffer.slice(start, end),
          header,
          end >= buffer.length
        );
        result = Buffer.concat([result, block]);
        start = end;
      }
      return result;
    }
    function encryptRecord(key, counter, buffer, pad, header, last) {
      keylog("encrypt", buffer);
      pad = pad || 0;
      var nonce = generateNonce(key.nonce, counter);
      var gcm = crypto.createCipheriv(AES_GCM, key.key, nonce);
      var ciphertext = [];
      var padSize = PAD_SIZE[header.version];
      var padding = Buffer.alloc(pad + padSize);
      padding.fill(0);
      if (header.version !== "aes128gcm") {
        padding.writeUIntBE(pad, 0, padSize);
        keylog("padding", padding);
        ciphertext.push(gcm.update(padding));
        ciphertext.push(gcm.update(buffer));
        if (!last && padding.length + buffer.length < header.rs) {
          throw new Error("Unable to pad to record size");
        }
      } else {
        ciphertext.push(gcm.update(buffer));
        padding.writeUIntBE(last ? 2 : 1, 0, 1);
        keylog("padding", padding);
        ciphertext.push(gcm.update(padding));
      }
      gcm.final();
      var tag = gcm.getAuthTag();
      if (tag.length !== TAG_LENGTH) {
        throw new Error("invalid tag generated");
      }
      ciphertext.push(tag);
      return keylog("encrypted", Buffer.concat(ciphertext));
    }
    function writeHeader(header) {
      var ints = Buffer.alloc(5);
      var keyid = Buffer.from(header.keyid || []);
      if (keyid.length > 255) {
        throw new Error("keyid is too large");
      }
      ints.writeUIntBE(header.rs, 0, 4);
      ints.writeUIntBE(keyid.length, 4, 1);
      return Buffer.concat([header.salt, ints, keyid]);
    }
    function encrypt(buffer, params, keyLookupCallback) {
      if (!Buffer.isBuffer(buffer)) {
        throw new Error("buffer argument must be a Buffer");
      }
      var header = parseParams(params);
      if (!header.salt) {
        header.salt = crypto.randomBytes(KEY_LENGTH);
      }
      var result;
      if (header.version === "aes128gcm") {
        if (header.privateKey && !header.keyid) {
          header.keyid = header.privateKey.getPublicKey();
        }
        result = writeHeader(header);
      } else {
        result = Buffer.alloc(0);
      }
      var key = deriveKeyAndNonce(header, MODE_ENCRYPT, keyLookupCallback);
      var start = 0;
      var padSize = PAD_SIZE[header.version];
      var overhead = padSize;
      if (header.version === "aes128gcm") {
        overhead += TAG_LENGTH;
      }
      var pad = isNaN(parseInt(params.pad, 10)) ? 0 : parseInt(params.pad, 10);
      var counter = 0;
      var last = false;
      while (!last) {
        var recordPad = Math.min(header.rs - overhead - 1, pad);
        if (header.version !== "aes128gcm") {
          recordPad = Math.min((1 << padSize * 8) - 1, recordPad);
        }
        if (pad > 0 && recordPad === 0) {
          ++recordPad;
        }
        pad -= recordPad;
        var end = start + header.rs - overhead - recordPad;
        if (header.version !== "aes128gcm") {
          last = end > buffer.length;
        } else {
          last = end >= buffer.length;
        }
        last = last && pad <= 0;
        var block = encryptRecord(
          key,
          counter,
          buffer.slice(start, end),
          recordPad,
          header,
          last
        );
        result = Buffer.concat([result, block]);
        start = end;
        ++counter;
      }
      return result;
    }
    function isFunction(object) {
      return typeof object === "function";
    }
    module.exports = {
      decrypt,
      encrypt
    };
  }
});

// src/server.mjs
var import_http_ece = __toESM(require_ece(), 1);
import { createECDH, createHash, createPrivateKey, generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";
var VERSION = "0.1.0";
var CONFIG_META_KEY = "kestral/app-config";
var SECRETS_META_KEY = "kestral/app-secrets";
var CONTACT = "https://github.com/ManuelZierl/kestral";
var TIMEOUT_MS = 15e3;
var MAX_DEVICES = 20;
var REMEMBERED = 200;
var MAX_TTL_SECONDS = 28 * 86400;
var TOKEN = "notification_token";
var defaults = { url: "", format: "ntfy", kestral_address: "" };
var settingsSchema = {
  type: "object",
  additionalProperties: false,
  required: Object.keys(defaults),
  properties: {
    url: {
      type: "string",
      title: "Address to send to",
      maxLength: 2048,
      description: "Optional, in addition to browsers. For ntfy the address with the topic, for example https://ntfy.sh/a-long-random-name. Whoever knows an ntfy topic can read it."
    },
    format: {
      type: "string",
      title: "Kind of address",
      enum: ["ntfy", "webhook"],
      description: "ntfy shows the message in the ntfy app. webhook posts JSON to any address."
    },
    kestral_address: {
      type: "string",
      title: "Your Kestral address",
      maxLength: 2048,
      description: "The address you open Kestral with, for example https://kestral.example.net/. Messages to ntfy or a webhook then link to the run. Browsers do not need it."
    }
  }
};
var text = (maxLength) => ({ type: "string", minLength: 1, maxLength });
var tool = (name, description, properties, effect) => ({
  name,
  description,
  effect,
  inputSchema: { type: "object", additionalProperties: false, required: Object.keys(properties), properties }
});
var tools = [
  tool("notification.send", "Send one notification about a routine to the browsers and the address you chose.", {
    id: text(200),
    event: { type: "string", enum: ["completed", "failed", "approval-needed", "test"] },
    title: text(200),
    body: text(1e3),
    link: { type: "string", pattern: "^#/", maxLength: 500 },
    expires_at: text(64)
  }, "external-write"),
  tool("notification.push-status", "List the browsers that receive notifications.", {}, "read-only"),
  tool("notification.push-add", "Notify one more browser.", {
    name: text(100),
    subscription: {
      type: "object",
      additionalProperties: false,
      required: ["endpoint", "p256dh", "auth"],
      properties: { endpoint: text(2048), p256dh: text(200), auth: text(100) }
    }
  }, "local-write"),
  tool("notification.push-remove", "Stop notifying one browser.", { id: text(64) }, "local-write")
];
var isLoopback = (host) => host === "localhost" || host === "[::1]" || /^127\.\d+\.\d+\.\d+$/.test(host);
function address(value, what) {
  let url;
  try {
    url = new URL(value);
  } catch {
    throw new Error(`${what} is not a web address.`);
  }
  if (!["https:", "http:"].includes(url.protocol) || url.username || url.password) throw new Error(`${what} must start with https:// or http:// and hold no password.`);
  return url;
}
function settings(raw, secrets) {
  const config = { ...defaults, ...raw };
  if (Object.keys(config).length !== 3 || Object.values(config).some((value) => typeof value !== "string") || !["ntfy", "webhook"].includes(config.format)) {
    throw new Error("The Push Notifications settings are invalid. Open them and save them again.");
  }
  const url = config.url.trim() ? address(config.url.trim(), "The address to send to") : null;
  const kestral = config.kestral_address.trim() ? address(config.kestral_address.trim(), "Your Kestral address") : null;
  const token = secrets?.[TOKEN];
  if (token && url && url.protocol !== "https:" && !isLoopback(url.hostname)) throw new Error("The access token is only sent over https://. Change the address or clear the token.");
  if (url && config.format === "ntfy" && !/^[-_A-Za-z0-9]{1,64}$/.test(url.pathname.split("/").at(-1))) throw new Error("The ntfy address must end with a topic, for example https://ntfy.sh/a-long-random-name.");
  return { url, kestral, token, format: config.format };
}
function openStore(directory) {
  const file = join(directory, "push.json");
  let state;
  const save = () => {
    const temporary = `${file}.${randomUUID()}.tmp`;
    try {
      writeFileSync(temporary, JSON.stringify(state), { mode: 384, flush: true });
      renameSync(temporary, file);
    } catch (error) {
      rmSync(temporary, { force: true });
      throw error;
    }
  };
  try {
    state = JSON.parse(readFileSync(file, "utf8"));
    if (state.version !== 1 || !state.key?.d || !Array.isArray(state.devices) || !Array.isArray(state.sent)) throw new Error("The stored browsers cannot be read. Remove the data of this app and register them again.");
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    mkdirSync(directory, { recursive: true });
    const { privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
    state = { version: 1, key: privateKey.export({ format: "jwk" }), devices: [], sent: [] };
    save();
  }
  return {
    key: state.key,
    devices: () => state.devices,
    add(device2) {
      const others = state.devices.filter(({ id }) => id !== device2.id);
      if (others.length >= MAX_DEVICES) throw new Error(`Up to ${MAX_DEVICES} browsers can be notified. Remove one first.`);
      state.devices = [...others, device2];
      save();
    },
    remove(id) {
      state.devices = state.devices.filter((device2) => device2.id !== id);
      save();
    },
    wasSent: (id, target) => state.sent.some((entry) => entry[0] === id && entry[1] === target),
    markSent(id, target) {
      state.sent = [...state.sent, [id, target]].slice(-REMEMBERED);
      save();
    }
  };
}
var base64url = (value) => Buffer.from(value).toString("base64url");
var publicKey = (key) => Buffer.concat([Buffer.of(4), Buffer.from(key.x, "base64url"), Buffer.from(key.y, "base64url")]).toString("base64url");
function authorization(key, origin, now = Date.now()) {
  const content = [{ typ: "JWT", alg: "ES256" }, { aud: origin, exp: Math.floor(now / 1e3) + 12 * 3600, sub: CONTACT }].map((part) => base64url(JSON.stringify(part))).join(".");
  const signature = sign("sha256", Buffer.from(content), { key: createPrivateKey({ key, format: "jwk" }), dsaEncoding: "ieee-p1363" });
  return `vapid t=${content}.${signature.toString("base64url")}, k=${publicKey(key)}`;
}
function device({ name, subscription }) {
  const { endpoint, p256dh, auth } = subscription;
  const url = address(endpoint, "The push service of this browser");
  if (url.protocol !== "https:" && !isLoopback(url.hostname)) throw new Error("The push service of this browser must use https://.");
  const point = Buffer.from(p256dh, "base64url");
  if (point.length !== 65 || point[0] !== 4 || Buffer.from(auth, "base64url").length !== 16) throw new Error("This browser sent unusable keys. Turn its notifications off and on again.");
  return { id: createHash("sha256").update(endpoint).digest("hex"), name: name.trim(), added_at: (/* @__PURE__ */ new Date()).toISOString(), endpoint, p256dh, auth };
}
async function post(url, options) {
  let response;
  try {
    response = await fetch(url, { method: "POST", redirect: "error", signal: AbortSignal.timeout(TIMEOUT_MS), ...options });
  } catch (error) {
    return { again: error.name === "TimeoutError" ? "no answer in time" : `not reachable (${error.cause?.code ?? error.message})` };
  }
  await response.body?.cancel();
  if (response.ok) return {};
  const problem = `refused with status ${response.status}`;
  return response.status === 429 || response.status >= 500 ? { again: problem } : { refused: problem, status: response.status };
}
function toBrowser(target, notice, key) {
  const seconds = Math.floor((Date.parse(notice.expires_at) - Date.now()) / 1e3);
  const { id, title, body, link } = notice;
  const topic = createHash("sha256").update(id).digest("base64url").slice(0, 32);
  const privateKey = createECDH("prime256v1");
  privateKey.generateKeys();
  return post(target.endpoint, {
    headers: {
      Authorization: authorization(key, new URL(target.endpoint).origin),
      "Content-Encoding": "aes128gcm",
      "Content-Type": "application/octet-stream",
      TTL: String(Math.min(Math.max(seconds, 0), MAX_TTL_SECONDS)),
      Urgency: notice.event === "approval-needed" ? "high" : "normal",
      // A repetition replaces a message that still waits for the browser.
      Topic: topic
    },
    body: import_http_ece.default.encrypt(Buffer.from(JSON.stringify({ id: topic, title, body, link })), { version: "aes128gcm", dh: target.p256dh, authSecret: target.auth, privateKey })
  });
}
function toAddress({ url, kestral, token, format }, notice) {
  const link = kestral ? new URL(notice.link, kestral).href : void 0;
  const headers = { "Content-Type": "application/json", ...token && { Authorization: `Bearer ${token}` } };
  if (format === "webhook") {
    const { id, event, title, body, expires_at } = notice;
    return post(url, { headers: { ...headers, "Idempotency-Key": id }, body: JSON.stringify({ id, event, title, body, url: link, expires_at }) });
  }
  const topic = url.pathname.split("/").at(-1);
  return post(new URL(".", url), {
    headers,
    body: JSON.stringify({ topic, title: notice.title, message: notice.body, click: link, priority: notice.event === "approval-needed" ? 4 : 3 })
  });
}
async function send(notice, store, config) {
  if (!(Date.parse(notice.expires_at) > Date.now())) return { status: "not-sent", reason: "It was too late." };
  const targets = store.devices().map((entry) => ({ key: entry.id, name: entry.name, run: () => toBrowser(entry, notice, store.key), gone: () => store.remove(entry.id) }));
  if (config.url) targets.push({ key: "address", name: config.url.host, run: () => toAddress(config, notice) });
  if (!targets.length) return { status: "not-sent", reason: "No browser is registered, and no address is set in the Push Notifications settings." };
  const accepted = [], refused = [], again = [];
  await Promise.all(targets.map(async (target) => {
    if (store.wasSent(notice.id, target.key)) return void accepted.push(target.name);
    const result = await target.run();
    if (result.again) return void again.push(`${target.name}: ${result.again}`);
    if (result.refused) {
      if (target.gone && [404, 410].includes(result.status)) {
        target.gone();
        return void refused.push(`${target.name} no longer accepts notifications and was removed`);
      }
      return void refused.push(`${target.name}: ${result.refused}`);
    }
    store.markSent(notice.id, target.key);
    accepted.push(target.name);
  }));
  if (again.length) throw new Error([...again, ...refused, ...accepted.length ? [`accepted for ${accepted.join(", ")}`] : []].join("; "));
  if (!accepted.length) return { status: "not-sent", reason: `${refused.join("; ")}.` };
  return { status: "accepted", detail: [`Accepted for ${accepted.join(", ")}`, ...refused].join("; ") };
}
var status = (store) => ({ public_key: publicKey(store.key), devices: store.devices().map(({ id, name, added_at }) => ({ id, name, added_at })) });
async function call(name, args, meta, store) {
  if (name === "notification.push-status") return status(store);
  if (name === "notification.push-add") {
    store.add(device(args));
    return status(store);
  }
  if (name === "notification.push-remove") {
    store.remove(args.id);
    return status(store);
  }
  return send(args, store, settings(meta?.[CONFIG_META_KEY], meta?.[SECRETS_META_KEY]));
}
function serve() {
  let store;
  const send2 = (message) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}
`);
  createInterface({ input: process.stdin }).on("line", async (line) => {
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      return;
    }
    const { id, method, params = {} } = message;
    if (id === void 0) return;
    if (method === "initialize") return send2({ id, result: { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "notifications", version: VERSION } } });
    if (method === "ping") return send2({ id, result: {} });
    if (method === "tools/list") return send2({ id, result: { tools: tools.map(({ effect, ...definition }) => definition) } });
    if (method !== "tools/call" || !tools.some(({ name }) => name === params.name)) return send2({ id, error: { code: -32601, message: "Unknown method" } });
    try {
      store ??= openStore(process.env.APP_HOST_DATA_DIR);
      const result = await call(params.name, params.arguments ?? {}, params._meta, store);
      send2({ id, result: { structuredContent: result, content: [{ type: "text", text: result.detail ?? result.reason ?? "Done." }] } });
    } catch (error) {
      send2({ id, result: { isError: true, content: [{ type: "text", text: error.message }] } });
    }
  }).on("close", () => process.exit(0));
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) serve();
export {
  TOKEN,
  authorization,
  call,
  defaults,
  openStore,
  publicKey,
  settings,
  settingsSchema,
  tools
};
