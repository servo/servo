let sharedMemoryCloning;
try {
  const buffer = new WebAssembly.Memory({ shared: true, initial: 1, maximum: 1 }).buffer;
  new MessageChannel().port1.postMessage(buffer);
  sharedMemoryCloning = "allowed";
} catch (e) {
  sharedMemoryCloning = e.name;
}
postMessage({
  crossOriginIsolated: self.crossOriginIsolated,
  sharedArrayBuffer: typeof SharedArrayBuffer,
  sharedMemoryCloning,
});
