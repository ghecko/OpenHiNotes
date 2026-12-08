import { apiClient } from './client';
import { Transcription, PaginatedResponse, QueueStatus, QueueSSEEvent, VoiceSources } from '@/types';

export interface TranscriptionProgressEvent {
  event: 'progress';
  status: string;
  progress: number;
  stage: 'loading' | 'vad' | 'transcribing' | null;
}

export interface TranscriptionCompleteEvent {
  event: 'complete';
  transcription: Transcription;
}

export interface TranscriptionErrorEvent {
  event: 'error';
  message: string;
}

export type TranscriptionSSEEvent =
  | TranscriptionProgressEvent
  | TranscriptionCompleteEvent
  | TranscriptionErrorEvent;

export const transcriptionsApi = {
  async uploadAndTranscribe(
    file: File,
    language: string = 'auto',
    autoSummarize: boolean = false,
    templateId?: string
  ): Promise<Transcription> {
    const extraFields: Record<string, string> = {
      language,
      auto_summarize: autoSummarize.toString(),
    };

    if (templateId) {
      extraFields.template_id = templateId;
    }

    return apiClient.uploadFile<Transcription>(
      '/transcriptions/upload',
      file,
      extraFields
    );
  },

  /**
   * Upload and transcribe with real-time SSE progress streaming.
   * Calls the /upload-stream endpoint and reads SSE events.
   */
  async uploadAndTranscribeStream(
    file: File,
    language: string = 'auto',
    autoSummarize: boolean = false,
    templateId?: string,
    onProgress?: (status: string, progress: number, stage: 'loading' | 'vad' | 'transcribing' | null) => void,
    signal?: AbortSignal,
  ): Promise<Transcription> {
    const formData = new FormData();
    formData.append('file', file);

    const params = new URLSearchParams({ language, auto_summarize: autoSummarize.toString() });
    if (templateId) {
      params.set('template_id', templateId);
    }

    const token = localStorage.getItem('auth_token');
    const headers: HeadersInit = {};
    if (token) {
      headers['Authorization'] = `Bearer ${token}`;
    }

    const response = await fetch(`/api/transcriptions/upload-stream?${params}`, {
      method: 'POST',
      headers,
      body: formData,
      signal,
    });

    if (!response.ok) {
      if (response.status === 401) {
        localStorage.removeItem('auth_token');
        window.location.href = '/login';
      }
      const error = await response.json().catch(() => ({ message: 'An error occurred' }));
      throw new Error(error.message || error.detail || `HTTP ${response.status}`);
    }

    if (!response.body) {
      throw new Error('No response body for SSE stream');
    }

    const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
    let buffer = '';

    // eslint-disable-next-line no-constant-condition
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;

      buffer += value;

      // SSE messages are separated by double newlines
      const parts = buffer.split('\n\n');
      // Keep the last (possibly incomplete) chunk in the buffer
      buffer = parts.pop() || '';

      for (const part of parts) {
        // Skip keep-alive comments
        if (part.startsWith(':')) continue;

        const dataLine = part
          .split('\n')
          .find((line) => line.startsWith('data: '));
        if (!dataLine) continue;

        const jsonStr = dataLine.slice('data: '.length);
        let evt: TranscriptionSSEEvent;
        try {
          evt = JSON.parse(jsonStr);
        } catch {
          continue;
        }

        if (evt.event === 'progress') {
          onProgress?.(evt.status, evt.progress, evt.stage);
        } else if (evt.event === 'complete') {
          return evt.transcription;
        } else if (evt.event === 'error') {
          throw new Error(evt.message);
        }
      }
    }

    throw new Error('SSE stream ended without a completion event');
  },

  async getTranscriptions(
    skip: number = 0,
    limit: number = 20,
    sort: 'newest' | 'oldest' = 'newest',
    filter: 'all' | 'mine' | 'shared' = 'all',
    recordingType?: 'record' | 'whisper',
    /** Collection ids, or 'none' for transcriptions in no collection; any of them matches */
    collectionIds?: string[],
  ): Promise<PaginatedResponse<Transcription>> {
    let url = `/transcriptions?skip=${skip}&limit=${limit}&sort=${sort}&filter=${filter}`;
    if (recordingType) url += `&recording_type=${recordingType}`;
    collectionIds?.forEach((id) => { url += `&collection_id=${encodeURIComponent(id)}`; });
    return apiClient.get<PaginatedResponse<Transcription>>(url);
  },

  async getTranscription(id: string): Promise<Transcription> {
    return apiClient.get<Transcription>(`/transcriptions/${id}`);
  },

  async updateSpeakers(
    id: string,
    speakers: Record<string, string>
  ): Promise<Transcription> {
    return apiClient.patch<Transcription>(`/transcriptions/${id}/speakers`, {
      speakers,
    });
  },

  async updateNotes(id: string, notes: string): Promise<Transcription> {
    return apiClient.patch<Transcription>(`/transcriptions/${id}/notes`, {
      notes,
    });
  },

  async updateTitle(id: string, title: string | null): Promise<Transcription> {
    return apiClient.patch<Transcription>(`/transcriptions/${id}/title`, { title });
  },

  /** Reassign segments to `newSpeaker`; pass `newSpeakerName` when the label is created on the fly. */
  async reassignSegmentSpeaker(
    id: string,
    segmentIndices: number[],
    newSpeaker: string,
    newSpeakerName?: string,
  ): Promise<Transcription> {
    return apiClient.patch<Transcription>(`/transcriptions/${id}/segments/reassign-speaker`, {
      segment_indices: segmentIndices,
      new_speaker: newSpeaker,
      new_speaker_name: newSpeakerName ?? null,
    });
  },

  /** Merge every segment of `source` into speaker `target`. */
  async mergeSpeakers(id: string, source: string, target: string): Promise<Transcription> {
    return apiClient.patch<Transcription>(`/transcriptions/${id}/speakers/merge`, {
      source,
      target,
    });
  },

  /** Confirm or reject an automatic voice-fingerprint identification. */
  async decideSpeakerMatch(
    id: string,
    speakerLabel: string,
    action: 'confirm' | 'reject',
    enroll: boolean = false,
  ): Promise<Transcription> {
    return apiClient.post<Transcription>(
      `/transcriptions/${id}/speakers/${encodeURIComponent(speakerLabel)}/match`,
      { action, enroll },
    );
  },

  /** What each speaker can be enrolled from (retained embedding / audio / nothing). */
  async getVoiceSources(id: string): Promise<VoiceSources> {
    return apiClient.get<VoiceSources>(`/transcriptions/${id}/speakers/voice-sources`);
  },

  /**
   * Save one speaker of the transcription as a voice profile: the current
   * user's, another user's (admins), or with `personName` the voice of
   * someone who has no account, kept as one of the caller's known voices.
   */
  async enrollSpeaker(
    id: string,
    speakerLabel: string,
    options: { userId?: string | null; personName?: string | null; label?: string } = {},
  ): Promise<{
    profile_id: string; user_id: string | null; person_id: string | null; person_name: string | null;
    label: string; source: 'stored' | 'audio';
  }> {
    return apiClient.post(`/transcriptions/${id}/speakers/${encodeURIComponent(speakerLabel)}/enroll`, {
      user_id: options.userId ?? null,
      person_name: options.personName ?? null,
      label: options.label ?? null,
    });
  },

  /**
   * Split a segment before whitespace token `wordIndex` (exact with word
   * timestamps, interpolated otherwise). The second half goes to `newSpeaker`
   * when given; `newSpeakerName` names a label created on the fly.
   */
  async splitSegment(
    id: string,
    segmentIndex: number,
    wordIndex: number,
    newSpeaker?: string,
    newSpeakerName?: string,
  ): Promise<Transcription> {
    return apiClient.patch<Transcription>(`/transcriptions/${id}/segments/split`, {
      segment_index: segmentIndex,
      word_index: wordIndex,
      new_speaker: newSpeaker ?? null,
      new_speaker_name: newSpeakerName ?? null,
    });
  },

  async updateSegmentText(
    id: string,
    segmentIndex: number,
    text: string,
  ): Promise<Transcription> {
    return apiClient.patch<Transcription>(`/transcriptions/${id}/segments/update-text`, {
      segment_index: segmentIndex,
      text,
    });
  },

  /** Set the text of several segments at once (undo of an edit or a replace). */
  async updateSegmentTexts(
    id: string,
    updates: { segment_index: number; text: string }[],
  ): Promise<Transcription> {
    return apiClient.patch<Transcription>(`/transcriptions/${id}/segments/texts`, { updates });
  },

  async findAndReplace(
    id: string,
    find: string,
    replace: string,
    caseSensitive: boolean = false,
    segmentIndices?: number[],
  ): Promise<Transcription> {
    return apiClient.patch<Transcription>(`/transcriptions/${id}/find-replace`, {
      find,
      replace,
      case_sensitive: caseSensitive,
      segment_indices: segmentIndices ?? null,
    });
  },

  async deleteTranscription(id: string): Promise<void> {
    return apiClient.delete<void>(`/transcriptions/${id}`);
  },

  // Phase 6.2 — pinning
  async setPinned(id: string, pinned: boolean): Promise<Transcription> {
    return apiClient.patch<Transcription>(`/transcriptions/${id}/pin?pinned=${pinned}`);
  },

  // Phase 6.3 — batch operations
  async batchDelete(ids: string[]): Promise<{ affected: number; skipped: number }> {
    return apiClient.post<{ affected: number; skipped: number }>(
      '/transcriptions/batch/delete',
      { ids },
    );
  },

  async batchPin(ids: string[], pinned: boolean): Promise<{ affected: number; skipped: number }> {
    return apiClient.post<{ affected: number; skipped: number }>(
      '/transcriptions/batch/pin',
      { ids, pinned },
    );
  },

  /** Add the transcriptions to a collection, or remove them from it (`remove`). */
  async batchSetCollection(
    ids: string[],
    collectionId: string,
    remove = false,
  ): Promise<{ affected: number; skipped: number }> {
    return apiClient.post<{ affected: number; skipped: number }>(
      '/transcriptions/batch/collection',
      { ids, collection_id: collectionId, remove },
    );
  },


  async batchShare(
    ids: string[],
    groupId: string,
    permission: 'read' | 'write' = 'read',
  ): Promise<{ affected: number; skipped: number }> {
    return apiClient.post<{ affected: number; skipped: number }>(
      '/transcriptions/batch/share',
      { ids, group_id: groupId, permission },
    );
  },


  async checkByFilenames(filenames: string[]): Promise<Record<string, { id: string; status: string; title: string | null; keep_audio: boolean; audio_available: boolean }>> {
    if (filenames.length === 0) return {};
    return apiClient.get<Record<string, { id: string; status: string; title: string | null; keep_audio: boolean; audio_available: boolean }>>(
      `/transcriptions/by-filenames?filenames=${encodeURIComponent(filenames.join(','))}`
    );
  },

  // ── Queue endpoints ──

  /** Start the review of the transcript by the LLM (it runs in the background: poll the transcription). */
  async startReview(id: string): Promise<Transcription> {
    return apiClient.post<Transcription>(`/transcriptions/${id}/review`, {});
  },

  /** Take back everything the review changed. */
  async undoReview(id: string): Promise<Transcription> {
    return apiClient.post<Transcription>(`/transcriptions/${id}/review/undo`, {});
  },

  /** Take one correction of the review back everywhere, or make it again. */
  async setReviewCorrection(id: string, correctionId: number, undone: boolean): Promise<Transcription> {
    return apiClient.patch<Transcription>(`/transcriptions/${id}/review/corrections/${correctionId}`, { undone });
  },

  /** Apply a suggestion of the review, dismiss it, or reopen it. */
  async setReviewSuggestion(
    id: string,
    suggestionId: number,
    state: 'open' | 'applied' | 'dismissed',
  ): Promise<Transcription> {
    return apiClient.patch<Transcription>(`/transcriptions/${id}/review/suggestions/${suggestionId}`, { state });
  },

  /** Put the user's own words in place of what a suggestion of the review proposes. */
  async editReviewSuggestion(id: string, suggestionId: number, to: string): Promise<Transcription> {
    return apiClient.patch<Transcription>(`/transcriptions/${id}/review/suggestions/${suggestionId}`, { to });
  },

  /** Dismiss every suggestion still waiting for an answer. Nothing is undone. */
  async dismissReviewSuggestions(id: string): Promise<Transcription> {
    return apiClient.post<Transcription>(`/transcriptions/${id}/review/suggestions/dismiss`, {});
  },

  async queueTranscription(
    file: File,
    language: string = 'auto',
    keepAudio: boolean = false,
    autoSummarize: boolean = false,
    templateId?: string,
    recordingType?: 'record' | 'whisper',
    numSpeakers?: number | null,
    /** Where the audio comes from: the HiDock it was pulled from, or how it
     *  got into the browser (uploaded file, microphone recording). */
    source?: { serial?: string; model?: string | null; kind?: 'upload' | 'recording' } | null,
    /** Have the LLM put the vocabulary back once the transcript is there */
    review: boolean = false,
  ): Promise<Transcription> {
    const extraFields: Record<string, string> = {
      language,
      keep_audio: keepAudio.toString(),
      auto_summarize: autoSummarize.toString(),
      review: review.toString(),
    };
    if (source?.serial) {
      extraFields.source_device_serial = source.serial;
      if (source.model) extraFields.source_device_model = source.model;
    } else if (source?.kind) {
      extraFields.source_kind = source.kind;
    }
    if (templateId) {
      extraFields.template_id = templateId;
    }
    if (recordingType) {
      extraFields.recording_type = recordingType;
    }
    if (numSpeakers && numSpeakers > 0) {
      extraFields.num_speakers = String(numSpeakers);
    }
    return apiClient.uploadFile<Transcription>(
      '/transcriptions/queue',
      file,
      extraFields
    );
  },

  async getAudioBlobUrl(transcriptionId: string): Promise<string> {
    const token = localStorage.getItem('auth_token');
    const headers: HeadersInit = {};
    if (token) {
      headers['Authorization'] = `Bearer ${token}`;
    }
    const response = await fetch(`/api/transcriptions/audio/${transcriptionId}`, { headers });
    if (!response.ok) {
      throw new Error(`Failed to fetch audio: HTTP ${response.status}`);
    }
    const blob = await response.blob();
    return URL.createObjectURL(blob);
  },

  async toggleKeepAudio(id: string, keepAudio: boolean): Promise<Transcription> {
    return apiClient.patch<Transcription>(
      `/transcriptions/keep-audio/${id}?keep_audio=${keepAudio}`
    );
  },

  /**
   * Re-attach the audio of an already transcribed recording (keep_audio was
   * off at transcription time). The blob is typically pulled from the HiDock
   * over WebUSB; `fileName` must equal the transcription's original_filename.
   * Uses XHR so the upload progress can be reported.
   */
  async attachAudio(
    id: string,
    blob: Blob,
    fileName: string,
    onProgress?: (fraction: number) => void,
  ): Promise<Transcription> {
    const form = new FormData();
    form.append('file', blob, fileName);
    const token = localStorage.getItem('auth_token');
    return new Promise<Transcription>((resolve, reject) => {
      const xhr = new XMLHttpRequest();
      xhr.open('POST', `/api/transcriptions/${id}/audio`);
      if (token) xhr.setRequestHeader('Authorization', `Bearer ${token}`);
      xhr.upload.onprogress = (e) => {
        if (onProgress && e.lengthComputable) onProgress(e.loaded / e.total);
      };
      xhr.onload = () => {
        if (xhr.status >= 200 && xhr.status < 300) {
          try {
            resolve(JSON.parse(xhr.responseText) as Transcription);
          } catch (err) {
            reject(err);
          }
          return;
        }
        let detail = `HTTP ${xhr.status}`;
        try {
          const body = JSON.parse(xhr.responseText);
          detail = body.detail || body.message || detail;
        } catch {
          /* keep default */
        }
        reject(new Error(detail));
      };
      xhr.onerror = () => reject(new Error('Network error while uploading audio'));
      xhr.send(form);
    });
  },

  async getQueueStatus(): Promise<QueueStatus> {
    return apiClient.get<QueueStatus>('/transcriptions/queue/status');
  },

  async getMyQueueItems(): Promise<Transcription[]> {
    return apiClient.get<Transcription[]>('/transcriptions/queue/my');
  },

  async cancelTranscription(id: string): Promise<void> {
    await apiClient.post(`/transcriptions/queue/cancel/${id}`);
  },

  async getVoxhubQueueInfo(): Promise<{ pending: number; processing: number; total: number; jobs_ahead: number }> {
    return apiClient.get('/transcriptions/queue/voxhub-info');
  },

  /**
   * Subscribe to real-time SSE updates for a queued/processing transcription.
   * Returns an abort function to stop listening.
   */
  streamQueueStatus(
    transcriptionId: string,
    onEvent: (event: QueueSSEEvent) => void,
    onError?: (error: Error) => void,
  ): () => void {
    const token = localStorage.getItem('auth_token');
    const headers: HeadersInit = {};
    if (token) {
      headers['Authorization'] = `Bearer ${token}`;
    }

    const abortController = new AbortController();

    (async () => {
      try {
        const response = await fetch(`/api/transcriptions/queue/stream/${transcriptionId}`, {
          headers,
          signal: abortController.signal,
        });

        if (!response.ok) {
          throw new Error(`HTTP ${response.status}`);
        }

        if (!response.body) {
          throw new Error('No response body for SSE stream');
        }

        const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
        let buffer = '';

        // eslint-disable-next-line no-constant-condition
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;

          buffer += value;
          const parts = buffer.split('\n\n');
          buffer = parts.pop() || '';

          for (const part of parts) {
            if (part.startsWith(':')) continue;

            const dataLine = part.split('\n').find((line) => line.startsWith('data: '));
            if (!dataLine) continue;

            const jsonStr = dataLine.slice('data: '.length);
            try {
              const evt: QueueSSEEvent = JSON.parse(jsonStr);
              onEvent(evt);
            } catch {
              continue;
            }
          }
        }
      } catch (err) {
        if ((err as Error).name !== 'AbortError') {
          onError?.(err as Error);
        }
      }
    })();

    return () => abortController.abort();
  },

  // Phase 6 follow-up — one-shot transcription (no persistence).
  async oneshotTranscribe(
    file: File | Blob,
    options: { language?: string; diarize?: boolean; fileName?: string } = {},
  ): Promise<{
    original_filename: string;
    language: string | null;
    duration: number | null;
    text: string;
    segments: Array<{ start: number; end: number; text: string; speaker?: string }>;
    speakers: Record<string, string>;
  }> {
    const form = new FormData();
    form.append('file', file, options.fileName || (file instanceof File ? file.name : 'audio.webm'));
    if (options.language) form.append('language', options.language);
    if (options.diarize !== undefined) form.append('diarize', String(options.diarize));
    const token = localStorage.getItem('auth_token');
    const headers: HeadersInit = {};
    if (token) headers['Authorization'] = `Bearer ${token}`;
    const res = await fetch('/api/transcriptions/oneshot', {
      method: 'POST',
      headers,
      body: form,
    });
    if (!res.ok) {
      const body = await res.json().catch(() => ({}));
      throw new Error(body.detail || body.message || `HTTP ${res.status}`);
    }
    return res.json();
  },

  // Phase 6 follow-up — combine multiple recordings into a single transcription.
  // `files` is an ORDERED list: position 0 plays first, etc.
  async queueCombined(
    files: Array<{ blob: Blob; fileName: string }>,
    options: {
      title?: string;
      language?: string;
      keepAudio?: boolean;
      autoSummarize?: boolean;
      templateId?: string;
      recordingType?: 'record' | 'whisper';
      numSpeakers?: number | null;
      review?: boolean;
    } = {},
  ): Promise<Transcription> {
    if (files.length < 2) {
      throw new Error('At least two files are required for a combined transcription');
    }
    const form = new FormData();
    for (const { blob, fileName } of files) {
      form.append('files', blob, fileName);
    }
    if (options.title) form.append('title', options.title);
    if (options.language) form.append('language', options.language);
    if (options.keepAudio !== undefined) form.append('keep_audio', String(options.keepAudio));
    if (options.autoSummarize !== undefined) form.append('auto_summarize', String(options.autoSummarize));
    if (options.templateId) form.append('template_id', options.templateId);
    if (options.review) form.append('review', 'true');
    if (options.recordingType) form.append('recording_type', options.recordingType);
    if (options.numSpeakers && options.numSpeakers > 0) form.append('num_speakers', String(options.numSpeakers));

    const token = localStorage.getItem('auth_token');
    const headers: HeadersInit = {};
    if (token) headers['Authorization'] = `Bearer ${token}`;
    const res = await fetch('/api/transcriptions/queue-combined', {
      method: 'POST',
      headers,
      body: form,
    });
    if (!res.ok) {
      const body = await res.json().catch(() => ({}));
      throw new Error(body.detail || body.message || `HTTP ${res.status}`);
    }
    return res.json();
  },
};
