// META: title=PannerNode HRTF AudioParam automation

'use strict';

// Power-of-two sample rate keeps frame times exact in binary floating point so
// automation events land on deterministic frame boundaries.
const SAMPLE_RATE = 32768;
const RENDER_QUANTUM_FRAMES = 128;
// 64 render quanta (8192 frames = 250 ms) gives back-to-back HRTF cross-fades
// and convolution latency enough time to finish settling.
const RENDER_QUANTA = 64;
const RENDER_FRAMES = RENDER_QUANTA * RENDER_QUANTUM_FRAMES;
const RENDER_DURATION = RENDER_FRAMES / SAMPLE_RATE;
const SOURCE_FREQUENCY_HZ = 440;
// Minimum peak difference relative to the static render's peak amplitude.
// Relative scaling stays invariant to HRTF dataset gain normalization.
const MIN_RELATIVE_AUTOMATION_DIFF = 0.01;
const BUFFER_EPSILON = 1e-6;
const SETTLE_QUANTA = 8;

const PANNER_PARAM_NAMES = Object.freeze([
  'positionX',
  'positionY',
  'positionZ',
  'orientationX',
  'orientationY',
  'orientationZ',
]);

const LISTENER_PARAM_NAMES = Object.freeze([
  'positionX',
  'positionY',
  'positionZ',
  'forwardX',
  'forwardY',
  'forwardZ',
  'upX',
  'upY',
  'upZ',
]);

/**
 * @typedef {Object} HrtfRenderOptions
 * @property {PannerOptions=} pannerOptions PannerNode options merged onto
 *     `{panningModel: 'HRTF', rolloffFactor: 0}`.
 * @property {boolean=} forceKRate Sets every PannerNode and AudioListener
 *     AudioParam to 'k-rate' before scheduling automations.
 * @property {function(OfflineAudioContext, PannerNode): (void|Promise<void>)=}
 *     schedule Optional callback to schedule automations or suspend/resume
 *     hooks before rendering starts.
 */

/**
 * Forces every PannerNode and AudioListener AudioParam to k-rate.
 *
 * @param {BaseAudioContext} context
 * @param {PannerNode} panner
 */
const setAllParamsKRate = (context, panner) => {
  for (const name of PANNER_PARAM_NAMES) {
    panner[name].automationRate = 'k-rate';
  }
  const {listener} = context;
  for (const name of LISTENER_PARAM_NAMES) {
    listener[name].automationRate = 'k-rate';
  }
};

/**
 * Schedules simultaneous linear ramps from t = 0 to endTime on target
 * AudioParams.
 *
 * @param {PannerNode|AudioListener} target
 * @param {Record<string, [number, number]>} ramps Map of AudioParam name to
 *     `[startValue, endValue]`.
 * @param {number=} endTime Ramp end time in seconds.
 */
const scheduleLinearRamps = (target, ramps, endTime = RENDER_DURATION) => {
  for (const [name, [startValue, endValue]] of Object.entries(ramps)) {
    target[name]
        .setValueAtTime(startValue, 0)
        .linearRampToValueAtTime(endValue, endTime);
  }
};

/**
 * Renders a broadband sawtooth source through an HRTF PannerNode.
 *
 * Defaults to `rolloffFactor: 0` and omnidirectional cones so distance and
 * cone gain stay constant at 1 and only HRTF spatialization affects the
 * output.
 *
 * @param {HrtfRenderOptions=} options
 * @return {Promise<AudioBuffer>}
 */
const renderHrtf = async ({
  pannerOptions = {},
  forceKRate = false,
  schedule,
} = {}) => {
  const context = new OfflineAudioContext({
    numberOfChannels: 2,
    length: RENDER_FRAMES,
    sampleRate: SAMPLE_RATE,
  });
  const panner = new PannerNode(context, {
    panningModel: 'HRTF',
    rolloffFactor: 0,
    ...pannerOptions,
  });
  // A sawtooth wave provides broadband harmonic content where HRTF azimuth and
  // elevation differences are prominent across HRTF datasets.
  const source = new OscillatorNode(context, {
    type: 'sawtooth',
    frequency: SOURCE_FREQUENCY_HZ,
  });
  source.connect(panner).connect(context.destination);

  if (forceKRate) {
    setAllParamsKRate(context, panner);
  }

  const scheduleTask = schedule?.(context, panner);
  source.start();
  const [renderedBuffer] = await Promise.all([
    context.startRendering(),
    scheduleTask,
  ]);
  return renderedBuffer;
};

