import {
  HiDockDevice, StorageInfo, AudioRecording, DeviceModel, DeviceSettings, RecordingQuality, RecordingState,
  AudioInputSource, BatteryStatus, BluetoothStatus, BluetoothDevice,
} from '@/types';

const VENDOR_ID = 0x10d6;
const ALTERNATE_VENDOR_ID = 0x3887;
const INTERFACE_NUMBER = 0;
const ENDPOINT_IN = 2;
const ENDPOINT_OUT = 1;

/** Size of each bulk IN request. 512 * 128 (wMaxPacketSize multiple). */
const USB_READ_SIZE = 65536;
/**
 * Number of bulk IN transfers kept pending during file streaming.
 * With a single outstanding transferIn the host controller stops polling the
 * device between the completion of one read and the issue of the next (parse,
 * copy, IPC round-trip), which idles the bus. Keeping several transfers queued
 * mirrors what the official jensen.js / node-usb startPoll(3, ...) do.
 * Chrome completes bulk IN transfers on a given endpoint in issue order, so
 * data stays ordered.
 */
const STREAM_INFLIGHT_READS = 3;
/** Progress callbacks are rate-limited to avoid a React re-render per packet. */
const PROGRESS_INTERVAL_MS = 100;
/** After a stream (file list, download): wait this long without data before
 *  considering the device idle, so the next command is not sent mid-stream. */
const STREAM_DRAIN_SILENCE_MS = 150;
const STREAM_DRAIN_MAX_MS = 1500;

const COMMANDS = {
  GET_DEVICE_INFO: 1,
  SET_DEVICE_TIME: 3,
  GET_FILE_LIST: 4,
  TRANSFER_FILE: 5,
  GET_FILE_COUNT: 6,
  DELETE_FILE: 7,
  GET_SETTINGS: 11,
  SET_SETTINGS: 12,
  GET_FILE_BLOCK: 13,
  GET_CARD_INFO: 16,
  FORMAT_CARD: 17,
  GET_RECORDING_FILE: 18,
  SEND_KEY_CODE: 28,
  GET_RECORDING_STATUS: 29,
  SET_RECORDING_QUALITY: 30,
  GET_RECORDING_QUALITY: 31,
  BLUETOOTH_CMD: 4098,
  BLUETOOTH_STATUS: 4099,
  GET_BATTERY_STATUS: 4100,
  BT_SCAN: 4101,
  BT_DEV_LIST: 4102,
  BT_GET_PAIRED_DEV_LIST: 4103,
  BT_REMOVE_PAIRED_DEV: 4104,
  SET_AUDIO_INPUT_DEV: 4105,
  GET_AUDIO_INPUT_DEV: 4106,
};

/** USB product id → model, as in the official jensen.js. */
const MODELS_BY_PRODUCT_ID: Record<number, DeviceModel> = {
  0xb00c: 'hidock-h1', 0xb00d: 'hidock-h1e', 0xb00e: 'hidock-p1', 0xb00f: 'hidock-p1:mini',
  0x0100: 'hidock-h1', 0x0101: 'hidock-h1e', 0x0102: 'hidock-h1', 0x0103: 'hidock-h1e',
  0x2040: 'hidock-p1', 0x2041: 'hidock-p1:mini', 0x0104: 'hidock-h1:lite',
};

export const MODEL_LABELS: Record<DeviceModel, string> = {
  'hidock-h1': 'H1', 'hidock-h1e': 'H1E', 'hidock-p1': 'P1',
  'hidock-p1:mini': 'P1 mini', 'hidock-h1:lite': 'H1 lite', 'unknown': 'Unknown',
};

/** Firmware version numbers are 0x00MMmmpp (1.4.6 = 0x010406 = 66566). */
const P1_FW_RECORDING_QUALITY = 0x010400;
const P1_FW_RECORD_ON_VIBE = 0x010404;
const P1_FW_OPUS_STANDARD = 0x010406;
/** H1/H1E: GET/SET_SETTINGS from 5.0.34, card info / format from 5.0.53. */
const H1_FW_SETTINGS = 0x050022;
const H1_FW_CARD_INFO = 0x050035;
const H1_FW_BLUETOOTH_TONE = 0x050104;
const H1E_FW_NOTIFY_RECORDING = 0x060002;
const H1E_FW_BLUETOOTH_TONE = 0x060104;

/** GET/SET_SETTINGS byte index of each toggle (value 1 = on, 2 = off). */
const SETTING_INDEX: Record<keyof DeviceSettings, number> = {
  autoRecord: 3,
  notifyAboutRecording: 7, // jensen.js "autoPlay"
  usbPopup: 11,            // jensen.js "notification"
  bluetoothTone: 15,       // inverted: 1 = off, 2 = on
  recordOnVibe: 19,
};

/** SEND_KEY_CODE body that presses the record key: starts a recording, or stops the running one. */
const KEY_TOGGLE_RECORDING = [2, 3];
/** How long the device gets to change state after the record key (it took under 1 s on a P1). */
const RECORDING_SWITCH_TIMEOUT_MS = 5000;
const RECORDING_SWITCH_POLL_MS = 400;

/** Short commands answer quickly; a missing reply means the firmware lacks the command. */
const SETTINGS_TIMEOUT_MS = 3000;

interface DeviceInfo {
  serialNumber: string;
  firmwareVersion: string;
  versionNumber: number;
}

// ---- Unsigned integer helpers (JS bitwise ops are 32-bit signed) ----

function readU16BE(d: Uint8Array, o: number): number {
  return ((d[o] << 8) | d[o + 1]) >>> 0;
}

function readU32BE(d: Uint8Array, o: number): number {
  return (((d[o] << 24) | (d[o + 1] << 16) | (d[o + 2] << 8) | d[o + 3]) >>> 0);
}

function readU64BE(d: Uint8Array, o: number): number {
  // Returns a JS number — precise up to 2^53
  return readU32BE(d, o) * 0x100000000 + readU32BE(d, o + 4);
}

function writeU16BE(d: Uint8Array, o: number, v: number): void {
  d[o] = (v >> 8) & 0xff;
  d[o + 1] = v & 0xff;
}

function writeU32BE(d: Uint8Array, o: number, v: number): void {
  d[o] = (v >>> 24) & 0xff;
  d[o + 1] = (v >>> 16) & 0xff;
  d[o + 2] = (v >>> 8) & 0xff;
  d[o + 3] = v & 0xff;
}

/**
 * GrowableBuffer — efficient buffer for accumulating USB data with O(1)
 * amortized appends.  Replaces the O(n²) concat-copy pattern where every
 * USB read created a new Uint8Array and copied the entire existing buffer.
 * Uses geometric growth (doubling) with an offset-based consumption model
 * so parsing can advance through data without copying.
 *
 * Ported from the reference hidock-next implementation.
 */
class GrowableBuffer {
  private static readonly MIN_CAPACITY = 65536; // 64 KB — matches USB read size
  private buf: Uint8Array;
  private offset = 0; // read cursor: bytes before this have been consumed
  private used = 0;   // write cursor: bytes after this are uninitialised

  constructor(initialCapacity?: number) {
    const cap = Math.max(initialCapacity ?? GrowableBuffer.MIN_CAPACITY, GrowableBuffer.MIN_CAPACITY);
    this.buf = new Uint8Array(cap);
  }

  get length(): number { return this.used - this.offset; }

  /** Append data, growing the underlying buffer if necessary. */
  append(data: Uint8Array): void {
    if (data.length === 0) return;
    const required = this.used + data.length;
    if (required > this.buf.length) this.grow(required);
    this.buf.set(data, this.used);
    this.used += data.length;
  }

  /** Read one byte at *index* (relative to current offset). */
  byteAt(index: number): number {
    return this.buf[this.offset + index];
  }

  /** Copy-out a range (indices relative to current offset). */
  sliceCopy(start: number, end: number): Uint8Array {
    return this.buf.slice(this.offset + start, this.offset + end);
  }

  /** Advance read cursor by *count* bytes. Compacts when waste > 50 %. */
  consume(count: number): void {
    this.offset += count;
    if (this.offset > this.buf.length / 2) this.compact();
  }

  /** Atomic extract-then-consume. */
  extractAndConsume(start: number, end: number, consumeCount: number): Uint8Array {
    const copy = this.sliceCopy(start, end);
    this.consume(consumeCount);
    return copy;
  }

