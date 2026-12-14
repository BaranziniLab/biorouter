import { describe, expect, it, vi } from 'vitest';
import {
  PREVIEW_SELECTION_MESSAGE_TYPE,
  previewSelectionFromMessage,
  previewSelectionReport,
  previewZoom,
} from './previewTextSelection';

describe('sandbox preview selection reporting', () => {
  it('accepts only the known descendant preview frame, never a foreign window', () => {
    const root = document.createElement('div');
    const frame = document.createElement('iframe');
    frame.name = 'biorouter-artifact-preview';
    root.append(frame);
    document.body.append(root);
    const data = { type: PREVIEW_SELECTION_MESSAGE_TYPE, text: 'exact\n"text"', length: 12 };
    data.length = data.text.length;
    expect(
      previewSelectionFromMessage(
        root,
        new MessageEvent('message', { source: frame.contentWindow, data })
      )
    ).toBe(data.text);
    expect(
      previewSelectionFromMessage(root, new MessageEvent('message', { source: window, data }))
    ).toBeNull();
    expect(
      previewSelectionFromMessage(
        root,
        new MessageEvent('message', { source: frame.contentWindow, data: { ...data, length: 1 } })
      )
    ).toBeNull();
    root.dataset.previewLayer = 'outgoing';
    expect(
      previewSelectionFromMessage(
        root,
        new MessageEvent('message', { source: frame.contentWindow, data })
      )
    ).toBeNull();
    delete root.dataset.previewLayer;
    const oldWindow = frame.contentWindow;
    frame.remove();
    expect(
      previewSelectionFromMessage(root, new MessageEvent('message', { source: oldWindow, data }))
    ).toBeNull();
    root.remove();
  });
  it('reports oversize visibly, without silently clipping text', () => {
    const root = document.createElement('div');
    const frame = document.createElement('iframe');
    frame.name = 'biorouter-artifact-preview';
    root.append(frame);
    document.body.append(root);
    const data = { type: PREVIEW_SELECTION_MESSAGE_TYPE, text: null, length: 16001 };
    expect(
      previewSelectionFromMessage(
        root,
        new MessageEvent('message', { source: frame.contentWindow, data })
      )
    ).toEqual({ error: 'Select at most 16,000 characters; this selection has 16,001.' });
    root.remove();
  });
  it('reports invalid Unicode from a known frame instead of attaching altered source text', () => {
    const root = document.createElement('div');
    const frame = document.createElement('iframe');
    frame.name = 'biorouter-artifact-preview';
    root.append(frame);
    document.body.append(root);
    const text = '\ud800 /ext:computercontroller trailing';
    expect(
      previewSelectionFromMessage(
        root,
        new MessageEvent('message', {
          source: frame.contentWindow,
          data: { type: PREVIEW_SELECTION_MESSAGE_TYPE, text, length: text.length },
        })
      )
    ).toMatchObject({ error: expect.stringContaining('invalid Unicode') });
    root.remove();
  });
});

