import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import React from 'react';
import * as jsxRuntime from 'react/jsx-runtime';
import { create, act } from 'react-test-renderer';
import ts from 'typescript';

function loadApp(mockImport, globals) {
  const modules = new Map();
  const load = (name, file) => {
    if (modules.has(name)) return modules.get(name).exports;
    const path = file
      ? new URL(`../src/${file}`, import.meta.url)
      : new URL(`../src/App.tsx`, import.meta.url);
    const { outputText } = ts.transpileModule(readFileSync(path, 'utf8'), {
      compilerOptions: { target: ts.ScriptTarget.ES2020, module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX, esModuleInterop: true },
    });
    const module = { exports: {} };
    modules.set(name, module);
    const require = (id) => mockImport(id, load);
    vm.runInNewContext(`(function(require, module, exports) { ${outputText}\n})`, globals)(require, module, module.exports);
    return module.exports;
  };
  return load('App.tsx', 'App.tsx');
}

function createWindow() {
  const listeners = new Map();
  return {
    location: { search: '' },
    innerWidth: 1200,
    addEventListener(type, handler) {
      if (!listeners.has(type)) listeners.set(type, new Set());
      listeners.get(type).add(handler);
    },
    removeEventListener(type, handler) {
      listeners.get(type)?.delete(handler);
    },
    dispatchEvent() {},
    listeners,
  };
}

function createDocument() {
  return {
    documentElement: { setAttribute() {}, removeAttribute() {} },
    getElementById: () => null,
    createElement: () => ({ id: '', textContent: '' }),
    head: { appendChild() {} },
  };
}

function fixture({ syncThrow = null } = {}) {
  const registrations = [];
  const invokes = [];
  const timers = new Set();

  const register = (source, eventName, handler) => {
    if (syncThrow && source === 'win' && eventName === syncThrow) {
      throw new Error(`sync throw for ${eventName}`);
    }
    const reg = { source, event: eventName, handler, resolved: false, unlistened: false, unlistenCalls: 0, calls: 0 };
    reg.promise = new Promise((resolve, reject) => {
      reg._resolve = resolve;
      reg._reject = reject;
    });
    registrations.push(reg);
    return reg.promise;
  };
  const unlistenerFor = (reg) => () => {
    reg.unlistened = true;
    reg.unlistenCalls += 1;
  };
  const invoke = (command, args) => {
    invokes.push({ command, args });
    if (command === 'get_hardware_status') return Promise.resolve({ power_mode: 2, fan_boost: false, battery_limit: 80 });
    if (command === 'get_app_config') return Promise.resolve(null);
    if (command === 'get_active_skin' || command === 'get_active_background') return Promise.resolve(null);
    return Promise.resolve(undefined);
  };

  const win = {
    listen: (eventName, handler) => register('win', eventName, handler),
    innerSize: async () => ({ width: 1200, height: 800 }),
    scaleFactor: async () => 1,
    minimize: async () => {},
    hide: async () => {},
  };

  const fakeWindow = createWindow();
  const fakeDocument = createDocument();
  const localStorage = { getItem: () => null, setItem: () => {} };
  const globals = {
    console: { ...console, log() {}, warn() {}, error() {} },
    setInterval: (callback) => { timers.add(callback); return callback; },
    clearInterval: (callback) => { timers.delete(callback); },
    setTimeout,
    clearTimeout,
    window: fakeWindow,
    document: fakeDocument,
    localStorage,
    URLSearchParams,
    Event: class Event { constructor(type) { this.type = type; } },
  };

  const moduleExports = loadApp((name) => {
    if (name === 'react') return React;
    if (name === 'react/jsx-runtime') return jsxRuntime;
    if (name === '@tauri-apps/api/core') return { invoke };
    if (name === '@tauri-apps/api/window') return { getCurrentWindow: () => win };
    if (name === '@tauri-apps/api/event') return { listen: (eventName, handler) => register('listen', eventName, handler), emit: async () => {} };
    if (name === './components/MiniDrawer') return { MiniDrawer: () => null };
    if (name === './components/FullDashboard') return { FullDashboard: () => null };
    if (name === './i18n/I18nContext') return { useI18n: () => ({}), trText: (key) => key };
    throw new Error(`Unexpected import: ${name}`);
  }, globals);

  const App = moduleExports.default;

  const state = {
    registrations,
    invokes,
    timers,
    win,
    get App() { return App; },
    forEvent(eventName) { return registrations.filter((reg) => reg.event === eventName); },
    active(eventName) { return state.forEvent(eventName).filter((reg) => reg.resolved && !reg.unlistened); },
    async mount() {
      await act(async () => { state.tree = create(React.createElement(App)); });
      await act(async () => {});
      return state.tree;
    },
    async unmount() {
      await act(async () => { state.tree.unmount(); });
    },
    async resolveAll(filter = () => true) {
      const pending = registrations.filter((reg) => !reg.settled && filter(reg));
      await act(async () => {
        for (const reg of pending) {
          reg.settled = true;
          reg.resolved = true;
          reg._resolve(unlistenerFor(reg));
        }
        await Promise.resolve();
      });
      await act(async () => {});
    },
    async rejectAll(filter = () => true) {
      const pending = registrations.filter((reg) => !reg.settled && filter(reg));
      await act(async () => {
        for (const reg of pending) {
          reg.settled = true;
          reg._reject(new Error('registration rejected'));
        }
        await Promise.resolve();
      });
    },
    invokeActive(eventName) {
      let calls = 0;
      for (const reg of state.active(eventName)) {
        reg.calls += 1;
        calls += 1;
        act(() => { reg.handler({ payload: { power_mode: 2, fan_boost: false, battery_limit: 80 } }); });
      }
      return calls;
    },
  };
  return state;
}