  /** Reset to empty state, keeping allocated capacity. */
  clear(): void { this.offset = 0; this.used = 0; }

  // ---- internals ----

  private grow(minCapacity: number): void {
    let newCap = this.buf.length;
    while (newCap < minCapacity) newCap *= 2;
    const newBuf = new Uint8Array(newCap);
    newBuf.set(this.buf.subarray(this.offset, this.used));
    this.buf = newBuf;
    this.used -= this.offset;
    this.offset = 0;
  }

  private compact(): void {
    const len = this.length;
    if (len > 0) this.buf.copyWithin(0, this.offset, this.used);
    this.offset = 0;
    this.used = len;
  }
}

// ---- Date parsing from filename ----

function parseFilenameDate(filename: string): Date {
  try {
    // Format: YYYYMMDDHHMMSS (14-digit prefix)
    if (filename.length >= 14 && filename.slice(0, 14).match(/^\d{14}$/)) {
      const year = parseInt(filename.slice(0, 4));
      const month = parseInt(filename.slice(4, 6)) - 1;
      const day = parseInt(filename.slice(6, 8));
      const hour = parseInt(filename.slice(8, 10));
      const minute = parseInt(filename.slice(10, 12));
      const second = parseInt(filename.slice(12, 14));
      return new Date(year, month, day, hour, minute, second);
    }

    // Format: 2025May12-114141-Rec44.hda
    const monthMatch = filename.match(/^(\d{4})([A-Za-z]{3})(\d{1,2})-(\d{2})(\d{2})(\d{2})/);
    if (monthMatch) {
      const [, yearStr, monthStr, dayStr, hourStr, minuteStr, secondStr] = monthMatch;
      const monthMap: Record<string, number> = {
        'Jan': 0, 'Feb': 1, 'Mar': 2, 'Apr': 3, 'May': 4, 'Jun': 5,
        'Jul': 6, 'Aug': 7, 'Sep': 8, 'Oct': 9, 'Nov': 10, 'Dec': 11
      };
      const month = monthMap[monthStr];
      if (month !== undefined) {
        return new Date(parseInt(yearStr), month, parseInt(dayStr),
          parseInt(hourStr), parseInt(minuteStr), parseInt(secondStr));
      }
    }

    // Format: HDA_20250108_144523.hda or 2025-12-08_0044.hda
    const numericMatch = filename.match(/(\d{4})[-_]?(\d{2})[-_]?(\d{2})[-_](\d{2})(\d{2})(\d{2})?/);
    if (numericMatch) {
      const [, yearStr, monthStr, dayStr, hourStr, minuteStr, secondStr] = numericMatch;
      return new Date(parseInt(yearStr), parseInt(monthStr) - 1, parseInt(dayStr),
        parseInt(hourStr), parseInt(minuteStr), parseInt(secondStr || '0'));
    }
  } catch (error) {
    console.debug('[OpenHiNotes] Date parse error for "%s":', filename, error);
  }

  // Fallback to current date
  return new Date();
}

// ---- Audio format detection & WAV header ----

/**
 * Detect audio format from the first bytes of downloaded data.
 * HiDock .hda files can be WAV (RIFF header), MPEG audio, or raw PCM.
 */
function detectAudioFormat(firstChunk: Uint8Array): 'wav' | 'ogg' | 'mpeg' | 'pcm' {
  if (firstChunk.length >= 4) {
    // WAV: starts with "RIFF"
    if (firstChunk[0] === 0x52 && firstChunk[1] === 0x49 &&
        firstChunk[2] === 0x46 && firstChunk[3] === 0x46) {
      return 'wav';
    }
    // Ogg/Opus: starts with "OggS" (P1 standard quality from firmware 1.4.6)
    if (firstChunk[0] === 0x4f && firstChunk[1] === 0x67 &&
        firstChunk[2] === 0x67 && firstChunk[3] === 0x53) {
      return 'ogg';
    }
    // MPEG frame sync: 0xFF followed by 0xE0+ (11 sync bits)
    if (firstChunk[0] === 0xFF && (firstChunk[1] & 0xE0) === 0xE0) {
      return 'mpeg';
    }
  }
  return 'pcm';
}

/**
 * Create a WAV file header for raw PCM data.
 * HiDock file versions: v2 = 16kHz 16-bit mono, others = 16kHz 8-bit mono.
 */
function createWavHeader(
  dataSize: number,
  fileVersion: number,
): Uint8Array {
  const sampleRate = 16000;
  const bitsPerSample = fileVersion === 2 ? 16 : 16; // treat all as 16-bit for browser compat
  const numChannels = 1;
  const byteRate = sampleRate * numChannels * (bitsPerSample / 8);
  const blockAlign = numChannels * (bitsPerSample / 8);

  const header = new ArrayBuffer(44);
  const view = new DataView(header);
  const writeStr = (off: number, s: string) => {
    for (let i = 0; i < s.length; i++) view.setUint8(off + i, s.charCodeAt(i));
  };

  writeStr(0, 'RIFF');
  view.setUint32(4, 36 + dataSize, true);
  writeStr(8, 'WAVE');
  writeStr(12, 'fmt ');
  view.setUint32(16, 16, true);         // PCM sub-chunk size
  view.setUint16(20, 1, true);          // PCM format
  view.setUint16(22, numChannels, true);
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, byteRate, true);
  view.setUint16(32, blockAlign, true);
  view.setUint16(34, bitsPerSample, true);
  writeStr(36, 'data');
  view.setUint32(40, dataSize, true);

  return new Uint8Array(header);
}

/**
 * Recording duration in seconds from file version and size, mirroring the
 * official jensen.js file-list handler. Versions 2/3/8/9 are WAV (44-byte
 * header), 5/6/7 constant-bitrate compressed, 10 Opus.
 */
function estimateDuration(version: number, size: number, fileName: string): number {
  const base = /^\d{14}REC\d+\.wav$/i.test(fileName) ? size / 32 : (size / 32) * 4;
  let ms: number;
  switch (version) {
    case 1: ms = base * 2; break;
    case 2: ms = (size - 44) / 48 / 2; break;      // 48 kHz 16-bit mono (High 768 kbps)
    case 3: ms = (size - 44) / 48 / 2 / 2; break;  // 48 kHz 16-bit stereo
    case 5: ms = size / 12; break;                 // 96 kbps
    case 6: ms = size / 16; break;                 // 128 kbps
    case 7: ms = size / 10; break;                 // 80 kbps
    case 8: ms = (size - 44) / 16 / 2; break;      // 16 kHz 16-bit mono
    case 9: ms = (size - 44) / 16 / 2 / 2; break;  // 16 kHz 16-bit stereo
    case 10: ms = ((size - 126) / 2077) * 1000; break; // Opus 16 kbps
    default: ms = base;
  }
  return Math.max(0, ms / 1000);
}

/**
 * GET_RECORDING_STATUS reply while recording:
 * [type, N, file name (N bytes), elapsed seconds (u16 BE), M, M level samples].
 * Returns undefined for anything else; an empty body (idle) is handled by the caller.
 */
function parseRecordingStatus(body: Uint8Array): RecordingState | undefined {
  if (body.length < 5 || (body[0] !== 0 && body[0] !== 1)) return undefined;
  const nameLength = body[1];
  if (nameLength === 0 || 2 + nameLength + 2 > body.length) return undefined;
  let fileName = '';
  for (let i = 2; i < 2 + nameLength; i++) {
    if (body[i] === 0) return undefined;
    fileName += String.fromCharCode(body[i]);
  }
  return {
    fileName,
    seconds: readU16BE(body, 2 + nameLength),
    type: body[0] === 1 ? 'whisper' : 'record',
  };
}

// ---- Bluetooth helpers ----

function formatMac(bytes: Uint8Array): string {
  return Array.from(bytes, (b) => b.toString(16).toUpperCase().padStart(2, '0')).join('-');
}

function parseMac(mac: string): number[] {
  const parts = mac.split(/[-:]/);
  if (parts.length !== 6) throw new Error(`Invalid MAC address: ${mac}`);
  return parts.map((p) => parseInt(p, 16));
}

/**
 * Parse a device list reply: [0..1] count, then per device a u16 name length,
 * the UTF-8 name, a 6-byte MAC and `extraLen` command-specific bytes.
 */
