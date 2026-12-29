import { invoke as raw } from "@tauri-apps/api/core";
import { invoke } from "./lib";

/**
 * The bar's half of live voice: microphone, speaker and, for GPT-Live, the
 * WebRTC connection. The browser removes the echo of the voice itself, so
 * the user can talk over it. What the messages mean is the engine's business.
 */
export type LiveEv =
  | { kind: "live_link"; how: "webrtc" | "pcm" | "off" }
  | { kind: "live_send"; text: string }
  | { kind: "live_sound"; pcm: string }
  | { kind: "live_hush" }
  | { kind: "live_state"; state: "connecting" | "ready" | "resting" }
  | { kind: "aloud"; text: string }
  | { kind: "level"; level: number };

type Link = { send?: (text: string) => void; sound?: (pcm: string) => void; hush?: () => void; level: () => number; stop: () => void };

const PIECE = { echoCancellation: true, noiseSuppression: true, autoGainControl: true, channelCount: 1 };

/** Loudness of a stream, 0 to 1, the way the face likes it. */
function meter(ctx: AudioContext, node: AudioNode) {
  const a = ctx.createAnalyser();
  a.fftSize = 512;
  node.connect(a);
  const buf = new Float32Array(a.fftSize);
  return () => {
    a.getFloatTimeDomainData(buf);
    let sum = 0;
    for (const v of buf) sum += v * v;
    return Math.sqrt(Math.min(1, Math.sqrt(sum / buf.length) * 7));
  };
}

/** GPT-Live: sound and messages over WebRTC, straight to the endpoint. */
async function webrtc(alive: () => boolean, lost: (why: string) => void): Promise<Link> {
  const mic = await navigator.mediaDevices.getUserMedia({ audio: PIECE });
  const ctx = new AudioContext();
  const pc = new RTCPeerConnection();
  const speaker = new Audio();
  speaker.autoplay = true;
  const mine = meter(ctx, ctx.createMediaStreamSource(mic));
  let theirs = () => 0;
  pc.ontrack = (e) => {
    const s = e.streams[0] ?? new MediaStream([e.track]);
    speaker.srcObject = s;
    theirs = meter(ctx, ctx.createMediaStreamSource(s));
  };
  for (const t of mic.getAudioTracks()) pc.addTrack(t, mic);
  const ch = pc.createDataChannel("oai-events");
  let over = false;
  const close = () => {
    pc.close();
    void ctx.close().catch(() => {});
  };
  ch.onmessage = (e) => {
    if (typeof e.data !== "string") return;
    void invoke("live_in", { text: e.data });
    // Its last message says what the session cost.
    if (over && e.data.includes('"session.closed"')) close();
  };
  const broke = () => over || lost("The live voice connection broke.");
  ch.onclose = broke;
  let wait = 0;
  pc.onconnectionstatechange = () => {
    clearTimeout(wait);
    if (pc.connectionState === "failed") broke();
    // A short gap heals by itself.
    if (pc.connectionState === "disconnected") wait = window.setTimeout(broke, 5000);
  };
  const link: Link = {
    send: (t) => ch.readyState === "open" && ch.send(t),
    level: () => Math.max(mine(), theirs()),
    stop: () => {
      if (over) return;
      over = true;
      // The microphone goes off now; the line stays a moment for the bill.
      for (const t of mic.getTracks()) t.stop();
      speaker.srcObject = null;
      setTimeout(close, ch.readyState === "open" ? 1500 : 0);
    },
  };
  try {
    await pc.setLocalDescription(await pc.createOffer());
    await gathered(pc);
    if (!alive()) throw null;
    const sdp = await invoke<string>("live_offer", { sdp: pc.localDescription!.sdp });
    if (!alive()) throw null;
    await pc.setRemoteDescription({ type: "answer", sdp });
  } catch (e) {
    link.stop();
    throw e;
  }
  return link;
}

/** All ways to reach this PC, or the ones found in the first second. */
const gathered = (pc: RTCPeerConnection) =>
  new Promise<void>((done) => {
    if (pc.iceGatheringState === "complete") return done();
    const t = setTimeout(done, 1000);
    pc.onicegatheringstatechange = () => {
      if (pc.iceGatheringState !== "complete") return;
      clearTimeout(t);
      done();
    };
  });

