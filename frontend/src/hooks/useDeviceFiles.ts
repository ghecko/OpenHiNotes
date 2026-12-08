import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useAppStore } from '@/store/useAppStore';
import { useAuthStore } from '@/store/useAuthStore';
import { devicesApi } from '@/api/devices';
import { deviceManager, deviceService } from '@/services/deviceService';
import { AudioRecording, HiDockDevice } from '@/types';
import {
  AudioLocation, AudioLocationContext, deviceKey, heldByOtherDevice, locateAudio,
} from '@/utils/audioLocation';

/** The file list of each connected HiDock, undefined where it was not read yet. */
function connectedLists(): [HiDockDevice, AudioRecording[] | undefined][] {
  const s = useAppStore.getState();
  return s.devices.map((d) => [
    d,
    d.id === s.device?.id
      ? (s.recordingsDeviceSerial === deviceKey(d) ? s.recordings : undefined)
      : s.recordingsByDevice[deviceKey(d)],
  ]);
}

export interface RecordingHolder {
  deviceId: string;
  recording: AudioRecording;
}

/** Which connected HiDock holds `fileName`, going by the lists read so far. */
export function holderOf(fileName: string): RecordingHolder | null {
  for (const [device, list] of connectedLists()) {
    const recording = list?.find((r) => r.fileName === fileName);
    if (recording) return { deviceId: device.id, recording };
  }
  return null;
}

/** A device's list is read once at a time: whoever asks meanwhile gets the same read. */
const listReads = new Map<string, Promise<AudioRecording[]>>();

/** Read the file list of a connected HiDock over its own connection, and keep it. */
export function readDeviceList(deviceId: string): Promise<AudioRecording[]> {
  const running = listReads.get(deviceId);
  if (running) return running;
  const service = deviceManager.service(deviceId);
  if (!service || !service.isConnected()) return Promise.reject(new Error('This HiDock is not connected'));
  const read = service.getFileList()
    .then((recordings) => {
      useAppStore.getState().setDeviceRecordings(deviceId, recordings);
      return recordings;
    })
    .finally(() => { listReads.delete(deviceId); });
  listReads.set(deviceId, read);
  return read;
}

/**
 * Which connected HiDock holds `fileName`: every one of them is looked at,
 * and the lists that were not read yet are read from their device.
 */
export async function findOnConnectedDevices(fileName: string): Promise<RecordingHolder | null> {
  const known = holderOf(fileName);
  if (known) return known;
  for (const [device, list] of connectedLists()) {
    if (list) continue;
    try {
      const recording = (await readDeviceList(device.id)).find((r) => r.fileName === fileName);
      if (recording) return { deviceId: device.id, recording };
    } catch (err) {
      console.warn('[OpenHiNotes] Could not list the files of a device:', err);
    }
  }
  return null;
}

export type HolderLookup = 'idle' | 'checking' | 'found' | 'not_found';

const LIST_TRIES = 3;
const LIST_RETRY_MS = 3000;

/**
 * Which connected HiDock holds `fileName`, kept right for as long as the page
 * is open: it follows the devices plugged in and out, the one shown, and every
 * list read (here or elsewhere). The lists not read yet are read from here.
 * `fileName` null: nothing to look for.
 */