function parseBluetoothList(body: Uint8Array, extraLen: number): { device: BluetoothDevice; extra: Uint8Array }[] {
  if (body.length < 2) return [];
  const count = readU16BE(body, 0);
  const result: { device: BluetoothDevice; extra: Uint8Array }[] = [];
  const decoder = new TextDecoder();
  let o = 2;
  for (let i = 0; i < count && o + 2 <= body.length; i++) {
    const nameLen = readU16BE(body, o);
    o += 2;
    const name = decoder.decode(body.slice(o, o + nameLen)).trim();
    o += nameLen;
    const mac = formatMac(body.slice(o, o + 6));
    o += 6;
    const extra = body.slice(o, o + extraLen);
    o += extraLen;
    if (nameLen > 0) result.push({ device: { name, mac }, extra });
  }
  return result;
}

// ---- File record parsing ----
// HiDock file record format (from GET_FILE_LIST body):
//   [0]       fileVersion   (uint8)
//   [1]       filenameLen   (uint8)  — single byte; filenames are ≤ 255 chars
//   [0]           fileVersion   (uint8)
//   [1 .. 3]      filenameLen   (uint24 BE)
//   [4 .. 4+N-1]  filename      (ASCII/UTF-16)
//   [4+N .. 7+N]  fileSize      (uint32 BE)
//   [8+N .. 13+N] reserved      (6 bytes)
//   [14+N .. 29+N] signature    (16 bytes)
//   Total per record = 30 + filenameLen

const FILE_RECORD_OVERHEAD = 30;

function parseFileRecord(
  data: Uint8Array,
  offset: number,
  isFirst: boolean = false
): { recording: AudioRecording; bytesRead: number } | null {
  // Discard leading 0xFF bytes (flash padding)
  while (offset < data.length && data[offset] === 0xff) {
    // If we hit 0xFFFF, it's the header, not a record.
    if (data[offset + 1] === 0xff) return null;
    offset++;
  }

  // Need at least version + 3-byte length
  if (offset + 4 > data.length) return null;

  const version = data[offset];
  // Filename length is 3 bytes Big Endian in newer firmwares
  const filenameLen = (data[offset + 1] << 16) | (data[offset + 2] << 8) | data[offset + 3];

  if (isFirst) {
    console.log('[OpenHiNotes] First record header at offset %d: v=%d len=%d total_bytes=%d', 
      offset, version, filenameLen, data.length - offset);
  }

  // Sanity check
  if (version === 255 || filenameLen === 0 || filenameLen > 512) {
     return null; 
  }

  const recordLen = 1 + 3 + 4 + 6 + 16 + filenameLen; 
  if (offset + recordLen > data.length) return null;

  const filenameStart = offset + 4;
  const sizeOffset = filenameStart + filenameLen;
  const size = readU32BE(data, sizeOffset);

  const rawFilename = data.slice(filenameStart, filenameStart + filenameLen);
  
  if (isFirst) {
    console.log('[OpenHiNotes] Raw filename bytes:', Array.from(rawFilename).map(b => b.toString(16).padStart(2, '0')).join(' '));
  }

  // Detect if UTF-16LE or ASCII
  let fileName = '';
  let nullCount = 0;
  if (rawFilename.length >= 4) {
    for (let i = 1; i < rawFilename.length; i += 2) {
      if (rawFilename[i] === 0) nullCount++;
    }
    
    if (nullCount > rawFilename.length / 4) {
      fileName = new TextDecoder('utf-16le').decode(rawFilename);
    } else {
      fileName = new TextDecoder('utf-8').decode(rawFilename);
    }
  } else {
    fileName = new TextDecoder('utf-8').decode(rawFilename);
  }

  // Strip non-printable characters and leading nulls
  fileName = fileName.replace(/[\x00-\x1F\x7F-\x9F]/g, '').trim();

  if (fileName.length < 3) {
    fileName = `Recording_${offset}_${Math.floor(size / 1024)}KB`;
  }

  const sigOffset = sizeOffset + 4 + 6;
  const signature = data.slice(sigOffset, Math.min(sigOffset + 16, data.length));

  return {
    recording: {
      id: `${fileName}_${offset}`,
      fileName,
      size,
      duration: estimateDuration(version, size, fileName),
      dateCreated: parseFilenameDate(fileName),
      fileVersion: version,
      signature,
    },
    bytesRead: recordLen,
  };
}

// ========================================================================

export class DeviceService {
  private device: USBDevice | null = null;
  private sequenceId = 0;
  private receiveBuffer = new GrowableBuffer();
  private connectingPromise: Promise<HiDockDevice> | null = null;

  /**
   * Bulk IN transfers already issued but not yet consumed, in issue order.
   * WebUSB cannot cancel a pending transferIn, so reads left over from a
   * pipelined download are simply consumed by the next command instead of
   * being lost. Cleared on (re)connect and disconnect.
   */
  private pendingReads: Promise<Uint8Array | null>[] = [];

  /** USB read (transferIn) rejections since connect; logged throttled in issueRead(). */
  private usbReadErrors = 0;
  private lastUsbReadErrorLogAt = 0;

  /**
   * In-memory cache of downloaded audio blobs keyed by fileName.
   * Survives component re-renders and page navigations because
   * DeviceService is a singleton.  Cleared on device disconnect.
   */
  private blobCache = new Map<string, Blob>();

  private model: DeviceModel = 'unknown';
  private versionNumber = 0;
  /** Command that answers "is it recording" on this connection: 29 (with elapsed
   *  time), 18 (file name only) on firmware without 29, 0 when neither answers. */
  private recordingStatusCommand = COMMANDS.GET_RECORDING_STATUS;

  /**
   * Tail of the operation chain. The protocol is strictly request/response
   * and sendCommand() drops buffered bytes, so two operations interleaving
   * (e.g. a Bluetooth status poll during a download) would corrupt both.
   */
  private opQueue: Promise<unknown> = Promise.resolve();

  /** Operations running or queued; the recording poll skips its turn when > 0. */
  private pendingOps = 0;

  private exclusive<T>(op: () => Promise<T>): Promise<T> {
    this.pendingOps++;
    const run = this.opQueue.then(op, op).finally(() => { this.pendingOps--; });
    this.opQueue = run.catch(() => undefined);
    return run;
  }

  /** True while a command, a listing or a transfer is running or queued. */
  isBusy(): boolean {
    return this.pendingOps > 0;
  }

  // ---- Public API ----

  async requestDevice(): Promise<USBDevice> {
    try {
      const device = await navigator.usb.requestDevice({
        filters: [
          { vendorId: VENDOR_ID },
          { vendorId: ALTERNATE_VENDOR_ID },
        ],
      });
      return device;
    } catch (error) {
      if (error instanceof Error && error.name === 'NotFoundError') {
        throw new Error('No HiDock device found. Please connect your device.');
      }
      throw error;
    }
  }

  async connectDevice(device: USBDevice): Promise<HiDockDevice> {
    if (this.connectingPromise) return this.connectingPromise;

    this.connectingPromise = (async () => {
      try {
        this.device = device;
        this.sequenceId = 0;
        this.receiveBuffer.clear();
        this.pendingReads = [];
        this.usbReadErrors = 0;
        this.model = MODELS_BY_PRODUCT_ID[device.productId] ?? 'unknown';
        this.versionNumber = 0;
        this.recordingStatusCommand = COMMANDS.GET_RECORDING_STATUS;

        if (!device.opened) {
          await device.open();
        }
        await device.selectConfiguration(1);
        await device.claimInterface(INTERFACE_NUMBER);

        const info = await this.getDeviceInfo();
        // Old H1/H1E firmware has no card-info command and would time out
        const storage = this.getCapabilities().storage ? await this.getStorageInfo() : undefined;

        return {
          id: `${device.vendorId}-${device.productId}-${info.serialNumber}`,
          name: `HiDock ${MODEL_LABELS[this.model]}`,
          model: MODEL_LABELS[this.model],
          deviceModel: this.model,
          serialNumber: info.serialNumber,
          firmwareVersion: info.firmwareVersion,
          versionNumber: info.versionNumber,
          connected: true,
          storageInfo: storage,
        };
      } catch (error) {
        await this.disconnectDevice();
        throw error;
      } finally {
        this.connectingPromise = null;
      }
    })();

    return this.connectingPromise;
  }