/** Gemini Live: plain sound to and from the engine, which holds the socket. */
async function pcm(): Promise<Link> {
  const mic = await navigator.mediaDevices.getUserMedia({ audio: PIECE });
  const ear = new AudioContext({ sampleRate: 16000 });
  const mouth = new AudioContext({ sampleRate: 24000 });
  const all = () => {
    for (const t of mic.getTracks()) t.stop();
    void ear.close().catch(() => {});
    void mouth.close().catch(() => {});
  };
  try {
    await ear.audioWorklet.addModule("/mic.js");
  } catch (e) {
    all();
    throw e;
  }
  const from = ear.createMediaStreamSource(mic);
  const cut = new AudioWorkletNode(ear, "breeze-mic", { numberOfOutputs: 0 });
  cut.port.onmessage = (e) => void raw("live_audio", new Uint8Array(e.data as ArrayBuffer));
  from.connect(cut);
  const out = mouth.createGain();
  out.connect(mouth.destination);
  const mine = meter(ear, from);
  const theirs = meter(mouth, out);
  const queue = new Set<AudioBufferSourceNode>();
  let next = 0;
  return {
    sound: (b64) => {
      const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
      const s = new Int16Array(bytes.buffer, 0, bytes.length >> 1);
      if (!s.length) return;
      const buf = mouth.createBuffer(1, s.length, 24000);
      const ch = buf.getChannelData(0);
      for (let i = 0; i < s.length; i++) ch[i] = s[i] / 32768;
      const n = mouth.createBufferSource();
      n.buffer = buf;
      n.connect(out);
      n.onended = () => queue.delete(n);
      queue.add(n);
      // A little slack at the start covers uneven arrival.
      next = Math.max(next, mouth.currentTime + 0.06);
      n.start(next);
      next += buf.duration;
    },
    hush: () => {
      for (const n of queue) n.stop();
      queue.clear();
      next = 0;
    },
    level: () => Math.max(mine(), theirs()),
    stop: all,
  };
}

function reason(e: unknown): [why: string, fix: string] {
  const name = e instanceof DOMException ? e.name : "";
  if (name === "NotAllowedError") return ["Windows does not let Breeze use the microphone. Allow it for desktop apps.", "mic"];
  if (name === "NotFoundError") return ["Breeze found no microphone.", "mic"];
  if (name === "NotReadableError") return ["Windows can't open the microphone. Another app may be using it.", "mic"];
  return [`Live voice did not start: ${e instanceof Error ? e.message : String(e)}`, ""];
}

/**
 * The very first WebRTC connection of a program takes seconds to set up, and
 * what the user says meanwhile is lost. So that is done before it is needed.
 */
let warmed = false;
export function warmUp() {
  if (warmed) return;
  warmed = true;
  setTimeout(() => new RTCPeerConnection().close(), 300);
}

/** One connection at a time. `level` hears how loud it is. */
export function liveVoice(level: (n: number) => void) {
  let link: Link | null = null;
  let turn = 0;
  let tick = 0;
  const off = () => {
    turn++;
    link?.stop();
    link = null;
    clearInterval(tick);
    level(0);
  };
  const on = async (how: "webrtc" | "pcm") => {
    off();
    const me = turn;
    const alive = () => me === turn;
    const lost = (why: string, fix = "") => alive() && void invoke("live_lost", { why, fix });
    try {
      const l = how === "webrtc" ? await webrtc(alive, lost) : await pcm();
      if (!alive()) return l.stop();
      link = l;
      tick = window.setInterval(() => level(l.level()), 66);
    } catch (e) {
      // A refused offer comes back as text: the engine knows already.
      if (e && typeof e !== "string") lost(...reason(e));
    }
  };
  return (e: LiveEv) => {
    if (e.kind === "live_link") e.how === "off" ? off() : void on(e.how);
    else if (e.kind === "live_send") link?.send?.(e.text);
    else if (e.kind === "live_sound") link?.sound?.(e.pcm);
    else if (e.kind === "live_hush") link?.hush?.();
  };
}
