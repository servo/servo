onmessage = ({data}) => {
  if (data === 'omitted') {
    postMessage(null);
    return;
  }
  if (data === 'empty') {
    postMessage(null, []);
    return;
  }

  const {port1, port2} = new MessageChannel();
  if (data === 'valid') {
    postMessage('success', [port1, port2]);
    return;
  }

  const invalid = {null: null, object: {}, 'array-like': {length: 3}};
  try {
    postMessage('unexpected success', [port1, invalid[data], port2]);
  } catch (error) {
    postMessage(error.name, [port1, port2]);
  }
};