  async disconnectDevice(): Promise<void> {
    if (this.device) {
      const device = this.device;
      this.device = null; // issueRead() must not re-arm during teardown
      try {
        await device.releaseInterface(INTERFACE_NUMBER);
      } catch {
        // may reject while a transferIn is pending; close() aborts it anyway
      }
      try {
        await device.close();
      } catch {
        // ignore cleanup errors
      }
      this.receiveBuffer.clear();
      this.pendingReads = [];
      this.blobCache.clear();
    }
  }

  /** Whether a USB device is a HiDock (for hot-plug events). */
  isHiDock(device: USBDevice): boolean {
    return device.vendorId === VENDOR_ID || device.vendorId === ALTERNATE_VENDOR_ID;
  }

  /**
   * The device was unplugged: forget it without touching the dead handle, so
   * pending operations fail fast and a replug can connect again. Returns true
   * when it was the connected device.
   */
  handleUnplug(device: USBDevice): boolean {
    const current = this.device;
    if (!current) return false;
    const same = device === current ||
      (device.serialNumber && device.serialNumber === current.serialNumber &&
        device.productId === current.productId);
    if (!same) return false;
    this.device = null;
    this.receiveBuffer.clear();
    this.pendingReads = [];
    return true;
  }

  async getDeviceInfo(): Promise<DeviceInfo> {
    const seqId = await this.sendCommand(COMMANDS.GET_DEVICE_INFO);
    const { body } = await this.receiveResponse(seqId);

    // jensen.js: [0..3] version (u32 BE, 0x00MMmmpp), [4..19] serial number (ASCII, NUL-padded)
    const versionNumber = body.length >= 4 ? readU32BE(body, 0) : 0;
    const firmwareVersion = `${body[1] ?? 0}.${body[2] ?? 0}.${body[3] ?? 0}`;
    const serialNumber = new TextDecoder()
      .decode(body.slice(4, 20).filter((b) => b > 0));

    this.versionNumber = versionNumber;
    return { serialNumber, firmwareVersion, versionNumber };
  }

  async getStorageInfo(): Promise<StorageInfo> {
    const seqId = await this.sendCommand(COMMANDS.GET_CARD_INFO);
    const { body } = await this.receiveResponse(seqId);

    console.log('[OpenHiNotes] GET_CARD_INFO raw:', body.length,
      Array.from(body.slice(0, Math.min(body.length, 64))).map(b => b.toString(16).padStart(2, '0')).join(' '));

    let freeMiB = 0;
    let capacityMiB = 0;
    let status = 0;

    if (body.length >= 12) {
      freeMiB = readU32BE(body, 0);
      capacityMiB = readU32BE(body, 4);
      status = readU32BE(body, 8);
    }

    console.log('[OpenHiNotes] Storage MiB: free=%d, capacity=%d, status=%d', freeMiB, capacityMiB, status);

    const totalSpace = capacityMiB * 1024 * 1024;
    const freeSpace = freeMiB * 1024 * 1024;
    const usedSpace = totalSpace - freeSpace;

    // Get real file count
    let fileCount = 0;
    try {
      const countSeq = await this.sendCommand(COMMANDS.GET_FILE_COUNT);
      const { body: countBody } = await this.receiveResponse(countSeq);
      if (countBody.length >= 4) {
        fileCount = readU32BE(countBody, 0);
      }
    } catch (e) {
      console.warn('[OpenHiNotes] Failed to get file count:', e);
    }

    return {
      totalSpace: totalSpace || 1,
      usedSpace: usedSpace || 0,
      freeSpace: Math.max(0, freeSpace),
      fileCount: fileCount || 0
    };
  }

  getFileList(onProgress?: (files: AudioRecording[]) => void): Promise<AudioRecording[]> {
    return this.exclusive(async () => {
      // Send index 0 as parameter to some firmware versions
      const body = new Uint8Array(4);
      writeU32BE(body, 0, 0);
      const seqId = await this.sendCommand(COMMANDS.GET_FILE_LIST, body);
      return this.receiveStreamingFileList(seqId, onProgress);
    });
  }

  downloadFile(
    fileName: string,
    fileSize: number,
    onProgress?: (percent: number) => void,
    fileVersion?: number,
  ): Promise<Blob> {
    return this.exclusive(() => this.streamFile(fileName, fileSize, onProgress, fileVersion));
  }

  private async streamFile(
    fileName: string,
    fileSize: number,
    onProgress?: (percent: number) => void,
    fileVersion?: number,
  ): Promise<Blob> {
    console.log('[OpenHiNotes] Starting stream download for %s (%d bytes)', fileName, fileSize);

    // Clear receive buffer before download to prevent stale data interference
    this.receiveBuffer.clear();

    // Try TRANSFER_FILE command first (cmd 5, body = filename only).
    // This is the protocol used by the reference desktop app (jensen.js)
    // and works more reliably with newer v5 firmware.
    const fileNameBytes = new TextEncoder().encode(fileName);
    let seqId: number;
    let streamCmd: number;
    let streamBody: Uint8Array;

    try {
      streamBody = fileNameBytes;
      seqId = await this.sendCommand(COMMANDS.TRANSFER_FILE, streamBody);
      streamCmd = COMMANDS.TRANSFER_FILE;
      console.log('[OpenHiNotes] Using TRANSFER_FILE (cmd 5) protocol');
    } catch {
      // Fall back to GET_FILE_BLOCK (cmd 13) with 4-byte size prefix
      streamBody = new Uint8Array(4 + fileNameBytes.length);
      writeU32BE(streamBody, 0, fileSize);
      streamBody.set(fileNameBytes, 4);
      seqId = await this.sendCommand(COMMANDS.GET_FILE_BLOCK, streamBody);
      streamCmd = COMMANDS.GET_FILE_BLOCK;
      console.log('[OpenHiNotes] Fallback to GET_FILE_BLOCK (cmd 13) protocol');
    }
    let commandSentAt = Date.now();
    let commandResent = false;

    const chunks: Uint8Array[] = [];
    let received = 0;
    const startTime = Date.now();
    let consecutiveTimeouts = 0;
    const maxConsecutiveTimeouts = 15; // x READ_TIMEOUT_MS of silence before aborting
    const READ_TIMEOUT_MS = 1000;
    // The device occasionally ignores the first transfer command (observed once
    // right after connecting: 15 s of silence at 0 bytes, then a manual retry
    // streamed the whole file). Re-send it ONCE if nothing at all arrived after
    // this delay. Never re-send once bytes have been received: the device has
    // no cancel command and overlapping streams would corrupt the file.
    const RESEND_AFTER_SILENCE_MS = 3000;
    let lastProgressLog = -1; // Track last logged progress percentage
    let lastProgressAt = 0;

    // Download loop:
    // 1. Keep STREAM_INFLIGHT_READS bulk IN transfers pending at all times so
    //    the device is never left waiting for the host between reads.
    // 2. Parse ALL available packets in a tight inner loop per read.
    while (received < fileSize && consecutiveTimeouts < maxConsecutiveTimeouts) {
      const got = await this.readToBuffer(STREAM_INFLIGHT_READS, READ_TIMEOUT_MS);

      if (got < 0) {
        // Timeout or USB error: no data for READ_TIMEOUT_MS
        consecutiveTimeouts++;
        if (received === 0 && !commandResent && Date.now() - commandSentAt >= RESEND_AFTER_SILENCE_MS) {
          console.warn('[OpenHiNotes] Download: no data %dms after cmd %d, re-sending once (%d reads pending)',
            Date.now() - commandSentAt, streamCmd, this.pendingReads.length);
          commandResent = true;
          seqId = await this.sendCommand(streamCmd, streamBody);
          commandSentAt = Date.now();
          consecutiveTimeouts = 0;
          continue;
        }
        if (consecutiveTimeouts % 5 === 0) {
          console.warn('[OpenHiNotes] Download: %ds without data at %d/%d bytes',
            consecutiveTimeouts, received, fileSize);
        }
        // Check if we're close enough to done
        if (received > 0 && received >= fileSize - 1024) {
          console.log('[OpenHiNotes] Close enough to expected size, finishing');
          break;
        }
        continue;
      }

      if (got === 0) continue; // zero-length packet: device alive, nothing to parse

      consecutiveTimeouts = 0;

      // Tight inner loop: parse ALL available packets from the buffer
      while (received < fileSize) {
        const msg = this.tryParsePacket(seqId, streamCmd);
        if (!msg) break; // No complete packet available yet

        if (msg.body.length === 0) {
          if (received > 0) {
            console.log('[OpenHiNotes] Empty packet at %d/%d — end of transfer', received, fileSize);
            break;
          }
          continue;
        }

        chunks.push(msg.body); // body is already a private copy (extractAndConsume)
        received += msg.body.length;

        // Log progress at every 10% milestone (not every chunk)
        const pct = Math.round((received / fileSize) * 100);
        const milestone = Math.floor(pct / 10) * 10;
        if (milestone > lastProgressLog) {
          lastProgressLog = milestone;
          const elapsed = ((Date.now() - startTime) / 1000).toFixed(1);
          const speed = (received / 1024 / ((Date.now() - startTime) / 1000)).toFixed(0);
          console.log('[OpenHiNotes] Download: %d%% (%d/%d bytes) — %ss elapsed, %s KB/s',
            pct, received, fileSize, elapsed, speed);
        }

        if (onProgress && fileSize > 0) {
          const now = Date.now();
          if (received >= fileSize || now - lastProgressAt >= PROGRESS_INTERVAL_MS) {
            lastProgressAt = now;
            onProgress(Math.min(100, pct));
          }
        }
      }
    }

    if (consecutiveTimeouts >= maxConsecutiveTimeouts) {
      console.error('[OpenHiNotes] No data for %ds, aborting', consecutiveTimeouts);
      throw new Error(`Download stalled at ${Math.round((received / fileSize) * 100)}% (${received}/${fileSize} bytes)`);
    }

    if (received === 0) {
      throw new Error('No data received from device');
    }

    const elapsed = Math.round((Date.now() - startTime) / 1000);
    console.log('[OpenHiNotes] Download complete: received %d/%d bytes in %ds', received, fileSize, elapsed);
    await this.drainStream('Download');

    // Detect the actual audio format from the first chunk
    const format = chunks.length > 0 ? detectAudioFormat(chunks[0]) : 'pcm';
    console.log('[OpenHiNotes] Detected audio format: %s (fileVersion=%d)', format, fileVersion ?? -1);

    if (format === 'wav') {
      // Already has a valid WAV header
      return new Blob(chunks, { type: 'audio/wav' });
    }

    if (format === 'ogg') {
      return new Blob(chunks, { type: 'audio/ogg' });
    }

    if (format === 'mpeg') {
      // MPEG Layer 1/2 audio — browser can play this natively
      return new Blob(chunks, { type: 'audio/mpeg' });
    }

    // Raw PCM: prepend a WAV header so the browser can decode it
    const wavHeader = createWavHeader(received, fileVersion ?? 1);
    return new Blob([wavHeader, ...chunks], { type: 'audio/wav' });
  }

