// Creates a dedicated worker, which is in this dedicated worker's agent cluster, and hands it the
// MessagePort it gets from the window.
onmessage = e => {
  if (typeof Worker === "undefined") {
    postMessage("Worker is not exposed in DedicatedWorkerGlobalScope");
    return;
  }
  const worker = new Worker("agent-cluster-receiver-port.js");
  worker.onmessage = workerEvent => postMessage(workerEvent.data);
  worker.postMessage(null, [e.ports[0]]);
};
