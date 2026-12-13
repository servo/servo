// META: global=window,dedicatedworker
// META: script=/webcodecs/utils.js

const detachedArrayBuffer = new ArrayBuffer(4);
var b = detachedArrayBuffer.transferToFixedLength();

const invalidConfigs = [
  {
    comment: 'Missing codec',
    config: {},
  },
  {
    comment: 'Empty codec',
    config: {codec: ''},
  },
  {
    comment: 'Valid codec, detached description',
    config: {codec: 'vp8', description: detachedArrayBuffer},
  },
];  // invalidConfigs

invalidConfigs.forEach(entry => {
  promise_test(
      t => {
        return promise_rejects_js(
            t, TypeError, VideoDecoder.isConfigSupported(entry.config));
      },
      'Test that VideoDecoder.isConfigSupported() rejects invalid config:' +
          entry.comment);
});

invalidConfigs.forEach(entry => {
  async_test(
      t => {
        let codec = new VideoDecoder(getDefaultCodecInit(t));
        assert_throws_js(TypeError, () => {
          codec.configure(entry.config);
        });
        t.done();
      },
      'Test that VideoDecoder.configure() rejects invalid config:' +
          entry.comment);
});

const arrayBuffer = new ArrayBuffer(12583);
const arrayBufferView = new DataView(arrayBuffer);

const validButUnsupportedConfigs = [
  {
    comment: 'Unrecognized codec',
    config: {codec: 'bogus'},
  },
  {
    comment: 'Unrecognized codec with dataview description',
    config: {
      codec: '7󠎢ﷺ۹.9',
      description: arrayBufferView,
    },
  },
  {
    comment: 'Audio codec',
    config: {codec: 'vorbis'},
  },
  {
    comment: 'Ambiguous codec',
    config: {codec: 'vp9'},
  },
  {
    comment: 'Codec with bad casing',
    config: {codec: 'Vp09.00.10.08'},
  },
  {
    comment: 'Codec with MIME type',
    config: {codec: 'video/webm; codecs="vp8"'},
  },
  {
    comment: 'Possible future H264 codec string',
    config: {codec: 'avc1.FF000b'},
  },
  {
    comment: 'Possible future H264 codec string (level 2.9)',
    config: {codec: 'avc1.4D401D'},
  },
  {
    comment: 'Possible future HEVC codec string',
    config: {codec: 'hvc1.C99.6FFFFFF.L93'},
  },
  {
    comment: 'Possible future VP9 codec string',
    config: {codec: 'vp09.99.99.08'},
  },
  {
    comment: 'Possible future AV1 codec string',
    config: {codec: 'av01.9.99M.08'},
  },
  {
    comment: 'codec with spaces',
    config: {codec: '  vp09.00.10.08  '},
  },
];  //  validButUnsupportedConfigs

validButUnsupportedConfigs.forEach(entry => {
  promise_test(
      t => {
        return VideoDecoder.isConfigSupported(entry.config).then(support => {
          assert_false(support.supported);
        });
      },
      'Test that VideoDecoder.isConfigSupported() doesn\'t support config: ' +
          entry.comment);
});

validButUnsupportedConfigs.forEach(entry => {
  promise_test(
      t => {
        let isErrorCallbackCalled = false;
        let codec = new VideoDecoder({
          output: t.unreached_func('unexpected output'),
          error: t.step_func(e => {
            isErrorCallbackCalled = true;
            assert_true(e instanceof DOMException);
            assert_equals(e.name, 'NotSupportedError');
            assert_equals(codec.state, 'closed', 'state');
          })
        });
        codec.configure(entry.config);
        return codec.flush()
            .then(t.unreached_func('flush succeeded unexpectedly'))
            .catch(t.step_func(e => {
              assert_true(isErrorCallbackCalled, "isErrorCallbackCalled");
              assert_true(e instanceof DOMException);
              assert_equals(e.name, 'NotSupportedError');
              assert_equals(codec.state, 'closed', 'state');
            }));
      },
      'Test that VideoDecoder.configure() doesn\'t support config: ' +
          entry.comment);
});

promise_test(t => {
  // VideoDecoderInit lacks required fields.
  assert_throws_js(TypeError, () => {
    new VideoDecoder({});
  });

  // VideoDecoderInit has required fields.
  let decoder = new VideoDecoder(getDefaultCodecInit(t));

  assert_equals(decoder.state, 'unconfigured');

  decoder.close();

  return endAfterEventLoopTurn();
}, 'Test VideoDecoder construction');

const validConfigs = [
  {
    comment: 'variant 1 of h264 codec string',
    config: {codec: 'avc3.42001E'},
  },
  {
    comment: 'variant 2 of h264 codec string',
    config: {codec: 'avc1.42001E'},
  },
];  // validConfigs

validConfigs.forEach(entry => {
  promise_test(async t => {
    try {
      await VideoDecoder.isConfigSupported(entry.config);
      var decoder = new VideoDecoder(getDefaultCodecInit(t));
      // Something that works with all codecs:
      entry.config.width = 1280;
      entry.config.height = 720;
      decoder.configure(entry.config);
      return decoder
        .flush()
        .then(
          t.step_func(e => {
            assert_equals(decoder.state, 'configured', 'codec is configured');
          })
        )
        .catch(t.unreached_func('flush succeeded unexpectedly'));
    } catch (e) {
      assert_true(false, entry.comment + ' should not throw');
    }
  }, 'Test that VideoDecoder.isConfigSupported() accepts config:' + entry.comment);
});