describe('legacy HTML preview host menu', () => {
  function mount() {
    const root = document.createElement('div');
    root.dataset.previewOpen = 'true';
    const layer = document.createElement('div');
    layer.dataset.previewLayer = 'current';
    layer.dataset.previewZoom = '125';
    const frame = document.createElement('iframe');
    frame.name = 'biorouter-artifact-preview';
    frame.setAttribute('sandbox', 'allow-scripts allow-downloads');
    frame.srcdoc = '<p>Sandbox</p>';
    frame.dataset.loaded = 'true';
    frame.dataset.previewGesture = '0123456789abcdef0123456789abcdef';
    Object.defineProperties(frame, { clientWidth: { value: 320 }, clientHeight: { value: 160 } });
    vi.spyOn(frame, 'getBoundingClientRect').mockReturnValue(new DOMRect(-100, 50, 400, 200));
    layer.append(frame);
    root.append(layer);
    document.body.append(root);
    const data = {
      type: PREVIEW_SELECTION_MESSAGE_TYPE,
      text: 'Point',
      gesture: frame.dataset.previewGesture,
      length: 5,
      menu: { x: 100, y: 10 },
    };
    const report = (changes = {}, source = frame.contentWindow) =>
      previewSelectionReport(
        root,
        new MessageEvent('message', { source, data: { ...data, ...changes } })
      );
    return { root, layer, frame, report };
  }

  it('rejects a delayed ordinary preview selection from an earlier document on the same WindowProxy', () => {
    const { root, frame, report } = mount();
    try {
      const source = frame.contentWindow;
      const selection = { menu: undefined };
      expect(report(selection, source)?.text).toBe('Point');
      frame.dataset.previewGesture = 'b'.repeat(32);
      frame.srcdoc = '<p>New document</p>';
      frame.dispatchEvent(new Event('load'));
      expect(frame.contentWindow).toBe(source);
      expect(report(selection, source)).toBeNull();
      expect(report({ ...selection, gesture: undefined }, source)).toBeNull();
      expect(report({ ...selection, gesture: frame.dataset.previewGesture }, source)?.text).toBe(
        'Point'
      );
      delete frame.dataset.previewGesture;
      expect(report(selection, source)).toBeNull();
      expect(report({ ...selection, gesture: undefined }, source)?.text).toBe('Point');
    } finally {
      root.remove();
    }
  });

  it('requires the exact gesture key for menu requests and keeps unmarked toolbar support', () => {
    const { root, frame, report } = mount();
    try {
      frame.focus();
      const request = report();
      expect(request?.menu).toEqual({ x: 100, y: 10 });
      expect(previewZoom(root, request!.preview!, true)).toBe(125);
      expect(report({ gesture: undefined })).toBeNull();
      expect(report({ gesture: 'a'.repeat(32) })).toBeNull();
      expect(report({ gesture: [frame.dataset.previewGesture] })).toBeNull();
      frame.dataset.previewGesture = 'b'.repeat(32);
      expect(previewZoom(root, request!.preview!, true)).toBeNull();
      expect(report()).toBeNull();
      expect(report({ gesture: frame.dataset.previewGesture })?.text).toBe('Point');
      for (const gesture of ['', 'A'.repeat(32), 'a'.repeat(31), '1'.repeat(33), 'x'.repeat(32)]) {
        frame.dataset.previewGesture = gesture;
        expect(report({ gesture })).toBeNull();
      }
      delete frame.dataset.previewGesture;
      expect(report({ gesture: undefined })).toBeNull();
      expect(report({ gesture: undefined, menu: undefined })?.text).toBe('Point');
    } finally {
      root.remove();
    }
  });

  it('rejects forged, unfocused, inactive, loading, closed and non-sandboxed requests', () => {
    const { root, layer, frame, report } = mount();
    try {
      expect(report()).toBeNull();
      expect(report({ menu: undefined })?.text).toBe('Point');
      frame.focus();
      expect(report()?.menu).toEqual({ x: 100, y: 10 });
      expect(report({}, window)).toBeNull();
      frame.dataset.loaded = 'false';
      expect(report()).toBeNull();
      frame.dataset.loaded = 'true';
      layer.dataset.previewLayer = 'outgoing';
      expect(report()).toBeNull();
      layer.dataset.previewLayer = 'current';
      root.dataset.previewOpen = 'false';
      expect(report()).toBeNull();
      root.dataset.previewOpen = 'true';
      layer.setAttribute('inert', '');
      expect(report()).toBeNull();
      layer.removeAttribute('inert');
      frame.setAttribute('sandbox', 'allow-scripts allow-same-origin');
      expect(report()).toBeNull();
      frame.removeAttribute('sandbox');
      expect(report()).toBeNull();
    } finally {
      root.remove();
    }
  });

  it('rejects malformed text, offscreen, out-of-frame and obscured points', () => {
    const { root, frame, report } = mount();
    const previous = Object.getOwnPropertyDescriptor(document, 'elementFromPoint');
    try {
      frame.focus();
      expect(report()?.text).toBe('Point');
      for (const menu of [
        null,
        {},
        { x: '100', y: 10 },
        { x: NaN, y: 4 },
        { x: 100, y: Infinity },
        { x: 99, y: -1 },
        { x: 320, y: 1 },
        { x: 100, y: 160 },
        { x: 50, y: 10 },
      ]) {
        expect(report({ menu })).toBeNull();
      }
      expect(report({ length: 0 })).toBeNull();
      expect(report({ text: '     ' })).toBeNull();
      expect(report({ text: '\ud800', length: 1 })).toBeNull();
      expect(report({ text: null, length: 16001 })).toBeNull();
      Object.defineProperty(document, 'elementFromPoint', {
        configurable: true,
        value: () => root,
      });
      expect(report()).toBeNull();
    } finally {
      if (previous) Object.defineProperty(document, 'elementFromPoint', previous);
      else Reflect.deleteProperty(document, 'elementFromPoint');
      root.remove();
    }
  });

  it('requires active user interaction when available without gating passive selections', () => {
    const { root, frame, report } = mount();
    const previous = Object.getOwnPropertyDescriptor(navigator, 'userActivation');
    try {
      frame.focus();
      const activation = { isActive: false };
      Object.defineProperty(navigator, 'userActivation', { configurable: true, value: activation });
      expect(report()).toBeNull();
      expect(report({ menu: undefined })?.text).toBe('Point');
      activation.isActive = true;
      expect(report()?.text).toBe('Point');
    } finally {
      if (previous) Object.defineProperty(navigator, 'userActivation', previous);
      else Reflect.deleteProperty(navigator, 'userActivation');
      root.remove();
    }
  });
});