  deleteFile(fileName: string): Promise<void> {
    return this.exclusive(async () => {
      const fileNameBytes = new TextEncoder().encode(fileName);
      const seqId = await this.sendCommand(COMMANDS.DELETE_FILE, fileNameBytes);
      const { body } = await this.receiveResponse(seqId, 10000, COMMANDS.DELETE_FILE);
      // jensen.js: body[0] = 0 success, 1 file does not exist, 2 failed
      const status = body.length > 0 ? body[0] : 0;
      if (status === 1) throw new Error(`Device says ${fileName} does not exist`);
      if (status === 2) throw new Error(`Device failed to delete ${fileName}`);
      if (status !== 0) console.warn('[OpenHiNotes] DELETE_FILE: unexpected status %d for %s', status, fileName);
    });
  }

  formatStorage(): Promise<void> {
    return this.exclusive(async () => {
      // jensen.js sends a fixed 1,2,3,4 confirmation body
      if (!this.getCapabilities().storage) throw new Error('Formatting needs a newer device firmware');
      const seqId = await this.sendCommand(COMMANDS.FORMAT_CARD, new Uint8Array([1, 2, 3, 4]));
      await this.receiveResponse(seqId, 60000);
    });
  }

  syncTime(): Promise<void> {
    return this.exclusive(async () => {
      // jensen.js: local time as 7 BCD bytes, YYYYMMDDHHMMSS
      const d = new Date();
      const p = (n: number) => String(n).padStart(2, '0');
      const digits = `${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}` +
        `${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}`;
      const body = new Uint8Array(7);
      for (let i = 0; i < 7; i++) {
        body[i] = (Number(digits[i * 2]) << 4) | Number(digits[i * 2 + 1]);
      }
      const seqId = await this.sendCommand(COMMANDS.SET_DEVICE_TIME, body);
      await this.receiveResponse(seqId);
    });
  }

  // ---- Device configuration (protocol from the official jensen.js) ----

  /** Which configuration features the connected model/firmware supports. */
  getCapabilities() {
    const v = this.versionNumber;
    const p1 = this.model === 'hidock-p1';
    const h1 = this.model === 'hidock-h1';
    const h1e = this.model === 'hidock-h1e';
    const bluetooth = p1 || this.model === 'hidock-p1:mini' || this.model === 'hidock-h1:lite';
    const settings = this.model !== 'unknown' && !((h1 || h1e) && v < H1_FW_SETTINGS);
    return {
      /** GET/SET_SETTINGS (all toggles below depend on it). */
      settings,
      autoRecord: settings,
      usbPopup: settings,
      notifyAboutRecording: (h1 && v >= H1_FW_SETTINGS) || (h1e && v >= H1E_FW_NOTIFY_RECORDING),
      bluetoothTone: (h1 && v >= H1_FW_BLUETOOTH_TONE) || (h1e && v >= H1E_FW_BLUETOOTH_TONE),
      recordOnVibe: p1 && v >= P1_FW_RECORD_ON_VIBE,
      recordingQuality: p1 && v >= P1_FW_RECORDING_QUALITY,
      /** Standard quality records 16 kbps Opus instead of 96 kbps. */
      opusStandardQuality: p1 && v >= P1_FW_OPUS_STANDARD,
      storage: !((h1 || h1e) && v < H1_FW_CARD_INFO),
      battery: p1,
      bluetooth,
      audioInput: bluetooth,
      /** Start/stop a recording from the app (the record key over USB). Seen
       *  working on a P1 (1.4.7); the H1E is known from the hidock-next-2
       *  reference. Other models stay off until someone has tried them. */
      recordingControl: p1 || h1e,
    };
  }

  getSettings(): Promise<DeviceSettings | null> {
    return this.exclusive(async () => {
      const body = await this.request(COMMANDS.GET_SETTINGS);
      if (!body) return null;
      const flag = (key: keyof DeviceSettings) => {
        const i = SETTING_INDEX[key];
        if (i >= body.length) return undefined;
        return key === 'bluetoothTone' ? body[i] !== 1 : body[i] === 1;
      };
      return {
        autoRecord: body[3] === 1,
        notifyAboutRecording: flag('notifyAboutRecording'),
        usbPopup: flag('usbPopup'),
        bluetoothTone: flag('bluetoothTone'),
        recordOnVibe: flag('recordOnVibe'),
      };
    });
  }

  /** SET_SETTINGS takes a sparse body: only the targeted byte is set, 1 = on, 2 = off. */
  setSetting(key: keyof DeviceSettings, enabled: boolean): Promise<void> {
    const index = SETTING_INDEX[key];
    const on = key === 'bluetoothTone' ? !enabled : enabled;
    const body = new Uint8Array(index + 1);
    body[index] = on ? 1 : 2;
    return this.exclusive(() => this.command(COMMANDS.SET_SETTINGS, body));
  }

  /**
   * What the device is recording right now: the running recording, null when
   * it is idle, undefined when the firmware does not say. A passive read; the
   * operation queue keeps it from interleaving with a transfer or a listing,
   * and a poller should skip its turn while isBusy().
   */
  getRecordingState(): Promise<RecordingState | null | undefined> {
    return this.exclusive(() => this.readRecordingState());
  }