export function useRecordingHolder(fileName: string | null | undefined): {
  holder: RecordingHolder | null;
  state: HolderLookup;
  /** Connected devices that did not give their list: the file may be on one of them */
  unreadable: string[];
} {
  const devices = useAppStore((s) => s.devices);
  const shownId = useAppStore((s) => s.device?.id ?? null);
  const recordings = useAppStore((s) => s.recordings);
  const listSerial = useAppStore((s) => s.recordingsDeviceSerial);
  const otherLists = useAppStore((s) => s.recordingsByDevice);
  // Devices whose list could not be read, however often it was tried
  const [unreadable, setUnreadable] = useState<string[]>([]);

  const { holder, unread } = useMemo(() => {
    const holders: RecordingHolder[] = [];
    const notRead: string[] = [];
    for (const d of fileName ? devices : []) {
      const list: AudioRecording[] | undefined = d.id === shownId
        ? (listSerial === deviceKey(d) ? recordings : undefined)
        : otherLists[deviceKey(d)];
      if (!list) {
        notRead.push(d.id);
        continue;
      }
      const recording = list.find((r) => r.fileName === fileName);
      if (recording) holders.push({ deviceId: d.id, recording });
    }
    return { holder: holders[0] ?? null, unread: notRead };
  }, [fileName, devices, shownId, recordings, listSerial, otherLists]);

  // A device plugged in again, or shown: its list gets another chance
  const connectedIds = devices.map((d) => d.id).join(',');
  useEffect(() => setUnreadable([]), [connectedIds, shownId]);

  const pending = holder ? [] : unread.filter((id) => !unreadable.includes(id));
  const pendingIds = pending.join(',');
  useEffect(() => {
    if (!pendingIds) return;
    let cancelled = false;
    const timers: ReturnType<typeof setTimeout>[] = [];
    for (const id of pendingIds.split(',')) {
      const attempt = (triesLeft: number) => {
        if (cancelled) return;
        readDeviceList(id).catch((err) => {
          if (cancelled) return;
          if (triesLeft > 1) {
            timers.push(setTimeout(() => attempt(triesLeft - 1), LIST_RETRY_MS));
            return;
          }
          console.warn('[OpenHiNotes] Could not list the files of a device:', err);
          setUnreadable((ids) => (ids.includes(id) ? ids : [...ids, id]));
        });
      };
      attempt(LIST_TRIES);
    }
    return () => {
      cancelled = true;
      timers.forEach(clearTimeout);
    };
  }, [pendingIds]);

  const state: HolderLookup = !fileName || devices.length === 0
    ? 'idle'
    : holder ? 'found' : pending.length > 0 ? 'checking' : 'not_found';
  return { holder, state, unreadable: holder ? [] : unread.filter((id) => unreadable.includes(id)) };
}

/**
 * Keep the server's device registry in step with what the connected HiDock
 * holds: load the known devices once signed in, and report every file list
 * read from a device (which also lets the server match older transcriptions
 * to it). Mount a single time, in App.
 */
