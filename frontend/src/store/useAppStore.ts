import { create } from 'zustand';
import { persist } from 'zustand/middleware';
import {
  HiDockDevice,
  AudioRecording,
  Transcription,
  SummaryTemplate,
  KnownDevice,
  RecordingState,
} from '@/types';
import { deviceKey } from '@/utils/audioLocation';

interface AppState {
  device: HiDockDevice | null;
  /** Every HiDock connected right now. `device` is the one the app shows. */
  devices: HiDockDevice[];
  /** File lists of connected HiDocks that are not shown, to come back to them at once. */
  recordingsByDevice: Record<string, AudioRecording[]>;
  recordings: AudioRecording[];
  /** Key of the device `recordings` was read from; null until a list is loaded. */
  recordingsDeviceSerial: string | null;
  /** The user's HiDocks and the files each held when last connected (server registry). */
  knownDevices: KnownDevice[];
  /** What the connected device is recording right now (null when idle or unknown).
   *  startedAt (ms, this computer's clock) is when that recording began, null when
   *  the firmware does not report elapsed time. */
  recording: (RecordingState & { startedAt: number | null }) | null;
  isDeviceConnected: boolean;
  selectedRecordings: string[];
  theme: 'dark' | 'light';
  transcriptions: Transcription[];
  templates: SummaryTemplate[];
  recordingAliases: Record<string, string>; // fileName → alias
  recordingCollections: Record<string, string>; // fileName → collectionId

  setDevice: (device: HiDockDevice | null) => void;
  /** A HiDock is connected. `show` makes it the one shown (it is anyway when none is). */
  deviceConnected: (device: HiDockDevice, show?: boolean) => void;
  /** A HiDock went away. Another connected one, if any, is shown instead. */
  deviceGone: (id: string) => void;
  /** Show another connected HiDock. */
  showDevice: (id: string) => void;
  /** The file list kept for a HiDock that is not shown is out of date. */
  forgetRecordings: (id: string | null) => void;
  /** The file list read from one connected HiDock, whether it is the one shown or not. */
  setDeviceRecordings: (id: string, recordings: AudioRecording[]) => void;
  setRecordings: (recordings: AudioRecording[]) => void;
  setKnownDevices: (devices: KnownDevice[]) => void;
  setRecordingState: (state: RecordingState | null) => void;
  addRecordings: (recordings: AudioRecording[]) => void;
  toggleRecordingSelection: (id: string) => void;
  clearSelectedRecordings: () => void;
  setTheme: (theme: 'dark' | 'light') => void;
  setTranscriptions: (transcriptions: Transcription[]) => void;
  setTemplates: (templates: SummaryTemplate[]) => void;
  setRecordingAliases: (aliases: Record<string, string>) => void;
  setRecordingAlias: (fileName: string, alias: string) => void;
  removeRecordingAlias: (fileName: string) => void;
  cleanOrphanAliases: (currentFileNames: string[]) => void;
  setRecordingCollection: (fileName: string, collectionId: string) => void;
  removeRecordingCollection: (fileName: string) => void;
}

/** What changes when `device` becomes the HiDock the app shows. */
function shownDevice(state: AppState, device: HiDockDevice | null): Partial<AppState> {
  const base = { device, isDeviceConnected: device?.connected ?? false };
  const from = state.recordingsDeviceSerial;
  const to = device ? deviceKey(device) : null;
  // The same HiDock, or no list on screen: the list stays as it is
  if (!device || from === null || from === to) return base;
  // Another HiDock than the one the file list came from. That list is kept
  // while its device stays connected, to come back to it at once; this
  // device's own list comes back if it was read before, otherwise the list
  // is empty until it is read from the device.
  const lists = { ...state.recordingsByDevice };
  if (state.devices.some((d) => deviceKey(d) === from)) lists[from] = state.recordings;
  const known = to !== null ? lists[to] : undefined;
  return {
    ...base,
    recordingsByDevice: lists,
    recordings: known ?? [],
    recordingsDeviceSerial: known ? to : null,
    selectedRecordings: [],
  };
}