  /**
   * Start or stop a recording on the device. The only command for it is the
   * record key, which toggles: so the state is read first, the key is sent
   * once and only if the device is not already in the wanted state, and the
   * new state is read back. Throws when the device does not follow; the key
   * is never sent a second time.
   */
  setRecording(wanted: boolean): Promise<RecordingState | null> {
    return this.exclusive(async () => {
      if (!this.getCapabilities().recordingControl) {
        throw new Error('Starting a recording from the app is not available on this device');
      }
      const before = await this.readRecordingState();
      if (before === undefined) throw new Error('The device does not report whether it is recording');
      if ((before !== null) === wanted) return before;

      const reply = await this.request(COMMANDS.SEND_KEY_CODE, new Uint8Array(KEY_TOGGLE_RECORDING));
      if (!reply) throw new Error('The device did not answer (this firmware may not support it)');
      if (reply.length > 0 && reply[0] !== 0) {
        throw new Error(`The device refused to ${wanted ? 'start' : 'stop'} the recording`);
      }

      const deadline = Date.now() + RECORDING_SWITCH_TIMEOUT_MS;
      while (Date.now() < deadline) {
        await new Promise((r) => setTimeout(r, RECORDING_SWITCH_POLL_MS));
        const now = await this.readRecordingState();
        if (now !== undefined && (now !== null) === wanted) return now;
      }
      throw new Error(wanted ? 'The recording did not start' : 'The recording did not stop');
    });
  }

  /** Recording state without taking the operation queue (callers hold it). */
  private async readRecordingState(): Promise<RecordingState | null | undefined> {
    if (this.recordingStatusCommand === COMMANDS.GET_RECORDING_STATUS) {
      const body = await this.request(COMMANDS.GET_RECORDING_STATUS);
      if (body) return body.length === 0 ? null : parseRecordingStatus(body);
      // No answer: older firmware. Command 18 gives the file name alone.
      this.recordingStatusCommand = COMMANDS.GET_RECORDING_FILE;
    }
    if (this.recordingStatusCommand === COMMANDS.GET_RECORDING_FILE) {
      const body = await this.request(COMMANDS.GET_RECORDING_FILE);
      if (!body) {
        this.recordingStatusCommand = 0;
        return undefined;
      }
      let fileName = '';
      for (const byte of body) {
        if (byte !== 0) fileName += String.fromCharCode(byte);
      }
      fileName = fileName.trim();
      return fileName ? { fileName, seconds: null, type: null } : null;
    }
    return undefined;
  }

  getRecordingQuality(): Promise<RecordingQuality | null> {
    return this.exclusive(async () => {
      const body = await this.request(COMMANDS.GET_RECORDING_QUALITY);
      if (!body || body.length < 4) return null;
      // 0 (Opus firmware) or 2 (older firmware) = standard, 1 = high
      return readU32BE(body, 0) === 1 ? 'high' : 'standard';
    });
  }

  setRecordingQuality(quality: RecordingQuality): Promise<void> {
    const value = quality === 'high' ? 1 : this.getCapabilities().opusStandardQuality ? 0 : 2;
    return this.exclusive(() => this.command(COMMANDS.SET_RECORDING_QUALITY, new Uint8Array([0, 0, 0, value])));
  }

  getAudioInput(): Promise<AudioInputSource | null> {
    return this.exclusive(async () => {
      const body = await this.request(COMMANDS.GET_AUDIO_INPUT_DEV);
      if (!body || body.length < 4) return null;
      return readU32BE(body, 0) === 0 ? 'bluetooth' : 'device';
    });
  }

  setAudioInput(source: AudioInputSource): Promise<void> {
    const body = new Uint8Array([0, 0, 0, source === 'bluetooth' ? 0 : 1]);
    return this.exclusive(() => this.command(COMMANDS.SET_AUDIO_INPUT_DEV, body));
  }

  getBatteryStatus(): Promise<BatteryStatus | null> {
    return this.exclusive(async () => {
      const body = await this.request(COMMANDS.GET_BATTERY_STATUS);
      if (!body || body.length < 2) return null;
      return {
        state: body[0] === 0 ? 'idle' : body[0] === 1 ? 'charging' : 'full',
        percent: body[1],
      };
    });
  }

  getBluetoothStatus(): Promise<BluetoothStatus | null> {
    return this.exclusive(async () => {
      const body = await this.request(COMMANDS.BLUETOOTH_STATUS);
      if (!body) return null;
      if (body.length === 0 || body[0] === 1) return { state: 'disconnected' };
      if (body[0] === 2) return { state: 'scanning' };
      if (body[0] === 3) return { state: 'connecting' };
      // [0] state, [1..2] name length, name, MAC (6), a2dp, hfp, avrcp, battery (0-255)
      const nameLen = readU16BE(body, 1);
      let o = 3;
      const name = new TextDecoder().decode(body.slice(o, o + nameLen));
      o += nameLen;
      const mac = formatMac(body.slice(o, o + 6));
      o += 6;
      return {
        state: 'connected',
        device: { name, mac },
        battery: o + 3 < body.length ? Math.round((body[o + 3] / 255) * 100) : undefined,
      };
    });
  }

  /** Start a device-side scan; collect results with getBluetoothScanResults(). */
  startBluetoothScan(seconds = 10): Promise<void> {
    return this.exclusive(() => this.command(COMMANDS.BT_SCAN, new Uint8Array([1, seconds & 0xff])));
  }

  stopBluetoothScan(): Promise<void> {
    return this.exclusive(() => this.command(COMMANDS.BT_SCAN, new Uint8Array([0, 0])));
  }

  getBluetoothScanResults(): Promise<BluetoothDevice[]> {
    return this.exclusive(async () => {
      const body = await this.request(COMMANDS.BT_DEV_LIST);
      // Per device after the name and MAC: RSSI (1) + class of device (3)
      return body ? parseBluetoothList(body, 4).map(({ device, extra }) => {
        const cod = (extra[1] << 16) | (extra[2] << 8) | extra[3];
        return { ...device, rssi: (extra[0] << 24) >> 24, audio: ((cod & 0x1f00) >> 8) === 4 };
      }) : [];
    });
  }

  getPairedBluetoothDevices(): Promise<BluetoothDevice[]> {
    return this.exclusive(async () => {
      const body = await this.request(COMMANDS.BT_GET_PAIRED_DEV_LIST);
      // Per device after the name and MAC: pairing sequence (1). Empty slots are 'U'-filled.
      return body
        ? parseBluetoothList(body, 1).map(({ device }) => device).filter((d) => !/^U+$/.test(d.name))
        : [];
    });
  }

  connectBluetoothDevice(mac: string): Promise<void> {
    return this.exclusive(() => this.command(COMMANDS.BLUETOOTH_CMD, new Uint8Array([0, ...parseMac(mac)])));
  }

  disconnectBluetoothDevice(): Promise<void> {
    return this.exclusive(() => this.command(COMMANDS.BLUETOOTH_CMD, new Uint8Array([1])));
  }

  clearPairedBluetoothDevices(): Promise<void> {
    return this.exclusive(() => this.command(COMMANDS.BT_REMOVE_PAIRED_DEV, new Uint8Array([0])));
  }

  /** Send a short command and return the reply body, or null when the firmware does not answer. */
  private async request(commandId: number, body?: Uint8Array): Promise<Uint8Array | null> {
    const seqId = await this.sendCommand(commandId, body);
    try {
      return (await this.receiveResponse(seqId, SETTINGS_TIMEOUT_MS, commandId)).body;
    } catch (e) {
      console.warn('[OpenHiNotes] Command %d not answered:', commandId, e);
      return null;
    }
  }

  /** Send a command answered with a status byte (0 = success). */
  private async command(commandId: number, body?: Uint8Array): Promise<void> {
    const reply = await this.request(commandId, body);
    if (!reply) throw new Error('Device did not answer (firmware may not support this setting)');
    if (reply.length > 0 && reply[0] !== 0) throw new Error('Device rejected the change');
  }

  getDeviceName(): string | null {
    return this.device?.productName ?? null;
  }

  isConnected(): boolean {
    return this.device !== null;
  }

  /** Return a previously downloaded blob from cache, or undefined. */
  getCachedBlob(fileName: string): Blob | undefined {
    return this.blobCache.get(fileName);
  }

  /** Store a downloaded blob in the cache. */
  setCachedBlob(fileName: string, blob: Blob): void {
    this.blobCache.set(fileName, blob);
  }

  // ---- Protocol internals ----

