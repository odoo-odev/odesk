/* Hands the microphone's sound to app.js, in pieces of about a tenth of a second. */
class VoiceTap extends AudioWorkletProcessor {
  constructor() {
    super();
    this.size = Math.round(sampleRate / 10);
    this.buf = new Float32Array(this.size);
    this.n = 0;
  }
  process(inputs) {
    const channel = inputs[0][0];
    if (!channel) return true;
    for (const sample of channel) {
      this.buf[this.n++] = sample;
      if (this.n < this.size) continue;
      this.port.postMessage(this.buf.slice());
      this.n = 0;
    }
    return true;
  }
}
registerProcessor("voice-tap", VoiceTap);
