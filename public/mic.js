// Hands the microphone's sound over in pieces of 40 ms: 16 kHz, mono, 16 bit.
registerProcessor(
  "breeze-mic",
  class extends AudioWorkletProcessor {
    buf = new Int16Array(640);
    n = 0;
    process(inputs) {
      const ch = inputs[0]?.[0];
      if (!ch) return true;
      for (const s of ch) {
        this.buf[this.n++] = Math.max(-1, Math.min(1, s)) * 32767;
        if (this.n === this.buf.length) {
          this.port.postMessage(this.buf.buffer, [this.buf.buffer]);
          this.buf = new Int16Array(640);
          this.n = 0;
        }
      }
      return true;
    }
  },
);