  private async sendCommand(commandId: number, body?: Uint8Array): Promise<number> {
    if (!this.device) throw new Error('Device not connected');

    this.sequenceId = (this.sequenceId + 1) & 0xffffffff;
    const seqId = this.sequenceId;

    const bodyLen = body?.length ?? 0;
    const packet = new Uint8Array(12 + bodyLen);

    packet[0] = 0x12;
    packet[1] = 0x34;
    writeU16BE(packet, 2, commandId);
    writeU32BE(packet, 4, seqId);
    writeU32BE(packet, 8, bodyLen);

    if (body) packet.set(body, 12);

    // Nothing received before the command can be its response. A stale partial
    // packet left by a previous stream would otherwise swallow the reply
    // (tryParsePacket waits forever for the rest of a truncated body).
    if (this.receiveBuffer.length > 0) {
      console.debug('[OpenHiNotes] Dropping %d stale byte(s) before cmd %d', this.receiveBuffer.length, commandId);
      this.receiveBuffer.clear();
    }

    await this.device.transferOut(ENDPOINT_OUT, packet);
    return seqId;
  }

  /**
   * After a stream: keep reading until the device has been silent for
   * STREAM_DRAIN_SILENCE_MS (bounded by STREAM_DRAIN_MAX_MS), then drop
   * whatever trailing bytes arrived. Ensures the device is idle before the
   * next command and that no truncated packet lingers in the buffer.
   */
  private async drainStream(label: string): Promise<void> {
    const before = this.receiveBuffer.length;
    let extra = 0;
    const start = Date.now();
    while (Date.now() - start < STREAM_DRAIN_MAX_MS) {
      const got = await this.readToBuffer(1, STREAM_DRAIN_SILENCE_MS);
      if (got < 0) break;
      extra += got;
    }
    if (before + extra > 0) {
      console.debug('[OpenHiNotes] %s: discarded %d leftover + %d trailing byte(s) in %dms',
        label, before, extra, Date.now() - start);
    }
    this.receiveBuffer.clear();
  }

  /**
   * Issue one bulk IN transfer. Resolves with a private copy of the data
   * (possibly empty for a zero-length packet), or null on USB error.
   */
  private issueRead(): Promise<Uint8Array | null> {
    const device = this.device;
    if (!device) return Promise.resolve(null);
    return device.transferIn(ENDPOINT_IN, USB_READ_SIZE).then(
      (result: USBInTransferResult) => {
        if (result.status === 'ok' && result.data && result.data.byteLength > 0) {
          // Copy out: the underlying buffer may be reused by WebUSB
          return new Uint8Array(
            result.data.buffer.slice(
              result.data.byteOffset,
              result.data.byteOffset + result.data.byteLength,
            ),
          );
        }
        if (result.status !== 'ok') this.noteReadError(`status=${result.status}`);
        return result.status === 'ok' ? new Uint8Array(0) : null;
      },
      (err: unknown) => {
        // InvalidStateError (disconnect), AbortError (close), NetworkError (stall), ...
        this.noteReadError(err instanceof Error ? `${err.name}: ${err.message}` : String(err));
        return null;
      },
    );
  }

  private noteReadError(detail: string): void {
    this.usbReadErrors++;
    const now = Date.now();
    if (now - this.lastUsbReadErrorLogAt > 1000) {
      this.lastUsbReadErrorLogAt = now;
      console.warn('[OpenHiNotes] USB read failed (#%d): %s', this.usbReadErrors, detail);
    }
  }

  /**
   * Read raw USB data into the receive buffer.
   *
   * Keeps `inflight` transfers pending (issuing new ones as needed) and awaits
   * the oldest. A read that times out stays queued and is awaited again on the
   * next call, so no data is ever dropped (WebUSB cannot cancel a transferIn).
   *
   * Returns the number of bytes appended (0 for a zero-length packet), or -1
   * on timeout / USB error.
   */
  private async readToBuffer(inflight = 1, timeoutMs = 2000): Promise<number> {
    // Unplugged mid-operation: fail now instead of waiting for every timeout
    if (!this.device) throw new Error('Device disconnected');

    while (this.pendingReads.length < inflight) {
      this.pendingReads.push(this.issueRead());
    }
    const head = this.pendingReads[0];

    let timer: ReturnType<typeof setTimeout> | undefined;
    const timeout = new Promise<'timeout'>((resolve) => {
      timer = setTimeout(() => resolve('timeout'), timeoutMs);
    });

    const outcome = await Promise.race([head, timeout]);
    clearTimeout(timer);

    if (outcome === 'timeout') return -1; // leave `head` queued

    // `head` settled: dequeue it (it is still at index 0 unless a reset happened)
    if (this.pendingReads[0] === head) this.pendingReads.shift();

    if (outcome === null) return -1;
    if (outcome.length > 0) this.receiveBuffer.append(outcome);
    return outcome.length;
  }

  private async receiveResponse(
    expectedSeqId: number,
    timeout = 10000,
    expectedCommandId?: number
  ): Promise<{ commandId: number; body: Uint8Array }> {
    if (!this.device) throw new Error('Device not connected');

    const deadline = Date.now() + timeout;
    const errorsBefore = this.usbReadErrors;

    while (Date.now() < deadline) {
      // Check buffer first before reading more data
      const pkt = this.tryParsePacket(expectedSeqId, expectedCommandId);
      if (pkt) {
        return pkt;
      }

      const remaining = deadline - Date.now();
      if (remaining <= 0) break;
      const got = await this.readToBuffer(1, Math.min(1000, remaining));
      if (got < 0) {
        // Small delay to prevent busy-waiting on a hard USB error
        await new Promise((r) => setTimeout(r, 20));
      }
    }
    const buf = this.receiveBuffer;
    const head = Array.from({ length: Math.min(16, buf.length) }, (_, i) => buf.byteAt(i).toString(16).padStart(2, '0')).join(' ');
    console.warn('[OpenHiNotes] Response timeout: seq=%d cmd=%s, %d byte(s) buffered [%s], %d read(s) pending, %d USB read error(s) during wait',
      expectedSeqId, expectedCommandId ?? '?', buf.length, head, this.pendingReads.length, this.usbReadErrors - errorsBefore);
    throw new Error(`Timeout waiting for resp (seq ${expectedSeqId}, cmd ${expectedCommandId ?? '?'})`);
  }

  private tryParsePacket(
    expectedSeqId: number,
    expectedCommandId?: number
  ): { commandId: number; body: Uint8Array } | null {
    const buf = this.receiveBuffer;

    while (buf.length >= 12) {
      // Find sync marker 0x12 0x34
      if (buf.byteAt(0) !== 0x12 || buf.byteAt(1) !== 0x34) {
        buf.consume(1);
        continue;
      }

      const commandId = (buf.byteAt(2) << 8) | buf.byteAt(3);
      const seqId =
        ((buf.byteAt(4) << 24) | (buf.byteAt(5) << 16) |
         (buf.byteAt(6) << 8)  |  buf.byteAt(7)) >>> 0;
      const lengthField =
        ((buf.byteAt(8) << 24) | (buf.byteAt(9) << 16) |
         (buf.byteAt(10) << 8) |  buf.byteAt(11)) >>> 0;

      const checksumLen = (lengthField >>> 24) & 0xff;
      const bodyLen = lengthField & 0x00ffffff;
      const totalLen = 12 + bodyLen + checksumLen;

      if (buf.length < totalLen) return null; // incomplete packet

      // Extract body and consume the packet atomically
      const body = buf.extractAndConsume(12, 12 + bodyLen, totalLen);

      // Only log non-streaming packets to avoid flooding console during downloads
      if (bodyLen < 100 || commandId === COMMANDS.GET_DEVICE_INFO || commandId === COMMANDS.GET_CARD_INFO) {
        console.debug('[OpenHiNotes] RECV pkt: cmd=%d, seq=%d, len=%d', commandId, seqId, bodyLen);
      }

      // Match logic: accept exact seqId match OR command match for streaming
      const isFileTransferCmd = (
        commandId === COMMANDS.TRANSFER_FILE || commandId === COMMANDS.GET_FILE_BLOCK
      );
      const expectedIsFileTransfer = (
        expectedCommandId === COMMANDS.TRANSFER_FILE || expectedCommandId === COMMANDS.GET_FILE_BLOCK
      );
      const isCmdMatch = expectedCommandId !== undefined && (
        commandId === expectedCommandId ||
        (expectedIsFileTransfer && isFileTransferCmd)
      );

      if (seqId === expectedSeqId || isCmdMatch) {
        return { commandId, body };
      }

      console.log('[OpenHiNotes] Discarding non-matching packet: cmd=%d, seq=%d (expected seq=%d, cmd=%s)',
          commandId, seqId, expectedSeqId, expectedCommandId);
    }
    return null;
  }