/**
 * Returns the maximum absolute sample difference across all channels of two
 * AudioBuffers.
 *
 * @param {AudioBuffer} bufferA
 * @param {AudioBuffer} bufferB
 * @return {number}
 */
const maxChannelDiff = (bufferA, bufferB) => {
  let maxDiff = 0;
  for (let channel = 0; channel < bufferA.numberOfChannels; ++channel) {
    const samplesA = bufferA.getChannelData(channel);
    const samplesB = bufferB.getChannelData(channel);
    for (let i = 0; i < samplesA.length; ++i) {
      maxDiff = Math.max(maxDiff, Math.abs(samplesA[i] - samplesB[i]));
    }
  }
  return maxDiff;
};

/**
 * Returns the peak absolute sample amplitude across all channels of an
 * AudioBuffer.
 *
 * @param {AudioBuffer} buffer
 * @return {number}
 */
const peakAmplitude = (buffer) => {
  let peak = 0;
  for (let channel = 0; channel < buffer.numberOfChannels; ++channel) {
    const samples = buffer.getChannelData(channel);
    for (let i = 0; i < samples.length; ++i) {
      peak = Math.max(peak, Math.abs(samples[i]));
    }
  }
  return peak;
};

/**
 * Computes the RMS amplitude of `samples[start..end)`.
 *
 * @param {Float32Array} samples
 * @param {number} start
 * @param {number} end
 * @return {number}
 */
const channelRms = (samples, start, end) => {
  const slice = samples.subarray(start, end);
  const sumSq = slice.reduce((sum, sample) => sum + sample * sample, 0);
  return Math.sqrt(sumSq / slice.length);
};

/**
 * Asserts that `reference` is non-silent and that `actual` differs from it by
 * more than `minRatio` of `reference`'s peak amplitude.
 *
 * @param {AudioBuffer} actual
 * @param {AudioBuffer} reference
 * @param {number} minRatio
 * @param {string} description
 */
const assertRelativeDiffExceeds = (actual, reference, minRatio,
                                   description) => {
  const referencePeak = peakAmplitude(reference);
  assert_greater_than(referencePeak, 0,
                      `${description}: reference buffer should be non-silent`);
  assert_greater_than(maxChannelDiff(actual, reference) / referencePeak,
                      minRatio, description);
};

/**
 * Asserts that every channel of two AudioBuffers matches within epsilon.
 *
 * @param {AudioBuffer} actual
 * @param {AudioBuffer} expected
 * @param {number} epsilon
 * @param {string} description
 */
const assertBuffersApproxEqual = (actual, expected, epsilon, description) => {
  assert_equals(actual.numberOfChannels, expected.numberOfChannels,
                `${description}: channel count`);
  for (let channel = 0; channel < actual.numberOfChannels; ++channel) {
    assert_array_approx_equals(actual.getChannelData(channel),
                               expected.getChannelData(channel), epsilon,
                               `${description} (channel ${channel})`);
  }
};

// Per spec, when panningModel is "HRTF", the effective automation rate of
// every PannerNode and AudioListener AudioParam is "k-rate".
promise_test(async () => {
  const pannerOptions = {positionX: -1, positionY: -0.5, positionZ: -1};
  const schedule = (_context, panner) => {
    scheduleLinearRamps(panner, {
      positionX: [-1, 1],
      positionY: [-0.5, 1],
      positionZ: [-1, -0.25],
    });
  };

  const aRateBuffer = await renderHrtf({pannerOptions, schedule});
  const kRateBuffer = await renderHrtf({
    pannerOptions,
    forceKRate: true,
    schedule,
  });
  const staticBuffer = await renderHrtf({pannerOptions});

  assertRelativeDiffExceeds(
      aRateBuffer, staticBuffer, MIN_RELATIVE_AUTOMATION_DIFF,
      'Automated HRTF position should differ from static position');
  assertBuffersApproxEqual(aRateBuffer, kRateBuffer, BUFFER_EPSILON,
                           'HRTF position a-rate vs k-rate');
}, 'PannerNode HRTF position automation behaves as k-rate');