promise_test(async t => {
  const validConfig = {codec: 'vp8', codedWidth: 64, codedHeight: 64};
  const {supported} = await VideoDecoder.isConfigSupported(validConfig);
  assert_implements_optional(supported, 'vp8 unsupported');

  const decoder = new VideoDecoder(getDefaultCodecInit(t));
  t.add_cleanup(() => {
    if (decoder.state !== 'closed') {
      decoder.close();
    }
  });

  // Unsupported codec queues an async NotSupportedError; synchronous reset()
  // must cancel it so the subsequent valid configure() succeeds.
  decoder.configure({codec: 'bogus'});
  decoder.reset();
  assert_equals(decoder.state, 'unconfigured');

  decoder.configure(validConfig);
  await decoder.flush();
  assert_equals(decoder.state, 'configured');
}, 'reset() cancels queued unsupported configure() error and allows reconfiguration');

promise_test(async t => {
  const validConfig = {
    codec: 'vp8',
    codedWidth: 64,
    codedHeight: 64,
    hardwareAcceleration: 'prefer-software',
  };
  const {supported} = await VideoDecoder.isConfigSupported(validConfig);
  assert_implements_optional(supported, 'vp8 software decoder unsupported');

  const decoder = new VideoDecoder({
    output: frame => frame.close(),
    error: t.unreached_func('unexpected error after reset()'),
  });
  t.add_cleanup(() => {
    if (decoder.state !== 'closed') {
      decoder.close();
    }
  });

  decoder.configure(validConfig);
  await decoder.flush();

  // Valid 10-byte VP8 keyframe header with truncated payload that fails during
  // asynchronous decoding.
  const corruptVp8Keyframe = new EncodedVideoChunk({
    type: 'key',
    timestamp: 0,
    data: new Uint8Array(
        [0x10, 0x00, 0x00, 0x9d, 0x01, 0x2a, 0x40, 0x00, 0x40, 0x00]),
  });
  decoder.decode(corruptVp8Keyframe);
  const flushPromise = decoder.flush();
  decoder.reset();
  assert_equals(decoder.state, 'unconfigured');

  await promise_rejects_dom(t, 'AbortError', flushPromise);

  decoder.configure(validConfig);
  await decoder.flush();
  assert_equals(decoder.state, 'configured');
}, 'reset() suppresses errors from aborted decode() and flush() and allows reconfiguration');

promise_test(async t => {
  const validConfig = {codec: 'vp8', codedWidth: 64, codedHeight: 64};
  const {supported} = await VideoDecoder.isConfigSupported(validConfig);
  assert_implements_optional(supported, 'vp8 unsupported');

  const unconfiguredDecoder = new VideoDecoder(getDefaultCodecInit(t));
  unconfiguredDecoder.addEventListener(
      'dequeue', t.unreached_func('unexpected dequeue on close()'));
  assert_equals(unconfiguredDecoder.decodeQueueSize, 0);
  unconfiguredDecoder.close();

  const configuredDecoder = new VideoDecoder(getDefaultCodecInit(t));
  t.add_cleanup(() => {
    if (configuredDecoder.state !== 'closed') {
      configuredDecoder.close();
    }
  });
  configuredDecoder.addEventListener(
      'dequeue', t.unreached_func('unexpected dequeue on reset()'));
  configuredDecoder.configure(validConfig);
  assert_equals(configuredDecoder.decodeQueueSize, 0);
  configuredDecoder.reset();

  await endAfterEventLoopTurn();
}, 'reset() and close() do not fire dequeue when decodeQueueSize is 0');

promise_test(async t => {
  const validConfig = {codec: 'vp8', codedWidth: 64, codedHeight: 64};
  const {supported} = await VideoDecoder.isConfigSupported(validConfig);
  assert_implements_optional(supported, 'vp8 unsupported');

  const chunk = new EncodedVideoChunk({
    type: 'key',
    timestamp: 0,
    data: new Uint8Array(
        [0x10, 0x00, 0x00, 0x9d, 0x01, 0x2a, 0x40, 0x00, 0x40, 0x00]),
  });

  for (const action of ['reset', 'close']) {
    const decoder = new VideoDecoder(getDefaultCodecInit(t));
    t.add_cleanup(() => {
      if (decoder.state !== 'closed') {
        decoder.close();
      }
    });

    let dequeueCount = 0;
    const dequeuePromise = new Promise(resolve => {
      decoder.addEventListener('dequeue', t.step_func(() => {
        dequeueCount++;
        assert_equals(decoder.decodeQueueSize, 0,
                      `decodeQueueSize on dequeue after ${action}()`);
        resolve();
      }));
    });

    decoder.configure(validConfig);
    decoder.decode(chunk);
    assert_equals(decoder.decodeQueueSize, 1);

    decoder[action]();
    assert_equals(decoder.decodeQueueSize, 0);
    await dequeuePromise;
    await endAfterEventLoopTurn();
    assert_equals(dequeueCount, 1);
  }
}, 'reset() and close() fire dequeue when decodeQueueSize drops to 0');
