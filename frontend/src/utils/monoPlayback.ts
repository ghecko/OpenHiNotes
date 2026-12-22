import { RefObject, useEffect } from 'react';

/**
 * Play both channels of a recording in both ears.
 *
 * The desktop app keeps the microphone and the other end of the call on two
 * channels, for the server to tell them apart. Played as it is, each side of
 * the conversation would come out of one loudspeaker only.
 *
 * An audio element can be given to one audio graph once in its life, and it
 * is silent outside of it afterwards: the graph is kept with the element.
 */
const graphs = new WeakMap<HTMLMediaElement, AudioContext>();

function playInMono(audio: HTMLMediaElement): AudioContext | null {
  const existing = graphs.get(audio);
  if (existing) return existing;
  if (typeof AudioContext === 'undefined') return null;
  const context = new AudioContext();
  const mix = context.createGain();
  // One channel in, whatever comes: the average of the two
  mix.channelCount = 1;
  mix.channelCountMode = 'explicit';
  mix.channelInterpretation = 'speakers';
  // Mostly one side talks at a time: give it back the level it had
  mix.gain.value = 2;
  context.createMediaElementSource(audio).connect(mix).connect(context.destination);
  graphs.set(audio, context);
  return context;
}

/** `enabled` is for recordings with a side of the call on each channel. */
export function useMonoPlayback(ref: RefObject<HTMLAudioElement>, src: string | null, enabled: boolean) {
  useEffect(() => {
    const audio = ref.current;
    if (!audio || !src || !enabled) return;
    // A browser only lets sound out after a click: the context is made when
    // playback starts, not when the page opens
    const onPlay = () => {
      try {
        void playInMono(audio)?.resume();
      } catch (error) {
        console.warn('[OpenHiNotes] Playing the two channels as they are:', error);
      }
    };
    audio.addEventListener('play', onPlay);
    return () => audio.removeEventListener('play', onPlay);
  }, [ref, src, enabled]);
}
