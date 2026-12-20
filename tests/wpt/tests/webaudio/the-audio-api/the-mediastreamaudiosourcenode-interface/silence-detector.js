// AudioWorkletProcessor that detects silence and notifies the main thread on
// state change. Require sustained silence before transitioning from non-silent
// to silent so brief resampling/FIFO underruns do not emit spurious state
// transitions.
const SILENCE_DURATION_SEC = 0.05;

class SilenceDetector extends AudioWorkletProcessor {
  constructor() {
    super();
    // Assume silence and no input until the first buffer is processed.
    this.isSilent = true;
    this.hasInput = false;
    this.silentFrames = 0;
  }

  detectSilence(hasInput, input) {
    // Disconnected input immediately counts as silence.
    if (!hasInput) {
      this.silentFrames = 0;
      return true;
    }

    // Any non-zero sample immediately exits silence.
    const channel = input[0];
    if (channel.some((sample) => sample !== 0)) {
      this.silentFrames = 0;
      return false;
    }

    // Already silent; stay silent without accumulating frames further.
    if (this.isSilent) {
      return true;
    }

    // Wait for sustained silence before transitioning from audible to silent.
    this.silentFrames += channel.length;
    return this.silentFrames >= sampleRate * SILENCE_DURATION_SEC;
  }

  process(inputs, outputs, parameters) {
    const input = inputs[0];
    const currentHasInput = input && input.length > 0;
    const isCurrentlySilent = this.detectSilence(currentHasInput, input);

    // Check if state changed
    const hasInputChanged = this.hasInput !== currentHasInput;
    const isSilentChanged = this.isSilent !== isCurrentlySilent;

    // Update state
    this.hasInput = currentHasInput;
    this.isSilent = isCurrentlySilent;

    // Send notifications
    if (hasInputChanged || isSilentChanged) {
      this.port.postMessage({
        type: "stateChanged",
        isSilent: this.isSilent,
        hasInput: this.hasInput,
        hasInputChanged: hasInputChanged,
        isSilentChanged: isSilentChanged,
      });
    }

    // Keep the processor alive even if `process()` runs before an input is
    // connected, or after input stops.
    return true;
  }
}

registerProcessor("silence-detector", SilenceDetector);
