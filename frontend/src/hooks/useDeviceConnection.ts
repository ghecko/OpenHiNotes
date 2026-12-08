import { useEffect, useState, useCallback, useRef } from 'react';
import { useAppStore } from '@/store/useAppStore';
import { deviceManager, deviceService } from '@/services/deviceService';
import { AudioRecording } from '@/types';

// HiDocks the user disconnected on purpose are not connected again by
// themselves (at page load, or when plugged back in) until they ask for it.
const LEFT_KEY = 'devices_disconnected';

function leftSerials(): string[] {
  try {
    const value = JSON.parse(localStorage.getItem(LEFT_KEY) || '[]');
    return Array.isArray(value) ? value : [];
  } catch {
    return [];
  }
}

function wasLeft(usb: USBDevice): boolean {
  return !!usb.serialNumber && leftSerials().includes(usb.serialNumber);
}

function setLeft(usb: USBDevice, left: boolean): void {
  if (!usb.serialNumber) return;
  const others = leftSerials().filter((s) => s !== usb.serialNumber);
  localStorage.setItem(LEFT_KEY, JSON.stringify(left ? [...others, usb.serialNumber] : others));
}

/** The store decides which HiDock is shown; the connections follow it. */
function followStore(): void {
  const id = useAppStore.getState().device?.id;
  if (id) deviceManager.show(id);
}

/** Show another connected HiDock, everywhere in the app. */
export function showHiDock(id: string): void {
  if (!deviceManager.show(id)) return;
  useAppStore.getState().showDevice(id);
}

/**
 * Follow USB hot-plug once for the whole app: drop the device when it is
 * unplugged, and reconnect when a HiDock is plugged back in (unless the user
 * disconnected it on purpose). Mount a single time, in App.
 */
export function useDeviceHotplug() {
  const setDevice = useAppStore((s) => s.setDevice);

  useEffect(() => {
    const usb = navigator.usb;
    if (!usb) return;

    const onDisconnect = (e: USBConnectionEvent) => {
      const id = deviceManager.handleUnplug(e.device);
      if (id) {
        useAppStore.getState().deviceGone(id);
        followStore();
      }
    };

    const onConnect = async (e: USBConnectionEvent) => {
      // One more HiDock next to those connected is welcome; the same one twice is not
      if (!deviceService.isHiDock(e.device) || deviceManager.has(e.device) || wasLeft(e.device)) return;
      if (localStorage.getItem('device_connected') !== 'true') return;
      // The device can need a moment after enumeration before it accepts commands
      for (const delay of [300, 1500]) {
        await new Promise((r) => setTimeout(r, delay));
        if (deviceManager.has(e.device)) return;
        try {
          useAppStore.getState().deviceConnected(await deviceManager.connect(e.device));
          followStore();
          return;
        } catch (err) {
          console.warn('[OpenHiNotes] Reconnect after replug failed:', err);
        }
      }
    };

    usb.addEventListener('disconnect', onDisconnect);
    usb.addEventListener('connect', onConnect);
    return () => {
      usb.removeEventListener('disconnect', onDisconnect);
      usb.removeEventListener('connect', onConnect);
    };
  }, [setDevice]);
}

