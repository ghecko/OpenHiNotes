/**
 * Audio as a browser will play it.
 *
 * The MP3 a HiDock H1 writes keeps every frame to itself (no bit reservoir)
 * and always declares that the audio data fills the whole frame. Its last
 * Huffman code often runs a few bits past that end. Decoders used to shrug
 * (ffmpeg drops the last values of the frame); the MP3 decoder of recent
 * Chrome versions has nothing left to read there, rejects the frame, and
 * stops playback after a few rejected frames in a row: the recording plays
 * one second and goes silent.
 *
 * Such a stream is rewritten with the next frame size up: each frame keeps
 * its content and gets zeros after it, which a decoder may read past the
 * declared end. Nothing else changes, and since no frame borrows room from
 * the one before, the added bytes are padding to every decoder. Only what is
 * given to an <audio> element goes through here: what is uploaded, saved or
 * downloaded stays the file the device wrote.
 */

// kbps by bitrate index, Layer III
const BITRATES_MPEG1 = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
const BITRATES_MPEG2 = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
// Hz by sampling index, per version bits (3 = MPEG-1, 2 = MPEG-2, 0 = MPEG-2.5)
const SAMPLE_RATES: Record<number, number[]> = {
  3: [44100, 48000, 32000],
  2: [22050, 24000, 16000],
  0: [11025, 12000, 8000],
};

// Bytes after the frames that are not audio (the H1 ends its files with a
// 12-byte mark). More than this and the file is not what is expected here.
const MAX_TAIL = 4096;

interface Frame {
  size: number;
  /** Size of the same frame at the next bitrate up; 0 when there is none */
  biggerSize: number;
  /** Third header byte for that bitrate */
  biggerByte: number;
  /** The frame continues in bytes left by the frames before it */
  borrows: boolean;
}

function frameAt(bytes: Uint8Array, at: number): Frame | null {
  if (at + 6 > bytes.length) return null;
  const b1 = bytes[at + 1];
  const b2 = bytes[at + 2];
  if (bytes[at] !== 0xff || (b1 & 0xe0) !== 0xe0) return null;
  const version = (b1 >> 3) & 3;
  const layer = (b1 >> 1) & 3;
  const index = b2 >> 4;
  const rates = SAMPLE_RATES[version];
  const rate = rates?.[(b2 >> 2) & 3];
  // Layer III only, without a checksum (it would cover the bytes changed here)
  if (!rates || !rate || layer !== 1 || (b1 & 1) === 0 || index === 0 || index === 15) return null;

  const mpeg1 = version === 3;
  const kbps = mpeg1 ? BITRATES_MPEG1 : BITRATES_MPEG2;
  const padding = (b2 >> 1) & 1;
  const sizeAt = (i: number) => Math.floor(((mpeg1 ? 144 : 72) * kbps[i] * 1000) / rate) + padding;
  // main_data_begin: 9 bits in MPEG-1, 8 in MPEG-2 and 2.5
  const begin = mpeg1 ? (bytes[at + 4] << 1) | (bytes[at + 5] >> 7) : bytes[at + 4];
  return {
    size: sizeAt(index),
    biggerSize: index < 14 ? sizeAt(index + 1) : 0,
    biggerByte: ((index + 1) << 4) | (b2 & 0x0f),
    borrows: begin !== 0,
  };
}

/**
 * The same MP3 with room after the data of each frame, or null when `bytes`
 * is not a stream this applies to (not Layer III frames from the first byte,
 * a bit reservoir in use, checksums, no bigger frame size) and must be left
 * as it is.
 */
export function reframeMp3(bytes: Uint8Array): Uint8Array | null {
  const frames: Frame[] = [];
  let at = 0;
  let total = 0;
  for (;;) {
    const frame = frameAt(bytes, at);
    if (!frame || at + frame.size > bytes.length) break;
    if (frame.borrows || !frame.biggerSize) return null;
    frames.push(frame);
    at += frame.size;
    total += frame.biggerSize;
  }
  const tail = bytes.length - at;
  if (frames.length === 0 || tail > MAX_TAIL) return null;

  const out = new Uint8Array(total + tail);
  let from = 0;
  let to = 0;
  for (const frame of frames) {
    out.set(bytes.subarray(from, from + frame.size), to);
    out[to + 2] = frame.biggerByte;
    from += frame.size;
    to += frame.biggerSize;
  }
  out.set(bytes.subarray(from), to);
  return out;
}

const made = new WeakMap<Blob, Promise<Blob>>();

/** What to give an <audio> element in place of `blob`: the blob itself for anything but the MP3 described above. */
export function playableAudio(blob: Blob): Promise<Blob> {
  let playable = made.get(blob);
  if (!playable) {
    playable = (async () => {
      try {
        const head = new Uint8Array(await blob.slice(0, 2).arrayBuffer());
        // MPEG audio, Layer III, from the first byte (a tagged MP3 starts with "ID3")
        if (head.length < 2 || head[0] !== 0xff || (head[1] & 0xe6) !== 0xe2) return blob;
        const fixed = reframeMp3(new Uint8Array(await blob.arrayBuffer()));
        return fixed ? new Blob([fixed.buffer as ArrayBuffer], { type: 'audio/mpeg' }) : blob;
      } catch (err) {
        console.warn('[OpenHiNotes] Could not prepare the audio for playback:', err);
        return blob;
      }
    })();
    made.set(blob, playable);
  }
  return playable;
}
