// Helpers for ToolSource tests.

const kToolsFramePath = '/webmcp/tool-source/resources/tools-frame.html';

// Returns the URL of a test frame on `origin` that registers `tools`, exposed
// to `exposedTo`.
function toolsFrameUrl(origin = self.origin, tools = [], exposedTo = []) {
  const params = new URLSearchParams();
  params.set('tools', tools.join(','));
  for (const exposed of exposedTo) {
    params.append('exposedTo', exposed);
  }
  return `${origin}${kToolsFramePath}?${params}`;
}

// Resolves once the test frame in the window `getWin()` returns tells this
// document that its tools are registered. `getWin` is called when the message
// arrives, so the window may be created after this is called.
function toolsFrameReady(getWin) {
  return new Promise(resolve => {
    window.addEventListener('message', function listener(e) {
      if (e.source === getWin() && e.data?.action === 'toolsFrameReady') {
        window.removeEventListener('message', listener);
        resolve();
      }
    });
  });
}

// Adds an iframe that loads the test frame at `url`, and waits for it to
// register its tools. The frame has the `tools` permissions policy for any
// origin it navigates to.
async function addFrame(t, url) {
  const iframe = document.createElement('iframe');
  iframe.allow = 'tools *';
  iframe.src = url;
  const ready = toolsFrameReady(() => iframe.contentWindow);
  document.body.appendChild(iframe);
  t.add_cleanup(() => iframe.remove());
  await ready;
  return iframe;
}

// Navigates `iframe` to the test frame at `url`, and waits for it to register
// its tools.
async function navigateFrame(iframe, url) {
  const ready = toolsFrameReady(() => iframe.contentWindow);
  iframe.src = url;
  await ready;
}

// Opens a popup that loads the test frame at `url`, and waits for it to
// register its tools.
async function openPopup(t, url) {
  let popup;
  const ready = toolsFrameReady(() => popup);
  popup = window.open(url);
  t.add_cleanup(() => popup.close());
  await ready;
  return popup;
}

let nextCommandId = 0;

// Sends a command to a test frame, and resolves with its result once it's
// done.
function sendCommand(win, command) {
  const id = nextCommandId++;
  return new Promise((resolve, reject) => {
    const listener = e => {
      if (e.data?.id !== id) {
        return;
      }
      window.removeEventListener('message', listener);
      if (e.data.error) {
        reject(new Error(e.data.error));
      } else {
        resolve(e.data.result);
      }
    };
    window.addEventListener('message', listener);
    win.postMessage({...command, id}, '*');
  });
}

// Resolves with the next `toolEvent` message from the test frame `win` with
// the given event `type`.
function nextToolEvent(win, type) {
  return new Promise(resolve => {
    window.addEventListener('message', function listener(e) {
      if (e.source === win && e.data?.action === 'toolEvent' &&
          e.data.type === type) {
        window.removeEventListener('message', listener);
        resolve(e.data);
      }
    });
  });
}

// Creates a ToolSource of `source` with `options`, aborted when `t` is done,
// and collects the value of its `tools` after each `change` event.
class ToolSourceRecorder {
  constructor(t, source, options = {}, ToolSourceInterface = ToolSource) {
    this.controller = new AbortController();
    const signal = options.signal ?
        AbortSignal.any([this.controller.signal, options.signal]) :
        this.controller.signal;
    this.toolSource = new ToolSourceInterface(source, {...options, signal});
    t.add_cleanup(() => this.controller.abort());
    this.updates = [];
    this.events = [];
    this.waiters = [];
    this.toolSource.onchange = e => {
      this.events.push(e);
      this.updates.push(this.toolSource.tools);
      for (const resolve of this.waiters.splice(0)) {
        resolve();
      }
    };
  }

  // Resolves with the oldest value of `tools` after a `change` event that
  // hasn't been returned yet.
  async nextUpdate() {
    while (this.updates.length == 0) {
      await new Promise(resolve => this.waiters.push(resolve));
    }
    return this.updates.shift();
  }
}

function toolNames(tools) {
  return tools.map(tool => tool.name);
}

// Returns the values of `tools` after each `change` event of `recorder` up to
// and including the first one whose tool names are `names`.
async function updatesUntilTools(recorder, names) {
  const updates = [];
  while (true) {
    const tools = await recorder.nextUpdate();
    updates.push(tools);
    if (JSON.stringify(toolNames(tools)) === JSON.stringify(names)) {
      return updates;
    }
  }
}