export function useDeviceFileSync() {
  const isAuthenticated = useAuthStore((s) => s.isAuthenticated);
  const recordings = useAppStore((s) => s.recordings);
  const listSerial = useAppStore((s) => s.recordingsDeviceSerial);
  const setKnownDevices = useAppStore((s) => s.setKnownDevices);
  const connected = useAppStore((s) => s.device?.connected ?? false);
  const connectedKey = useAppStore((s) => (s.device ? deviceKey(s.device) : null));

  // Read the file list once per connection, on whatever page the user is, so
  // device badges and the registry do not depend on a visit to Recordings.
  // That page lists the device itself on mount: wait, and step aside if a
  // listing is running or done.
  useEffect(() => {
    if (!isAuthenticated || !connected || !connectedKey) return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout>;
    const attempt = (retriesLeft: number) => {
      if (cancelled || !deviceService.isConnected()) return;
      const state = useAppStore.getState();
      if (state.recordingsDeviceSerial === connectedKey) return;
      if (deviceService.isBusy()) {
        if (retriesLeft > 0) timer = setTimeout(() => attempt(retriesLeft - 1), 4000);
        return;
      }
      deviceService.getFileList()
        .then((recs) => {
          const now = useAppStore.getState();
          if (!cancelled && now.device && deviceKey(now.device) === connectedKey) now.setRecordings(recs);
        })
        .catch((err) => console.warn('[OpenHiNotes] Could not list device files:', err));
    };
    timer = setTimeout(() => attempt(3), 1500);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [isAuthenticated, connected, connectedKey]);

  // The other HiDocks that are connected: their lists too, each over its own
  // connection, so that a recording is found wherever it is and the registry
  // knows what every device holds. Read again when a list is dropped (a
  // recording was made on that device).
  const others = useAppStore((s) => s.devices.filter((d) => d.id !== s.device?.id).map((d) => d.id).join(','));
  const listed = useAppStore((s) => Object.keys(s.recordingsByDevice).sort().join(','));
  useEffect(() => {
    if (!isAuthenticated || !others) return;
    let cancelled = false;
    const timers: ReturnType<typeof setTimeout>[] = [];
    for (const id of others.split(',')) {
      const attempt = (retriesLeft: number) => {
        if (cancelled) return;
        const state = useAppStore.getState();
        const other = state.devices.find((d) => d.id === id);
        const service = deviceManager.service(id);
        if (!other || other.id === state.device?.id || !service || !service.isConnected()) return;
        const key = deviceKey(other);
        if (key in state.recordingsByDevice) return;
        if (service.isBusy()) {
          if (retriesLeft > 0) timers.push(setTimeout(() => attempt(retriesLeft - 1), 4000));
          return;
        }
        readDeviceList(id)
          .catch((err) => console.warn('[OpenHiNotes] Could not list the files of the other device:', err));
      };
      timers.push(setTimeout(() => attempt(3), 2500));
    }
    return () => {
      cancelled = true;
      timers.forEach(clearTimeout);
    };
  }, [isAuthenticated, others, listed]);

  // Whatever read the list of another connected HiDock (the effect above, or
  // a page that needed it at once), the registry is told what it holds
  const otherLists = useAppStore((s) => s.recordingsByDevice);
  const reported = useRef(new Map<string, AudioRecording[]>());
  useEffect(() => {
    if (!isAuthenticated) return;
    const state = useAppStore.getState();
    for (const other of state.devices) {
      const key = deviceKey(other);
      const list = otherLists[key];
      if (other.id === state.device?.id || !list || reported.current.get(key) === list) continue;
      reported.current.set(key, list);
      devicesApi.reportFiles(key, other.deviceModel, list.map((r) => r.fileName))
        .then((res) => setKnownDevices(res.devices))
        .catch((err) => console.warn('[OpenHiNotes] Could not report device files:', err));
    }
  }, [isAuthenticated, otherLists, setKnownDevices]);

  useEffect(() => {
    if (!isAuthenticated) return;
    devicesApi.list().then(setKnownDevices).catch((err) => {
      console.warn('[OpenHiNotes] Could not load known devices:', err);
    });
  }, [isAuthenticated, setKnownDevices]);

  useEffect(() => {
    if (!isAuthenticated || !listSerial) return;
    const device = useAppStore.getState().device;
    // The list must belong to the device that is connected right now
    if (!device || deviceKey(device) !== listSerial) return;
    const names = recordings.map((r) => r.fileName);
    let cancelled = false;
    const timer = setTimeout(() => {
      devicesApi.reportFiles(listSerial, device.deviceModel, names)
        .then((res) => { if (!cancelled) setKnownDevices(res.devices); })
        .catch((err) => console.warn('[OpenHiNotes] Could not report device files:', err));
    }, 400);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [isAuthenticated, recordings, listSerial, setKnownDevices]);
}

/** Locate the source recording of a transcription among the user's HiDocks. */
export function useAudioLocator() {
  const recordings = useAppStore((s) => s.recordings);
  const listSerial = useAppStore((s) => s.recordingsDeviceSerial);
  const known = useAppStore((s) => s.knownDevices);
  const devices = useAppStore((s) => s.devices);
  const shownId = useAppStore((s) => s.device?.id ?? null);
  const otherLists = useAppStore((s) => s.recordingsByDevice);
  const ctx = useMemo<AudioLocationContext>(() => ({
    listSerial,
    fileNames: new Set(recordings.map((r) => r.fileName)),
    known,
    knownFiles: new Map(known.map((d) => [d.serial, new Set(d.file_names)])),
    // What the other connected HiDocks hold, where their list was read
    connected: new Map(devices
      .filter((d) => d.id !== shownId && otherLists[deviceKey(d)])
      .map((d) => [deviceKey(d), new Set(otherLists[deviceKey(d)].map((r) => r.fileName))])),
  }), [recordings, listSerial, known, devices, shownId, otherLists]);

  const locate = useCallback(
    (t: Parameters<typeof locateAudio>[0]): AudioLocation => locateAudio(t, ctx),
    [ctx],
  );
  const heldElsewhere = useCallback((fileName: string) => heldByOtherDevice(fileName, ctx), [ctx]);

  return { locate, heldElsewhere, listLoaded: listSerial !== null };
}