promise_test(async () => {
  const pannerOptions = {positionX: 1, positionY: 0.5, positionZ: -1};
  const schedule = ({listener}) => {
    scheduleLinearRamps(listener, {
      positionX: [0, 0.5],
      forwardX: [0, 1],
      forwardZ: [-1, 0],
      upX: [0, 0.5],
      upY: [1, 0.5],
    });
  };

  const aRateBuffer = await renderHrtf({pannerOptions, schedule});
  const kRateBuffer = await renderHrtf({
    pannerOptions,
    forceKRate: true,
    schedule,
  });
  const staticBuffer = await renderHrtf({pannerOptions});

  assertRelativeDiffExceeds(
      aRateBuffer, staticBuffer, MIN_RELATIVE_AUTOMATION_DIFF,
      'Automated AudioListener with HRTF should differ from static');
  assertBuffersApproxEqual(aRateBuffer, kRateBuffer, BUFFER_EPSILON,
                           'HRTF listener a-rate vs k-rate');
}, 'AudioListener automation with HRTF panner behaves as k-rate');

promise_test(async () => {
  const pannerOptions = {positionX: -1, positionY: 0, positionZ: -1};
  const stepAtFrame = (frame) => (_context, panner) => {
    panner.positionX.setValueAtTime(1, frame / SAMPLE_RATE);
  };

  const midQuantumBuffer = await renderHrtf({
    pannerOptions,
    schedule: stepAtFrame(RENDER_QUANTUM_FRAMES / 2),
  });
  const nextQuantumBuffer = await renderHrtf({
    pannerOptions,
    schedule: stepAtFrame(RENDER_QUANTUM_FRAMES),
  });
  const staticBuffer = await renderHrtf({pannerOptions});

  assertRelativeDiffExceeds(
      midQuantumBuffer, staticBuffer, MIN_RELATIVE_AUTOMATION_DIFF,
      'Mid-quantum step should move the HRTF source after quantum 0');
  assertBuffersApproxEqual(
      midQuantumBuffer, nextQuantumBuffer, BUFFER_EPSILON,
      'Mid-quantum setValueAtTime should match next-quantum step');
}, 'HRTF panner defers mid-quantum setValueAtTime to the next quantum');

promise_test(async () => {
  const pannerOptions = {positionX: -1, positionY: 0, positionZ: 0};
  const suspendTime = RENDER_QUANTUM_FRAMES / SAMPLE_RATE;
  const returnTime = (1.5 * RENDER_QUANTUM_FRAMES) / SAMPLE_RATE;

  // Let quantum 0 render without scheduled events, then schedule a round-trip
  // automation inside quantum 1 that ends back at x = -1 before quantum 2.
  const schedule = async (context, panner) => {
    await context.suspend(suspendTime);
    panner.positionX.setValueAtTime(1, suspendTime)
        .setValueAtTime(-1, returnTime);
    await context.resume();
  };

  const aRateBuffer = await renderHrtf({pannerOptions, schedule});
  const kRateBuffer = await renderHrtf({
    pannerOptions,
    forceKRate: true,
    schedule,
  });
  const staticBuffer = await renderHrtf({pannerOptions});

  assertRelativeDiffExceeds(
      aRateBuffer, staticBuffer, MIN_RELATIVE_AUTOMATION_DIFF,
      'Round-trip HRTF automation should differ from static position');
  assertBuffersApproxEqual(aRateBuffer, kRateBuffer, BUFFER_EPSILON,
                           'Round-trip HRTF automation a-rate vs k-rate');

  // After both cross-fades finish, the source is back on the left (-1, 0, 0),
  // so the left ear must remain louder than the right ear.
  const settleStart = RENDER_FRAMES - SETTLE_QUANTA * RENDER_QUANTUM_FRAMES;
  const leftRms =
      channelRms(aRateBuffer.getChannelData(0), settleStart, RENDER_FRAMES);
  const rightRms =
      channelRms(aRateBuffer.getChannelData(1), settleStart, RENDER_FRAMES);
  assert_greater_than(
      leftRms, rightRms,
      'Left channel should be louder after returning to (-1, 0, 0)');
}, 'HRTF panner restores final direction after round-trip automation');
