// A module's top-level this is undefined, while a classic script's is self.
const type = this === undefined ? 'module' : 'classic';
let count = 0;
self.onmessage = () => self.postMessage({type, count: ++count});