export const useAppStore = create<AppState>()(
  persist(
    (set) => ({
      device: null,
      devices: [],
      recordingsByDevice: {},
      recordings: [],
      recordingsDeviceSerial: null,
      knownDevices: [],
      recording: null,
      isDeviceConnected: false,
      selectedRecordings: [],
      theme: 'light',
      transcriptions: [],
      templates: [],
      recordingAliases: {},
      recordingCollections: {},

      setDevice: (device: HiDockDevice | null) => {
        set((state) => ({
          ...shownDevice(state, device),
          // Its details (storage, firmware) stay up to date in the list too
          devices: device ? state.devices.map((d) => (d.id === device.id ? device : d)) : state.devices,
        }));
      },

      deviceConnected: (device: HiDockDevice, show = false) => {
        set((state) => {
          const known = state.devices.some((d) => d.id === device.id);
          const devices = known
            ? state.devices.map((d) => (d.id === device.id ? device : d))
            : [...state.devices, device];
          // A list kept from an earlier connection may have missed recordings
          const lists = { ...state.recordingsByDevice };
          if (!known) delete lists[deviceKey(device)];
          const base = { ...state, devices, recordingsByDevice: lists };
          const showIt = show || !state.device?.connected || state.device.id === device.id;
          return { devices, recordingsByDevice: lists, ...(showIt ? shownDevice(base, device) : {}) };
        });
      },

      deviceGone: (id: string) => {
        set((state) => {
          const gone = state.devices.find((d) => d.id === id);
          const devices = state.devices.filter((d) => d.id !== id);
          const next = state.device?.id === id ? shownDevice(state, devices[0] ?? null) : {};
          const lists = { ...(next.recordingsByDevice ?? state.recordingsByDevice) };
          if (gone) delete lists[deviceKey(gone)];
          return { ...next, devices, recordingsByDevice: lists };
        });
      },

      showDevice: (id: string) => {
        set((state) => {
          const device = state.devices.find((d) => d.id === id);
          return device ? shownDevice(state, device) : state;
        });
      },

      setDeviceRecordings: (id: string, recordings: AudioRecording[]) => {
        set((state) => {
          const device = state.devices.find((d) => d.id === id);
          if (!device) return state;
          const key = deviceKey(device);
          // The one on screen: its list is the list of the page
          if (state.device?.id === id) return { recordings, recordingsDeviceSerial: key };
          return { recordingsByDevice: { ...state.recordingsByDevice, [key]: recordings } };
        });
      },

      forgetRecordings: (id: string | null) => {
        set((state) => {
          const device = state.devices.find((d) => d.id === id);
          if (!device || !(deviceKey(device) in state.recordingsByDevice)) return state;
          const lists = { ...state.recordingsByDevice };
          delete lists[deviceKey(device)];
          return { recordingsByDevice: lists };
        });
      },

      setRecordings: (recordings: AudioRecording[]) => {
        set((state) => ({
          recordings,
          recordingsDeviceSerial: state.device ? deviceKey(state.device) : state.recordingsDeviceSerial,
        }));
      },

      setKnownDevices: (knownDevices: KnownDevice[]) => {
        set({ knownDevices });
      },

      setRecordingState: (next: RecordingState | null) => {
        set((state) => {
          if (!next) return state.recording ? { recording: null } : state;
          const prev = state.recording && state.recording.fileName === next.fileName ? state.recording : null;
          // The device reports whole seconds, so now - seconds is late by up to
          // a second: the earliest estimate over the polls is the closest one.
          // Keeping it fixed is what lets the display count second by second.
          const estimate = next.seconds !== null ? Date.now() - next.seconds * 1000 : null;
          const startedAt = estimate !== null && prev?.startedAt != null
            ? Math.min(prev.startedAt, estimate)
            : estimate ?? prev?.startedAt ?? null;
          if (prev && prev.startedAt === startedAt && prev.type === next.type) return state;
          return { recording: { ...next, startedAt } };
        });
      },

      addRecordings: (recordings: AudioRecording[]) => {
        set((state) => ({
          recordings: [...state.recordings, ...recordings],
        }));
      },

      toggleRecordingSelection: (id: string) => {
        set((state) => {
          const selected = state.selectedRecordings.includes(id)
            ? state.selectedRecordings.filter((sid) => sid !== id)
            : [...state.selectedRecordings, id];
          return { selectedRecordings: selected };
        });
      },

      clearSelectedRecordings: () => {
        set({ selectedRecordings: [] });
      },

      setTheme: (theme: 'dark' | 'light') => {
        set({ theme });
        if (theme === 'dark') {
          document.documentElement.classList.add('dark');
        } else {
          document.documentElement.classList.remove('dark');
        }
      },

      setTranscriptions: (transcriptions: Transcription[]) => {
        set({ transcriptions });
      },

      setTemplates: (templates: SummaryTemplate[]) => {
        set({ templates });
      },

      setRecordingAliases: (aliases: Record<string, string>) => {
        set({ recordingAliases: aliases });
      },

      setRecordingAlias: (fileName: string, alias: string) => {
        set((state) => ({
          recordingAliases: { ...state.recordingAliases, [fileName]: alias },
        }));
      },

      removeRecordingAlias: (fileName: string) => {
        set((state) => {
          const { [fileName]: _, ...rest } = state.recordingAliases;
          return { recordingAliases: rest };
        });
      },

      setRecordingCollection: (fileName: string, collectionId: string) => {
        set((state) => ({
          recordingCollections: { ...state.recordingCollections, [fileName]: collectionId },
        }));
      },

      removeRecordingCollection: (fileName: string) => {
        set((state) => {
          const { [fileName]: _, ...rest } = state.recordingCollections;
          return { recordingCollections: rest };
        });
      },

      // Keeps the aliases of the given file names, drops the others
      cleanOrphanAliases: (currentFileNames: string[]) => {
        set((state) => {
          const fileSet = new Set(currentFileNames);
          const cleaned: Record<string, string> = {};
          for (const [key, value] of Object.entries(state.recordingAliases) as [string, string][]) {
            if (fileSet.has(key)) {
              cleaned[key] = value;
            }
          }
          return { recordingAliases: cleaned };
        });
      },
    }),
    {
      name: 'app-storage',
      partialize: (state) => ({
        theme: state.theme,
        recordingCollections: state.recordingCollections,
      }),
    }
  )
);