  private async receiveStreamingFileList(
    seqId: number,
    onProgress?: (files: AudioRecording[]) => void
  ): Promise<AudioRecording[]> {
    const recordings: AudioRecording[] = [];
    let isHeaderProcessed = false;
    let fileDataBuffer = new Uint8Array(0);

    let totalOnDevice = 0;

    // Timeout after 15 seconds if no files received
    const deadline = Date.now() + 15000;

    while (Date.now() < deadline) {
      try {
        const { body } = await this.receiveResponse(seqId, 2000, COMMANDS.GET_FILE_LIST);

        if (body.length > 0) {
          // Accumulate into buffer to handle records splitting across packets
          const combined = new Uint8Array(fileDataBuffer.length + body.length);
          combined.set(fileDataBuffer);
          combined.set(body, fileDataBuffer.length);
          fileDataBuffer = combined;

          let offset = 0;

          // Check for 6-byte header: FF FF totalFiles(4)
          if (!isHeaderProcessed && fileDataBuffer.length >= 6 && fileDataBuffer[0] === 0xff && fileDataBuffer[1] === 0xff) {
            totalOnDevice = readU32BE(fileDataBuffer, 2);
            console.log('[OpenHiNotes] Device reports total files:', totalOnDevice);
            offset = 6;
            isHeaderProcessed = true;
          }

          const currentBatch: AudioRecording[] = [];
          while (offset < fileDataBuffer.length) {
            const result = parseFileRecord(fileDataBuffer, offset, recordings.length === 0);
            if (!result) break; // Incomplete record, wait for more packets

            recordings.push(result.recording);
            currentBatch.push(result.recording);
            offset += result.bytesRead;
          }

          // Discard processed data
          if (offset > 0) {
            fileDataBuffer = fileDataBuffer.slice(offset);
          }

          if (currentBatch.length > 0 && onProgress) {
            onProgress([...currentBatch]);
          }

          // If we've reached the target count, we're done!
          if (totalOnDevice > 0 && recordings.length >= totalOnDevice) {
            console.log('[OpenHiNotes] Fetch complete: reached target of %d files', totalOnDevice);
            break;
          }
        } else {
           // Body length 0 often means finished
           if (recordings.length > 0) break;
        }
      } catch (error) {
        if (recordings.length > 0) break; // If we have some, assume done
        throw error;
      }
    }

    await this.drainStream('File list');

    if (fileDataBuffer.length > 0) {
      console.warn('[OpenHiNotes] Unparsed file data remaining (%d bytes):', fileDataBuffer.length,
        Array.from(fileDataBuffer.slice(0, 40)).map(b => (b as number).toString(16).padStart(2, '0')).join(' '));
    }

    // Sort by date, newest first
    recordings.sort((a, b) => b.dateCreated.getTime() - a.dateCreated.getTime());
    return recordings;
  }
}

// ---- Several HiDocks at once ----
//
// Each HiDock that is plugged in has its own DeviceService: its own USB
// handle, receive buffer and command queue, so two devices never share a
// conversation. Most of the app works with one device at a time, the one it
// shows: `deviceService` forwards to that one. `recorderService` forwards to
// the device whose recording can be started and stopped from here, which
// need not be the one shown (a P1 next to an H1).

function sameUsbDevice(a: USBDevice, b: USBDevice): boolean {
  return a === b || (!!a.serialNumber && a.serialNumber === b.serialNumber && a.productId === b.productId);
}

class DeviceManager {
  /** Open connections, by HiDockDevice.id, in the order they were made. */
  private connections = new Map<string, { service: DeviceService; usb: USBDevice; info: HiDockDevice }>();
  private connecting: { usb: USBDevice; attempt: Promise<HiDockDevice> }[] = [];
  private shown: string | null = null;
  /** Answers "not connected" while no HiDock is. */
  private readonly idle = new DeviceService();

  private entryOf(usb: USBDevice) {
    for (const [id, c] of this.connections) if (sameUsbDevice(c.usb, usb)) return { id, ...c };
    return null;
  }

  /** Whether this USB device is connected, or being connected. */
  has(usb: USBDevice): boolean {
    return !!this.entryOf(usb) || this.connecting.some((c) => sameUsbDevice(c.usb, usb));
  }

  /** Connect one more HiDock. A device that is already connected keeps its connection. */
  connect(usb: USBDevice): Promise<HiDockDevice> {
    const existing = this.entryOf(usb);
    if (existing && existing.service.isConnected()) return Promise.resolve(existing.info);
    const pending = this.connecting.find((c) => sameUsbDevice(c.usb, usb));
    if (pending) return pending.attempt;
    const attempt = (async () => {
      try {
        const service = new DeviceService();
        const info = await service.connectDevice(usb);
        this.connections.set(info.id, { service, usb, info });
        if (!this.shown || !this.connections.has(this.shown)) this.shown = info.id;
        return info;
      } finally {
        this.connecting = this.connecting.filter((c) => c.usb !== usb);
      }
    })();
    this.connecting.push({ usb, attempt });
    return attempt;
  }

  private forget(id: string): void {
    this.connections.delete(id);
    if (this.shown === id) this.shown = this.connections.keys().next().value ?? null;
  }

  /** A USB device was unplugged. Returns the id it was connected under, or null when it was not ours. */
  handleUnplug(usb: USBDevice): string | null {
    for (const [id, c] of this.connections) {
      if (c.service.handleUnplug(usb)) {
        this.forget(id);
        return id;
      }
    }
    return null;
  }

  /** Close the connection to one HiDock; the others stay as they are. */
  async disconnect(id: string): Promise<void> {
    const connection = this.connections.get(id);
    if (!connection) return;
    this.forget(id);
    await connection.service.disconnectDevice();
  }

  /** Make another connected HiDock the one the app shows. False when it is not connected. */
  show(id: string): boolean {
    if (!this.connections.has(id)) return false;
    this.shown = id;
    return true;
  }

  shownId(): string | null {
    return this.shown;
  }

  ids(): string[] {
    return [...this.connections.keys()];
  }

  usbOf(id: string): USBDevice | null {
    return this.connections.get(id)?.usb ?? null;
  }

  /** The connection to one HiDock, null when it is not connected. */
  service(id: string): DeviceService | null {
    return this.connections.get(id)?.service ?? null;
  }

  /** The connection the app shows (one that answers "not connected" when there is none). */
  current(): DeviceService {
    return (this.shown && this.connections.get(this.shown)?.service) || this.idle;
  }

  /**
   * The HiDock that can be told to record: the one shown when it can,
   * otherwise the first connected one that can. Falls back to the one shown.
   */
  recorder(): { id: string | null; service: DeviceService } {
    const order = [...(this.shown ? [this.shown] : []), ...this.connections.keys()];
    for (const id of order) {
      const service = this.connections.get(id)?.service;
      if (service && service.isConnected() && service.getCapabilities().recordingControl) return { id, service };
    }
    return { id: this.shown, service: this.current() };
  }
}

export const deviceManager = new DeviceManager();

/**
 * A DeviceService that forwards every call to whichever connection `target`
 * names at that moment. Opening and closing a connection go through the
 * manager, so that a caller written for a single device still leaves the
 * other devices alone.
 */
function forwardTo(target: () => DeviceService): DeviceService {
  return new Proxy({} as DeviceService, {
    get(_, prop) {
      if (prop === 'connectDevice') return (usb: USBDevice) => deviceManager.connect(usb);
      if (prop === 'handleUnplug') return (usb: USBDevice) => deviceManager.handleUnplug(usb) !== null;
      if (prop === 'disconnectDevice') {
        return async () => {
          const id = deviceManager.shownId();
          if (id) await deviceManager.disconnect(id);
        };
      }
      const service = target();
      const value = Reflect.get(service, prop, service);
      return typeof value === 'function' ? value.bind(service) : value;
    },
  });
}

/** The HiDock the app shows. */
export const deviceService = forwardTo(() => deviceManager.current());
/** The HiDock that can be told to record (see DeviceManager.recorder). */
export const recorderService = forwardTo(() => deviceManager.recorder().service);