const HW_EVENT = 'hardware-state-updated';

test('unmount before listener promise resolves: resolved listener is unlistened and never active', async (t) => {
  const state = fixture();
  t.after(async () => { if (state.tree) await state.unmount(); });

  await state.mount();
  const hwBefore = state.forEvent(HW_EVENT);
  assert.ok(hwBefore.length >= 1, 'hardware-state-updated should be registered');

  await state.unmount();
  await state.resolveAll(reg => reg.event === HW_EVENT || reg.event === 'lighting://topology_rehashed');
  await new Promise((resolve) => setTimeout(resolve, 10));

  for (const reg of state.forEvent(HW_EVENT)) {
    assert.equal(reg.unlistenCalls, 1, `${reg.event} listener should be unlistened exactly once after late resolve`);
  }
  assert.equal(state.active(HW_EVENT).length, 0, 'no active listener should remain after unmount + late resolve');
  assert.equal(state.invokeActive(HW_EVENT), 0, 'callback must not fire for a listener unlistened on late resolve');

  for (const reg of state.forEvent('lighting://topology_rehashed')) {
    assert.equal(reg.unlistenCalls, 1, 'lighting topology listener should be unlistened exactly once after late resolve');
  }
});

test('repeated mount/unmount (3x) keeps exactly one active listener per event', async (t) => {
  const state = fixture();
  t.after(async () => { if (state.tree) await state.unmount(); });

  for (let cycle = 0; cycle < 3; cycle += 1) {
    await state.mount();
    if (cycle < 2) {
      await state.unmount();
      await state.resolveAll();
    } else {
      await state.resolveAll();
    }
  }

  const hw = state.forEvent(HW_EVENT);
  assert.equal(hw.length, 3, 'three mounts should create three registrations');
  assert.equal(state.active(HW_EVENT).length, 1, 'only the latest mount may keep an active listener');
  assert.equal(state.invokeActive(HW_EVENT), 1, 'triggering the event after 3 cycles must run the callback exactly once');

  const stale = hw.slice(0, 2);
  for (const reg of stale) {
    assert.equal(reg.unlistenCalls, 1, 'listeners from earlier mounts must be unlistened on their own cleanup');
  }
});

test('rejected listener registrations do not surface as unhandled rejections', async (t) => {
  const state = fixture();
  const unhandled = [];
  const onUnhandled = (reason) => unhandled.push(reason);
  process.on('unhandledRejection', onUnhandled);
  t.after(async () => {
    process.off('unhandledRejection', onUnhandled);
    if (state.tree) await state.unmount();
  });

  await state.mount();
  await state.rejectAll();
  await new Promise((resolve) => setTimeout(resolve, 30));

  assert.deepEqual(unhandled, [], `no listener registration should produce an unhandled rejection, got: ${unhandled.map(String).join(' | ')}`);
});

test('synchronous throw from win.listen does not abort the other registrations', async (t) => {
  const state = fixture({ syncThrow: 'reset-to-mini' });
  t.after(async () => { if (state.tree) await state.unmount(); });

  await state.mount();
  await state.resolveAll();

  assert.ok(
    state.registrations.some((reg) => reg.event === 'dc-status-changed'),
    'registrations after a synchronously throwing win.listen must still be attempted',
  );
  assert.equal(state.forEvent('reset-to-mini').length, 0, 'the throwing registration itself must not be recorded');
  await state.unmount();
});