export function useDeviceConnection() {
  const [error, setError] = useState<string | null>(null);
  const [isLoading, setIsLoading] = useState(false);
  const { setDevice, setRecordings, device } = useAppStore();
  const isInitializing = useRef(false);

  useEffect(() => {
    const initializeDevice = async () => {
      if (isInitializing.current || device?.connected) return;
      if (localStorage.getItem('device_connected') === 'true') {
        isInitializing.current = true;
        try {
          // Every HiDock the browser may use, not only the first one
          const usbDevices = (await navigator.usb.getDevices())
            .filter((d) => deviceService.isHiDock(d) && !wasLeft(d));
          for (const usb of usbDevices) {
            try {
              useAppStore.getState().deviceConnected(await deviceManager.connect(usb));
              followStore();
            } catch (err) {
              console.error('Failed to reconnect to device:', err);
            }
          }
        } catch (err) {
          console.error('Failed to reconnect to device:', err);
        } finally {
          isInitializing.current = false;
        }
      }
    };

    initializeDevice();
  }, [setDevice]);

  const connectDevice = useCallback(async () => {
    setIsLoading(true);
    setError(null);

    try {
      const usbDevice = await deviceService.requestDevice();
      const hiDockDevice = await deviceManager.connect(usbDevice);
      // The one just chosen is the one to look at
      setLeft(usbDevice, false);
      useAppStore.getState().deviceConnected(hiDockDevice, true);
      followStore();
      localStorage.setItem('device_connected', 'true');
    } catch (err) {
      const message = err instanceof Error ? err.message : 'Failed to connect device';
      setError(message);
      console.error('Connection error:', err);
    } finally {
      setIsLoading(false);
    }
  }, [setDevice]);

  const disconnectDevice = useCallback(async () => {
    try {
      // Only the HiDock that is shown: another connected one stays
      const id = deviceManager.shownId();
      if (id) {
        const usb = deviceManager.usbOf(id);
        await deviceManager.disconnect(id);
        if (usb) setLeft(usb, true);
        useAppStore.getState().deviceGone(id);
        followStore();
      }
      if (deviceManager.ids().length === 0) localStorage.removeItem('device_connected');
      setError(null);
    } catch (err) {
      const message = err instanceof Error ? err.message : 'Failed to disconnect device';
      setError(message);
    }
  }, [setDevice]);

  const refreshRecordings = useCallback(async () => {
    if (!deviceService.isConnected()) {
      setError('Device not connected');
      return;
    }

    setIsLoading(true);
    setError(null);

    try {
      const recordings = await deviceService.getFileList();
      setRecordings(recordings);
    } catch (err) {
      const message = err instanceof Error ? err.message : 'Failed to refresh recordings';
      setError(message);
      console.error('Refresh error:', err);
    } finally {
      setIsLoading(false);
    }
  }, [setRecordings]);

  const downloadRecording = useCallback(
    async (
      fileName: string, fileSize: number, onProgress?: (percent: number) => void, fileVersion?: number,
      // The connected HiDock that holds the file, when it is not the one shown
      deviceId?: string,
    ) => {
      const service = (deviceId && deviceManager.service(deviceId)) || deviceService;
      if (!service.isConnected()) {
        setError('Device not connected');
        return null;
      }

      setIsLoading(true);
      setError(null);

      try {
        const blob = await service.downloadFile(fileName, fileSize, onProgress, fileVersion);
        return blob;
      } catch (err) {
        const message = err instanceof Error ? err.message : 'Failed to download recording';
        setError(message);
        console.error('Download error:', err);
        return null;
      } finally {
        setIsLoading(false);
      }
    },
    [],
  );

  const deleteRecording = useCallback(async (fileName: string) => {
    if (!deviceService.isConnected()) {
      setError('Device not connected');
      return;
    }

    setIsLoading(true);
    setError(null);

    try {
      await deviceService.deleteFile(fileName);
      await refreshRecordings();
    } catch (err) {
      const message = err instanceof Error ? err.message : 'Failed to delete recording';
      setError(message);
      console.error('Delete error:', err);
    } finally {
      setIsLoading(false);
    }
  }, [refreshRecordings]);

  const formatDevice = useCallback(async () => {
    if (!deviceService.isConnected()) {
      setError('Device not connected');
      return;
    }

    setIsLoading(true);
    setError(null);

    try {
      await deviceService.formatStorage();
      setRecordings([]);
    } catch (err) {
      const message = err instanceof Error ? err.message : 'Failed to format device';
      setError(message);
      console.error('Format error:', err);
    } finally {
      setIsLoading(false);
    }
  }, [setRecordings]);

  const syncTime = useCallback(async () => {
    if (!deviceService.isConnected()) {
      setError('Device not connected');
      return;
    }

    setIsLoading(true);
    setError(null);

    try {
      await deviceService.syncTime();
    } catch (err) {
      const message = err instanceof Error ? err.message : 'Failed to sync time';
      setError(message);
      console.error('Sync error:', err);
    } finally {
      setIsLoading(false);
    }
  }, []);

  return {
    connectDevice,
    disconnectDevice,
    refreshRecordings,
    downloadRecording,
    deleteRecording,
    formatDevice,
    syncTime,
    isLoading,
    error,
    device,
  };
}
