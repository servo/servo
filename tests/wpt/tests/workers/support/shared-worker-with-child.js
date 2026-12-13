let child;

onconnect = ({ports: [port]}) => {
  port.onmessage = ({data: type}) => {
    if (typeof Worker === 'undefined') {
      port.postMessage({error: 'Worker is unavailable in SharedWorkerGlobalScope'});
      return;
    }
    child ??= new Worker('counting-dedicated-worker.js', {type});
    // The clients take turns so each reply goes back to the current requester.
    child.onmessage = event => port.postMessage(event.data);
    child.onerror = event => {
      event.preventDefault();
      port.postMessage({error: event.message});
    };
    child.postMessage(null);
  };
};
