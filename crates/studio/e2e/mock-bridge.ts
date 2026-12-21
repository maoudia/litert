// Mock Tauri bridge for the Playwright e2e suite (and capture.mjs).
//
// Injected via `page.addInitScript({ path })` BEFORE the app loads, so the
// real @tauri-apps/api finds a Tauri-shaped `window.__TAURI_INTERNALS__`
// from its very first invoke. Only the Tauri boundary is mocked — the app
// logic (Svelte views, api.ts wrappers, chatState reducer) is the real one.
//
// Verified internals contract (installed @tauri-apps/api 2.13.x, checked
// against node_modules source):
//   core.js   invoke()            -> window.__TAURI_INTERNALS__.invoke(cmd, args, options)
//   core.js   transformCallback() -> window.__TAURI_INTERNALS__.transformCallback(cb, once)
//   event.js  listen()            -> invoke("plugin:event|listen", { event, target, handler: <cbId> })
//                                    (handler is the numeric id from transformCallback)
//   event.js  _unlisten()         -> window.__TAURI_EVENT_PLUGIN_INTERNALS__.unregisterListener(event, eventId)
//                                    AND invoke("plugin:event|unlisten", { event, eventId })
//   The package's own test double (@tauri-apps/api/mocks.js) confirms the same
//   surface: invoke / transformCallback / unregisterCallback / runCallback /
//   callbacks + EVENT_PLUGIN_INTERNALS.unregisterListener.
//
// Fidelity rules:
//   - Rejections carry a PLAIN STRING — the shape Rust's `Err(String)`
//     produces (scenario handlers `throw "..."`; anything else is String()-ed).
//   - The DEFAULT_COMMANDS keys below must equal the `generate_handler!` list
//     in crates/studio/src/lib.rs — registry.spec.ts enforces that in CI.
//
// This file stays plain JavaScript on purpose (JSDoc types only, nothing to
// erase): it is evaluated as a classic script inside the page, and
// capture.mjs reuses it verbatim.

/**
 * @typedef {Object} MockScenario
 * @property {Record<string, function(any): any>} commands
 *   Per-command handlers merged OVER DEFAULT_COMMANDS. A handler may return
 *   a value or a Promise, and may throw a string (the Rust Err(String)
 *   rejection shape). Args arrive as the camelCase top-level invoke payload
 *   (`{ req }`, `{ cfg }`, `{ lines }`, ...), exactly like the real bridge.
 * @property {{ channel: string, payloads: any[] }} [events]
 *   Queued emissions for one channel, delivered once a listener for it
 *   exists (or immediately if one is already registered).
 */

// DEFAULT_COMMANDS_START — registry.spec.ts parses the keys between the markers.
const DEFAULT_COMMANDS = {
  server_status: () => ({ running: false, pid: null, host: "127.0.0.1", port: 8080, binary: "/usr/local/bin/litert-lm", binary_source: "path" }),
  server_start: () => 1000,
  server_stop: () => true,
  server_logs: () => "",
  chat_send: () => { throw "the server is not running"; },
  chat_cancel: () => false,
  chat_models: () => [],
  models_list: () => "",
  models_import: () => "",
  models_rename: () => "",
  models_delete: () => "",
  settings_get: () => ({}),
  settings_save: () => undefined,
};
// DEFAULT_COMMANDS_END

const calls = []; // every invoke: { cmd, args } — specs assert through this
let commands = Object.assign({}, DEFAULT_COMMANDS); // scenario overrides on top
const callbacks = new Map(); // cbId -> { fn, once }
const listeners = new Map(); // eventId -> { channel, callbackId }
let pendingEvents = []; // { channel, payload } queued by setScenario
let nextCallbackId = 1;
let nextEventId = 1;

function runCallback(id, data) {
  const entry = callbacks.get(id);
  if (!entry) return;
  if (entry.once) callbacks.delete(id);
  entry.fn(data);
}

function deliver(channel, payload) {
  const targets = [];
  listeners.forEach((l, eventId) => {
    if (l.channel === channel) targets.push(eventId);
  });
  for (const eventId of targets) {
    const l = listeners.get(eventId);
    // The real runtime delivers { event, id, payload } to the callback.
    runCallback(l.callbackId, { event: channel, id: eventId, payload });
  }
}

function flushPending(channel) {
  const due = [];
  const kept = [];
  for (const e of pendingEvents) {
    if (channel === undefined || e.channel === channel) due.push(e);
    else kept.push(e);
  }
  pendingEvents = kept;
  for (const e of due) deliver(e.channel, e.payload);
}

async function invoke(cmd, args, options) {
  calls.push({ cmd, args });
  if (cmd === "plugin:event|listen") {
    const eventId = nextEventId++;
    listeners.set(eventId, { channel: args.event, callbackId: args.handler });
    flushPending(args.event); // queued scenario events for this channel
    return eventId;
  }
  if (cmd === "plugin:event|unlisten") {
    listeners.delete(args.eventId);
    return null;
  }
  const handler = commands[cmd];
  if (!handler) throw `lmkit mock: no handler for command "${cmd}"`;
  try {
    return await handler(args);
  } catch (e) {
    // Rust Err(String): the rejection is a plain string, nothing else.
    throw typeof e === "string" ? e : String(e);
  }
}

/**
 * @param {MockScenario} scenario
 */
function setScenario(scenario) {
  commands = Object.assign(
    {},
    DEFAULT_COMMANDS,
    scenario && scenario.commands ? scenario.commands : {},
  );
  if (scenario && scenario.events) {
    for (const payload of scenario.events.payloads) {
      pendingEvents.push({ channel: scenario.events.channel, payload });
    }
  }
  // Listeners registered BEFORE setScenario (the common case: the app is
  // already mounted) get the queued events now; ones registered later are
  // flushed by the listen branch above.
  if (pendingEvents.length) setTimeout(() => flushPending(), 0);
}

function emit(channel, payload) {
  deliver(channel, payload);
}

window.__TAURI_INTERNALS__ = {
  invoke,
  transformCallback(callback, once) {
    const id = nextCallbackId++;
    callbacks.set(id, { fn: callback, once: !!once });
    return id;
  },
  unregisterCallback(id) {
    callbacks.delete(id);
  },
  runCallback,
  callbacks,
};
window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
  unregisterListener(event, eventId) {
    listeners.delete(eventId);
  },
};

// The pinned mock API (T5 consumes this): setScenario / emit / calls.
window.__lmkitMock = { setScenario, emit, calls };