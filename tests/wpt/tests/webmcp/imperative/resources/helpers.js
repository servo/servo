// Helper to wait for postMessage response from iframe
function waitForIframeMessage(action) {
  return new Promise(resolve => {
    const listener = e => {
      if (e.data && e.data.action === action) {
        window.removeEventListener('message', listener);
        resolve(e.data);
      }
    };
    window.addEventListener('message', listener);
  });
}

// Helper to compare tool objects. `actual` may either be a `Tool`, or a plain
// object derived from one (see `convertToCloneableTools()`).
function toolsAreEqual(actual, expected) {
  if (actual.name !== expected.name) {
    return `names are unequal: ${actual.name} !== ${expected.name}`;
  }
  if (actual.description !== expected.description) {
    return `descriptions are unequal: ${actual.description} !== ${expected.description}`;
  }
  if (JSON.stringify(actual.inputSchema) !==
      JSON.stringify(expected.inputSchema)) {
    return `inputSchemas are unequal: ${
        JSON.stringify(
            actual.inputSchema)} !== ${JSON.stringify(expected.inputSchema)}`;
  }
  if (JSON.stringify(actual.outputSchema) !==
      JSON.stringify(expected.outputSchema)) {
    return `outputSchemas are unequal: ${
        JSON.stringify(
            actual.outputSchema)} !== ${JSON.stringify(expected.outputSchema)}`;
  }
  if (actual.origin !== expected.origin) {
    return `origins are unequal: ${actual.origin} !== ${expected.origin}`;
  }
  if ((actual.annotations == null) !== (expected.annotations == null)) {
    return `annotations are unequal: ${
        JSON.stringify(
            actual.annotations)} !== ${JSON.stringify(expected.annotations)}`;
  }
  for (const hint of ['effectHint', 'outputTrustHint', 'audienceHint']) {
    if (actual.annotations?.[hint] !== expected.annotations?.[hint]) {
      return `${hint}s are unequal: ${actual.annotations?.[hint]} !== ${
          expected.annotations?.[hint]}`;
    }
  }

  return true;
}

// Helper to wait for a `toolcancel` event on `document.modelContext` for a
// specific `toolName`.
function waitForToolCancel(toolName) {
  return new Promise(resolve => {
    const listener = e => {
      if (e.toolName === toolName) {
        document.modelContext.removeEventListener('toolcancel', listener);
        resolve(e);
      }
    };
    document.modelContext.addEventListener('toolcancel', listener);
  });
}
